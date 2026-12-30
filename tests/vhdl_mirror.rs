//! Siox behaves as VHDL does: every test of `tests/mirror/NAME.siox` reports
//! what its twin in `tests/mirror/NAME.vhd` reports in NVC.
//!
//! A test `#[test] entity Name` has the twin `entity name` with no ports, and
//! each `print!` of the one is a `report` of the other. What NVC 1.23.1
//! reports is recorded in `tests/mirror/NAME.txt`: for each test `== Name`,
//! its lines and `-> ok` or `-> failed`. The first test here compares Siox
//! with that record, so it runs without NVC too. The second runs NVC, where
//! it is installed, and compares it with the record. With
//! `SIOX_MIRROR_BLESS=1` NVC writes the records first.
//!
//! A pair that does not agree yet is in `tests/mirror/open/`, one that
//! differs because the owner decided so in `tests/mirror/decided/`, each with
//! the difference at its top. A pair in `tests/mirror/refused/` is an error on
//! both sides. Their records hold what both sides report, so that a difference
//! that changes is noticed, and one that is gone moves the pair to
//! `tests/mirror/`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn mirror() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/mirror")
}

/// The folders of the pairs whose record has both sides.
const DIFFERENT: [&str; 3] = ["open/", "decided/", "refused/"];

/// Each `NAME` with a `NAME.siox` and a `NAME.vhd` in `folder`.
fn pairs(folder: &str) -> Vec<String> {
    let mut names: Vec<String> = (std::fs::read_dir(mirror().join(folder)).unwrap())
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|file| file.strip_suffix(".siox").map(str::to_string))
        .map(|name| format!("{folder}{name}"))
        .filter(|name| mirror().join(format!("{name}.vhd")).exists())
        .collect();
    names.sort();
    names
}

/// The names of the tests of a source, in its order.
fn tests_of(source: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = source;
    while let Some(at) = rest.find("#[test]") {
        rest = &rest[at + "#[test]".len()..];
        let mut words = rest.split_whitespace();
        let mut word = words.next();
        if word == Some("pub") {
            word = words.next();
        }
        if word == Some("entity") {
            let name = words.next().unwrap_or_default();
            let end = name
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(name.len());
            names.push(name[..end].to_string());
        }
    }
    names
}

fn scratch(name: &str) -> PathBuf {
    let name = name.replace('/', "_");
    let dir = std::env::temp_dir().join(format!("siox_mirror_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn text(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string() + &String::from_utf8_lossy(&output.stderr)
}

/// What the tests of `NAME.siox` report, as the record has it.
fn siox_record(name: &str) -> Result<String, String> {
    let source = mirror().join(format!("{name}.siox"));
    let dir = scratch(&format!("siox_{name}"));
    let bin = dir.join("tests.bin");
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&bin)
        .output()
        .unwrap();
    if !built.status.success() {
        return Err(format!("{name}.siox does not build:\n{}", text(&built)));
    }
    let mut record = String::new();
    for test in tests_of(&std::fs::read_to_string(&source).unwrap()) {
        let ran = text(&Command::new(&bin).arg(&test).output().unwrap());
        let ended = |line: &&str| line.starts_with("test ") && line.contains(" ... ");
        if ran.lines().filter(ended).count() != 1 {
            return Err(format!("{name}: not one test is named {test}:\n{ran}"));
        }
        record += &format!("== {test}\n");
        let lines = (ran.lines()).skip_while(|line| !line.starts_with("running "));
        for line in lines.skip(1) {
            if ended(&line) {
                let passed = line.ends_with(" ok");
                record += if passed { "-> ok\n" } else { "-> failed\n" };
                break;
            }
            record += &format!("{line}\n");
        }
    }
    let _ = std::fs::remove_dir_all(dir);
    Ok(record)
}

/// What the twins in `NAME.vhd` report in NVC, as the record has it.
fn nvc_record(name: &str) -> Result<String, String> {
    let source = mirror().join(format!("{name}.vhd"));
    let dir = scratch(&format!("nvc_{name}"));
    let nvc = || {
        // A clock that nothing stops runs for ever there.
        let mut nvc = Command::new("timeout");
        nvc.current_dir(&dir).args(["10", "nvc", "--std=2008"]);
        nvc
    };
    let analysed = nvc().arg("-a").arg(&source).output().unwrap();
    if !analysed.status.success() {
        return Err(format!("{name}.vhd is not analysed:\n{}", text(&analysed)));
    }
    let siox = std::fs::read_to_string(mirror().join(format!("{name}.siox"))).unwrap();
    let mut record = String::new();
    for test in tests_of(&siox) {
        let ran = nvc()
            .args(["-e", &test.to_lowercase(), "-r"])
            .output()
            .unwrap();
        record += &format!("== {test}\n");
        // `** Note: 1ns+0: reader sees 0`
        for line in text(&ran).lines() {
            let reported = line.strip_prefix("** Note: ");
            if let Some((_, message)) = reported.and_then(|line| line.split_once(": ")) {
                record += &format!("{message}\n");
            }
        }
        let passed = ran.status.success();
        record += if passed { "-> ok\n" } else { "-> failed\n" };
    }
    let _ = std::fs::remove_dir_all(dir);
    Ok(record)
}

/// Run `check` for each pair, several at a time, and fail with all it found.
fn for_each_pair(folders: &[&str], check: impl Fn(&str) -> Result<(), String> + Sync) {
    let names: Vec<String> = folders.iter().flat_map(|folder| pairs(folder)).collect();
    assert!(!names.is_empty(), "no pair in tests/mirror");
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get().min(6));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(name) = names.get(at) else { break };
                if let Err(failure) = check(name) {
                    failures.lock().unwrap().push(failure);
                }
            });
        }
    });
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    assert!(
        failures.is_empty(),
        "{} of {} pairs:\n{}",
        failures.len(),
        names.len(),
        failures.join("\n")
    );
}

/// The lines of `ours` and `theirs` that are not the same, side by side, each
/// under its name of `names`.
fn difference(names: [&str; 2], ours: &str, theirs: &str) -> String {
    let (ours, theirs): (Vec<_>, Vec<_>) = (ours.lines().collect(), theirs.lines().collect());
    let mut test = "";
    let mut text = String::new();
    for at in 0..ours.len().max(theirs.len()) {
        let (our, their) = (ours.get(at).copied(), theirs.get(at).copied());
        if let Some(name) = their.and_then(|line| line.strip_prefix("== ")) {
            test = name;
        }
        if our != their {
            text += &format!(
                "  in {test}, line {}: {} `{}`, {} `{}`\n",
                at + 1,
                names[0],
                our.unwrap_or("(nothing)"),
                names[1],
                their.unwrap_or("(nothing)")
            );
        }
    }
    text
}

/// What stands between the two sides of the record of a pair that differs.
const VHDL: &str = "==== VHDL\n";

/// What Siox reports for a pair that differs: its record, or the codes of the
/// errors it does not build for.
fn siox_side(name: &str) -> String {
    siox_record(name).unwrap_or_else(|errors| {
        // `error[E-P004]: ..`; what does not parse has no code, but a text.
        let mut codes: Vec<&str> = (errors.lines())
            .filter_map(|line| line.strip_prefix("error"))
            .filter_map(|error| match error.strip_prefix('[') {
                Some(error) => error.split(']').next(),
                None => error.strip_prefix(": "),
            })
            .collect();
        codes.sort_unstable();
        codes.dedup();
        assert!(!codes.is_empty(), "{errors}");
        format!("does not build: {}\n", codes.join(", "))
    })
}

fn vhdl_side(name: &str) -> String {
    nvc_record(name).unwrap_or_else(|_| "is not analysed\n".to_string())
}

/// Both sides of the record of a pair that differs.
fn recorded_sides(name: &str) -> Result<(String, String), String> {
    let recorded = std::fs::read_to_string(mirror().join(format!("{name}.txt")))
        .map_err(|_| format!("{name}: no {name}.txt; write it with SIOX_MIRROR_BLESS=1 and NVC"))?;
    let (siox, vhdl) = (recorded.split_once(VHDL)).ok_or(format!("{name}.txt has one side"))?;
    Ok((siox.to_string(), vhdl.to_string()))
}

/// With `SIOX_MIRROR_BLESS`, let NVC write each record, once for both tests.
fn bless() {
    static BLESSED: std::sync::Once = std::sync::Once::new();
    if std::env::var_os("SIOX_MIRROR_BLESS").is_none() {
        return;
    }
    BLESSED.call_once(|| {
        for_each_pair(&[""], |name| {
            let path = mirror().join(format!("{name}.txt"));
            std::fs::write(path, nvc_record(name)?).map_err(|error| error.to_string())
        });
        for_each_pair(&DIFFERENT, |name| {
            let record = format!("{}{VHDL}{}", siox_side(name), vhdl_side(name));
            let path = mirror().join(format!("{name}.txt"));
            std::fs::write(path, record).map_err(|error| error.to_string())
        });
    });
}

#[test]
fn siox_reports_what_vhdl_reports() {
    bless();
    for_each_pair(&[""], |name| {
        let path = mirror().join(format!("{name}.txt"));
        let recorded = std::fs::read_to_string(&path).map_err(|_| {
            format!("{name}: no {name}.txt; write it with SIOX_MIRROR_BLESS=1 and NVC")
        })?;
        let record = siox_record(name)?;
        if record == recorded {
            return Ok(());
        }
        Err(format!(
            "{name}:\n{}",
            difference(["siox", "vhdl"], &record, &recorded)
        ))
    });
}

#[test]
fn a_recorded_difference_is_still_the_difference() {
    bless();
    for_each_pair(&DIFFERENT, |name| {
        let (siox, vhdl) = recorded_sides(name)?;
        let record = siox_side(name);
        if name.starts_with("refused/") && (record.contains("-> ") || vhdl.contains("-> ok")) {
            return Err(format!(
                "{name} is not refused on both sides:\n{record}{vhdl}"
            ));
        }
        if record == vhdl {
            return Err(format!(
                "{name} agrees with VHDL now: move it to tests/mirror"
            ));
        }
        if record == siox {
            return Ok(());
        }
        Err(format!(
            "{name} differs from VHDL in another way than it did:\n{}",
            difference(["siox", "recorded"], &record, &siox)
        ))
    });
}

#[test]
fn nvc_reports_what_is_recorded() {
    if Command::new("nvc").arg("--version").output().is_err() {
        eprintln!("nvc is not installed: the twins are not run");
        return;
    }
    bless();
    for_each_pair(&[""], |name| {
        let path = mirror().join(format!("{name}.txt"));
        let record = nvc_record(name)?;
        let recorded = std::fs::read_to_string(&path).unwrap_or_default();
        if record == recorded {
            return Ok(());
        }
        Err(format!(
            "{name}.txt is not what NVC reports:\n{}",
            difference(["recorded", "nvc"], &recorded, &record)
        ))
    });
    for_each_pair(&DIFFERENT, |name| {
        let (_, recorded) = recorded_sides(name)?;
        let record = vhdl_side(name);
        if record == recorded {
            return Ok(());
        }
        Err(format!(
            "{name}.txt is not what NVC reports:\n{}",
            difference(["recorded", "nvc"], &recorded, &record)
        ))
    });
}

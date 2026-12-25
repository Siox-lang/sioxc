//! `core` and `std` are checked once: later builds read what an earlier one stored in
//! `SIOX_CACHE_DIR`, and give the same result.
#![cfg(feature = "llvm")]

use std::path::{Path, PathBuf};
use std::process::Command;

/// A program that takes more of `std` than most, and one that takes less.
const APP: &str = "module app;
use std::bits::unsigned;
use std::fixed::sfixed;
pub fn next<N: natural>(x: unsigned<N>) -> unsigned<N> { return x + 1; }
#[test] entity Tb {}
impl Tb { process {
    let x: unsigned<8> = 255;
    let y: sfixed<8, 4> = sfixed<8, 4>(1.5);
    assert_eq!(next(x), 0);
    print!(\"{} {}\", next(x), y + y);
} }
";
const SMALL: &str = "module small;
#[test] entity Tb {} impl Tb { process { assert!(1 + 1 == 2); } }
";

struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Self {
        let directory =
            std::env::temp_dir().join(format!("siox_stored_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let project = Self(directory);
        project.write("app.siox", APP);
        project.write("small.siox", SMALL);
        project
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.0.join(path), text).unwrap();
    }

    fn read(&self, path: &str) -> Vec<u8> {
        std::fs::read(self.0.join(path)).unwrap()
    }

    /// What `sioxc` says, with this cache.
    #[track_caller]
    fn sioxc(&self, cache: &str, std: &Path, arguments: &[&str]) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .arg("--std")
            .arg(std)
            .args(arguments)
            .env("SIOX_CACHE_DIR", cache)
            .current_dir(&self.0)
            .output()
            .unwrap();
        let text = [output.stdout, output.stderr].concat();
        let text = String::from_utf8(text).unwrap();
        assert!(output.status.success(), "{arguments:?}: {text}");
        text
    }

    /// The program `app` as LLVM text, and what `sioxc` says.
    #[track_caller]
    fn app(&self, cache: &str) -> String {
        self.sioxc(
            cache,
            &std_root(),
            &["app.siox", "--test", "--emit", "llvm-ir"],
        )
    }

    /// The stored libraries, by name.
    fn stored(&self) -> Vec<String> {
        let entries = std::fs::read_dir(self.0.join("cache")).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| !name.ends_with(".imports") && !name.ends_with(".tables"))
            .collect();
        names.sort();
        names
    }
}

fn std_root() -> PathBuf {
    concat!(env!("CARGO_MANIFEST_DIR"), "/std").into()
}

#[test]
fn the_second_build_reads_what_the_first_one_stored() {
    let project = Project::new("reused");
    let without = project.app("");
    assert!(!project.0.join("cache").exists());
    assert_eq!(without, project.app("cache"));
    let [file] = &project.stored()[..] else {
        panic!("{:?}", project.stored())
    };
    let file = format!("cache/{file}");
    let bytes = project.read(&file);
    assert_eq!(without, project.app("cache"));

    // It is read: one that is damaged is noticed, done without, and written again.
    let mut damaged = bytes.clone();
    *damaged.last_mut().unwrap() ^= 1;
    for damaged in [&damaged[..], &bytes[..bytes.len() / 2], b""] {
        std::fs::write(project.0.join(&file), damaged).unwrap();
        assert_eq!(without, project.app("cache"));
        assert!(project.read(&file) == bytes);
    }
    std::fs::write(project.0.join(&file), &bytes[..]).unwrap();

    // Other imports that take the same modules use the same file.
    let imports = "use std::bits::{unsigned, signed};\nuse std::logic::Bit;";
    let other = APP.replace("use std::bits::unsigned;", imports);
    project.write("app.siox", &other);
    project.app("cache");
    assert_eq!(project.stored().len(), 1);
    let small = ["small.siox", "--test", "--emit", "llvm-ir"];
    project.sioxc("cache", &std_root(), &small);
    assert_eq!(project.stored().len(), 2);
}

#[test]
fn a_changed_std_is_checked_again() {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let path = entry.unwrap().path();
            let target = to.join(path.file_name().unwrap());
            match path.is_dir() {
                true => copy(&path, &target),
                false => drop(std::fs::copy(&path, &target).unwrap()),
            }
        }
    }
    let project = Project::new("changed");
    let std = project.0.join("std");
    copy(&std_root(), &std);
    let run = || {
        let build = ["app.siox", "--test", "-o", "app.bin"];
        project.sioxc("cache", &std, &build);
        let output = Command::new(project.0.join("app.bin")).output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    let program = "module app;
use std::added::answer;
#[test] entity Tb {} impl Tb { process { print!(\"{}\", answer()); } }
";
    project.write("app.siox", program);
    for answer in ["41", "42"] {
        let module =
            format!("module std::added; pub fn answer() -> integer {{ return {answer}; }}");
        std::fs::write(std.join("added.siox"), module).unwrap();
        assert!(run().contains(answer));
        assert!(run().contains(answer));
    }
    assert_eq!(project.stored().len(), 2);
}

/// Nothing to write to, or not a directory at all.
#[test]
fn a_build_works_without_a_place_to_store() {
    let project = Project::new("nowhere");
    let without = project.app("");
    assert_eq!(without, project.app("app.siox"));
    assert_eq!(without, project.app("app.siox/below"));
    assert_eq!(project.read("app.siox"), APP.as_bytes());
}

/// A library names the modules of `std` it was checked with, and dependency
/// information lists their files, wherever they came from.
#[test]
fn what_is_written_does_not_depend_on_it() {
    let project = Project::new("written");
    let arguments = [
        "app.siox",
        "--emit",
        "metadata",
        "-o",
        "app.smeta",
        "--dep-info",
        "app.d",
    ];
    let build = |cache: &str| {
        project.sioxc(cache, &std_root(), &arguments);
        let info = String::from_utf8(project.read("app.d")).unwrap();
        let mut files: Vec<_> = info.split_whitespace().map(str::to_string).collect();
        files.sort();
        (project.read("app.smeta"), files)
    };
    let without = build("");
    assert!(without.1.iter().any(|file| file.ends_with("std/bits.siox")));
    let first = build("cache");
    let second = build("cache");
    assert_eq!(project.stored().len(), 1);
    assert_eq!(without.1, first.1);
    assert_eq!(first.1, second.1);
    let header = |bytes: &[u8]| siox::library::header(bytes).unwrap();
    assert_eq!(header(&without.0).interface, header(&first.0).interface);
    assert!(first.0 == second.0);
}

/// A program is the same byte for byte whether it reads `std`, stores it, or finds what
/// a program with other imports stored: also the numbers of the files in it.
#[test]
fn the_program_does_not_depend_on_who_stored_it() {
    let project = Project::new("order");
    // Its rotation and conversion can fail at a place in `std`.
    let app = |imports: &str| {
        format!(
            "module app; {imports} #[test] entity Tb {{}} impl Tb {{ process {{
                let x: unsigned<8> = 9; let r: real = 2.5;
                let y: sfixed<8, 4> = sfixed<8, 4>(r);
                print!(\"{{}} {{}}\", x.rotate_left(1), y); }} }}"
        )
    };
    let one = app("use std::bits::unsigned; use std::fixed::sfixed;");
    let other = app("use std::fixed::sfixed; use std::logic::Bit; use std::bits::unsigned;");
    project.write("app.siox", &one);
    let stored = project.app("cache");
    assert!(stored.contains("std/fixed.siox") && stored.contains("std/bits.siox"));
    assert_eq!(stored, project.app("cache"));
    std::fs::remove_dir_all(project.0.join("cache")).unwrap();
    project.write("app.siox", &other);
    project.app("cache");
    assert_eq!(project.stored().len(), 1);
    project.write("app.siox", &one);
    assert_eq!(stored, project.app("cache"));
    assert_eq!(project.stored().len(), 1);
}

/// The files that were used last stay.
#[test]
fn old_files_are_removed() {
    let project = Project::new("old");
    project.app("cache");
    let used = project.stored();
    let long_ago = std::time::SystemTime::UNIX_EPOCH;
    let make = |name: &str, time| {
        let path = project.0.join("cache").join(name);
        let file = std::fs::File::create(path).unwrap();
        file.set_modified(time).unwrap();
    };
    let file = project.0.join("cache").join(&used[0]);
    let file = std::fs::File::options().write(true).open(file).unwrap();
    file.set_modified(long_ago).unwrap();
    make("other", long_ago);
    let later = long_ago + std::time::Duration::from_secs(60);
    (0..80).for_each(|n| make(&format!("std-{n}.smeta"), later));
    project.app("cache");
    let small = ["small.siox", "--test", "--emit", "llvm-ir"];
    project.sioxc("cache", &std_root(), &small);
    let stored = project.stored();
    assert!(stored.contains(&used[0]), "{stored:?}");
    assert!(stored.contains(&"other".to_string()));
    // With the table of imports, logic tables, and `other`.
    let every = std::fs::read_dir(project.0.join("cache")).unwrap().count();
    assert_eq!(every, 64 + 1);
}

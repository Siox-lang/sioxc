//! The logic tables of `std` are computed once and kept beside the stored `std`; a build
//! that reads them gives what one that computes them does.
#![cfg(feature = "llvm")]

use std::path::PathBuf;
use std::process::Command;

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Project {
    fn new(name: &str, app: &str) -> Self {
        let directory =
            std::env::temp_dir().join(format!("siox_tables_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("app.siox"), app).unwrap();
        Self(directory)
    }

    /// The program as LLVM text, which holds the tables it uses.
    #[track_caller]
    fn build(&self, cache: &str) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(["app.siox", "--test", "--emit", "llvm-ir"])
            .env("SIOX_CACHE_DIR", cache)
            .current_dir(&self.0)
            .output()
            .unwrap();
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        assert!(output.status.success(), "{text}");
        text
    }

    /// What the program prints.
    fn run(&self, cache: &str) -> String {
        let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(["app.siox", "--test", "-o", "tests"])
            .env("SIOX_CACHE_DIR", cache)
            .current_dir(&self.0)
            .output()
            .unwrap();
        assert!(built.status.success(), "{built:?}");
        let output = Command::new(self.0.join("tests")).output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    /// The files with tables.
    fn tables(&self) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(self.0.join("cache")).unwrap();
        let paths = entries.map(|entry| entry.unwrap().path());
        paths
            .filter(|path| path.extension().is_some_and(|end| end == "tables"))
            .collect()
    }
}

/// Unknown values, so that the tables matter, in hardware and in a test.
fn app(more: &str, setup: &str, value: &str) -> String {
    format!(
        "module app; use std::logic::Logic; {more}
        entity Gate {{ a: Logic in, b: Logic in, y: Logic out }}
        impl Gate {{ y = (a and b) xor not (a or b); }}
        #[test] entity Tb {{}}
        impl Tb {{
            let a: Logic = 'X'; let b: Logic = '0'; let y: Logic;
            let gate: Gate = {{ .a = a, .b = b, .y = y }};
            process {{ await 1ns; {setup} print!(\"{{}} {{}}\", y, {value}); }}
        }}"
    )
}

#[test]
fn kept_tables_give_the_program_that_computed_ones_do() {
    let project = Project::new("kept", &app("", "", "a nand b"));
    let computed = project.build("");
    assert_eq!(computed, project.build("cache"));
    let [file] = &project.tables()[..] else {
        panic!("{:?}", project.tables())
    };
    let bytes = std::fs::read(file).unwrap();
    assert_eq!(computed, project.build("cache"));

    // One that is damaged is computed again.
    let mut damaged = bytes.clone();
    *damaged.last_mut().unwrap() ^= 1;
    for damaged in [&damaged[..], &bytes[..bytes.len() / 2], b""] {
        std::fs::write(file, damaged).unwrap();
        assert_eq!(computed, project.build("cache"));
        assert!(std::fs::read(file).unwrap() == bytes);
    }
}

/// An operator that a program adds to `Logic` is not in the kept tables, and does not get
/// into them.
#[test]
fn a_program_with_its_own_operator_of_logic_computes_the_tables() {
    let more = "struct Flip { pub on: Bool }
        impl And<Flip, Logic> for Logic {
            fn and(rhs: Flip) -> Logic { if rhs.on { return not self; } return self; }
        }";
    let plain = app("", "", "b");
    let own = app(more, "let flip: Flip = { .on = true };", "b and flip");
    let project = Project::new("own", &own);
    let computed = project.build("");
    assert_eq!(computed, project.build("cache"));
    // Its own operator is what ran, and not `Logic`'s: `'0' and flip` is `not '0'`.
    for cache in ["", "cache"] {
        let printed = project.run(cache);
        assert!(printed.contains("'X' '1'"), "{printed}");
    }
    let size = || std::fs::metadata(&project.tables()[0]).unwrap().len();
    // Those of `ULogic` and others are the same as ever.
    let without_logic = size();
    std::fs::write(project.0.join("app.siox"), &plain).unwrap();
    let plain = project.build("");
    assert_eq!(plain, project.build("cache"));
    assert_eq!(plain, project.build("cache"));
    assert_eq!(project.tables().len(), 1);
    assert!(size() > without_logic);
    std::fs::write(project.0.join("app.siox"), &own).unwrap();
    assert_eq!(computed, project.build("cache"));
    // Nor is it taken from the tables of `Logic` that the plain program left.
    let printed = project.run("cache");
    assert!(printed.contains("'X' '1'"), "{printed}");
}

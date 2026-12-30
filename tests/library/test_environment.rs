//! What std and the test runner give a testbench of the simulation around it:
//! the time (`std::sim::now`), files (`std::fs::write`, `append`), arguments
//! (`std::env::arg`), standard error (`eprint!`), and the directives `#[should_fail]` and `#[ignore]`.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;
use std::process::Command;

struct Built {
    directory: PathBuf,
    binary: PathBuf,
    diagnostics: String,
    succeeded: bool,
}

/// Compile `source` as a test executable in a new directory of its own.
fn build(name: &str, source: &str) -> Built {
    let directory = std::env::temp_dir().join(format!("siox_env_{}_{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let binary = directory.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(directory.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    Built {
        directory,
        binary,
        diagnostics: compilation.render_diagnostics(),
        succeeded: compilation.succeeded(),
    }
}

impl Built {
    /// Run with `arguments`: the exit code, stdout and stderr.
    fn run(&self, arguments: &[&str]) -> (Option<i32>, String, String) {
        assert!(self.succeeded, "{}", self.diagnostics);
        let run = Command::new(&self.binary).args(arguments).output().unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (run.status.code(), text(&run.stdout), text(&run.stderr))
    }
}

#[test]
fn now_is_the_time_of_the_current_cycle() {
    let built = build(
        "now",
        r#"module m;
use std::sim::now;
entity Inv { a: Bit in, b: Bit out }
impl Inv { b = not a; }
#[test] entity Tb {}
impl Tb {
    let started: time = now();
    let a: Bit = '0';
    let b: Bit;
    let u: Inv = { .a = a, .b = b };
    process {
        assert!(now() == 0ns and started == 0ns, "a test starts at zero");
        await 10ns;
        let before: time = now();
        a = '1';
        await b == '0';
        assert!(now() == before and before == 10ns, "delta cycles take no time");
        await 1ps;
        print!("<{} {}>", integer(now()), integer(now() - before));
    }
}
"#,
    );
    let (code, out, _) = built.run(&[]);
    assert!(code == Some(0) && out.contains("<10001000 1000>"), "{out}");
}

#[test]
fn files_are_written_and_appended_beside_the_source() {
    let built = build(
        "files",
        r#"module m;
use std::fs;
#[test] entity Tb {}
impl Tb { process {
    fs::write("out.txt", "old text");
    fs::write("out.txt", "a\n");
    let text: String = "héé";
    fs::append("out.txt", text);
    for i in 0..2 { fs::append("out.txt", format!(" {}", i)); }
    print!("<{}>", read<String>("out.txt"));
    let name: String = "new";
    fs::append(format!("{}.txt", name), "x\0y");
    fs::write("empty.txt", "");
} }
"#,
    );
    let (code, out, _) = built.run(&[]);
    assert!(code == Some(0) && out.contains("<a\nhéé 0 1 2>"), "{out}");
    let read = |name: &str| std::fs::read(built.directory.join(name)).unwrap();
    assert_eq!(read("out.txt"), "a\nhéé 0 1 2".as_bytes());
    assert_eq!(read("new.txt"), b"x\0y");
    assert_eq!(read("empty.txt"), b"");
}

#[test]
fn a_file_that_cannot_be_written_stops_the_test_and_is_named() {
    let built = build(
        "unwritable",
        r#"module m;
use std::fs;
#[test] entity Tb {}
impl Tb { process {
    fs::write("missing/out.txt", "x");
    print!("went on");
} }
fn log(text: String) { fs::append("missing/log.txt", text); }
#[test] entity InFunction {}
impl InFunction { process {
    for i in 0..2 { log(format!("{}", i)); }
    print!("went on");
} }
"#,
    );
    let (code, out, _) = built.run(&[]);
    assert!(
        code == Some(1) && !out.contains("went on") && out.contains("2 failed"),
        "{out}"
    );
    for expected in [
        "missing/out.txt\"): cannot open file: No such file or directory",
        "fs::write(\"missing/out.txt\", \"x\");",
        "missing/log.txt\"): cannot open file: No such file or directory",
    ] {
        assert!(out.contains(expected), "{expected} in {out}");
    }
}

/// What a failing argument computes is a stand-in: nothing may be written of
/// it, and the failure reported is the argument's.
#[test]
fn a_failing_argument_stops_the_test_before_the_file_is_written() {
    let built = build(
        "arguments",
        r#"module m;
use std::fs;
#[test] entity Divides {}
impl Divides { process {
    let zero: integer = 0;
    fs::write("divides.txt", format!("{}", 10 / zero));
    print!("went on");
} }
#[test] entity Indexes {}
impl Indexes { process {
    let store: Vec<integer> = [1, 2];
    let at: integer = 5;
    fs::append("indexes.txt", format!("{}", store[at]));
    print!("went on");
} }
#[test] entity Names {}
impl Names { process {
    let names: [integer; 2] = [1, 2];
    let at: integer = 5;
    fs::write(format!("names{}.txt", names[at]), "x");
    print!("went on");
} }
"#,
    );
    let (code, out, _) = built.run(&[]);
    assert!(
        code == Some(1) && !out.contains("went on") && out.contains("3 failed"),
        "{out}"
    );
    assert!(
        out.contains("division by zero") && out.contains("index 5 is outside"),
        "{out}"
    );
    let written: Vec<_> = std::fs::read_dir(&built.directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".txt"))
        .collect();
    assert!(written.is_empty(), "{written:?}");
}

#[test]
fn a_test_reads_the_arguments_of_the_command_line() {
    let built = build(
        "arg",
        r#"module m;
use std::env;
#[test] entity Tb {}
impl Tb { process {
    print!("<{:?} {:?} {:?} {:?}>", env::arg("seed"), env::arg("fast"), env::arg("se"), env::arg(""));
    let runs: integer = match env::arg("runs") {
        Option::Some(text) => text.len(),
        Option::None => 0,
    };
    print!("<{}>", runs);
} }
"#,
    );
    let (code, out, _) = built.run(&[]);
    assert!(
        code == Some(0) && out.contains("<None None None None>") && out.contains("<0>"),
        "{out}"
    );
    let (code, out, _) = built.run(&[
        "--arg",
        "seed=1",
        "--arg=fast",
        "Tb",
        "--arg",
        "seed=a=b",
        "--arg=runs=100",
    ]);
    assert!(
        code == Some(0)
            && out.contains("<Some(\"a=b\") Some(\"\") None None>")
            && out.contains("<3>"),
        "{out}"
    );
    for wrong in [&["--arg"][..], &["--arg="], &["--arg", "=5"]] {
        let (code, _, err) = built.run(wrong);
        assert!(
            code == Some(2) && err.contains("--arg requires NAME=VALUE"),
            "{wrong:?}: {err}"
        );
    }
    let (code, _, err) = built.run(&["Tb", "seed=5"]);
    assert!(
        code == Some(2) && err.contains("unexpected argument: seed=5") && err.contains("--arg"),
        "{err}"
    );
    let (code, out, _) = built.run(&["--help"]);
    assert!(
        code == Some(0) && out.contains("--arg NAME[=VALUE]") && out.contains("--include-ignored"),
        "{out}"
    );
}

const DIRECTIVES: &str = r#"module m;
#[test] entity Plain {}
impl Plain { process { print!("ran plain"); } }
#[test] #[should_fail] entity Fails {}
impl Fails { process { await 1ns; assert!(false, "as meant"); } }
#[should_fail] #[test] entity Holds {}
impl Holds { process { assert!(true, "fine"); } }
#[test] #[ignore] entity Slow {}
impl Slow { process { print!("ran slow"); } }
"#;

#[test]
fn should_fail_passes_exactly_when_the_test_fails() {
    let built = build("should_fail", DIRECTIVES);
    let (code, out, _) = built.run(&[]);
    assert_eq!(code, Some(1), "{out}");
    for expected in [
        "\nrunning 4 tests\n",
        "\ntest m::Plain ... ok\n",
        "\ntest m::Fails - should fail ... ok\n",
        "\ntest m::Holds - should fail ... FAILED\n    the test did not fail, which its #[should_fail] expects\n",
        "\ntest m::Slow ... ignored\n",
        "\ntest result: FAILED. 2 passed; 1 failed; 1 ignored; 0 filtered out\n",
    ] {
        assert!(out.contains(expected), "{expected} in {out}");
    }
    let (code, out, _) = built.run(&["Fails"]);
    assert!(
        code == Some(0)
            && out.contains("test result: ok. 1 passed; 0 failed; 3 filtered out")
            && !out.contains("as meant"),
        "{out}"
    );
}

#[test]
fn an_ignored_test_runs_only_when_asked_for() {
    let built = build("ignore", DIRECTIVES);
    let (code, out, _) = built.run(&["--ignored"]);
    assert!(
        code == Some(0)
            && out.contains("ran slow")
            && out.contains("running 1 test\n")
            && out.contains("test m::Slow ... ok")
            && out.contains("1 passed; 0 failed; 3 filtered out"),
        "{out}"
    );
    let (_, out, _) = built.run(&["--include-ignored"]);
    assert!(
        out.contains("ran slow")
            && out.contains("ran plain")
            && out.contains("3 passed; 1 failed; 0 filtered out"),
        "{out}"
    );
    let (_, out, _) = built.run(&["Slow"]);
    assert!(
        !out.contains("ran slow") && out.contains("0 passed; 0 failed; 1 ignored; 3 filtered out"),
        "{out}"
    );
    // One name a line, as tools read it.
    let (_, out, _) = built.run(&["--list"]);
    assert_eq!(out, "m::Plain\nm::Fails\nm::Holds\nm::Slow\n");
    let (_, out, _) = built.run(&["--list", "--ignored"]);
    assert_eq!(out, "m::Slow\n");
}

#[test]
fn eprint_writes_to_standard_error() {
    let built = build(
        "eprint",
        r#"module m;
#[test] entity Tb {}
impl Tb { process {
    eprint!("note {} {:?}", 3, "x");
    print!("out");
    let store: Vec<integer> = [1];
    let at: integer = 5;
    eprint!("value {}", store[at]);
    print!("went on");
} }
"#,
    );
    let (code, out, err) = built.run(&[]);
    assert!(
        code == Some(1) && out.contains("\nout\n") && !out.contains("\nwent on"),
        "{out}"
    );
    // The line of a failing argument is not written.
    assert_eq!(err, "note 3 \"x\"\n");
    let refused = build(
        "eprint_hardware",
        "module m;\nentity E { a: Bit in }\nimpl E { process { eprint!(\"x\"); } }\n",
    );
    assert!(
        refused
            .diagnostics
            .contains("is only available in a testbench")
            && refused
                .diagnostics
                .contains("in this invocation of `eprint!`"),
        "{}",
        refused.diagnostics
    );
}

/// Nothing changes in the output of tests without the directives.
#[test]
fn ordinary_tests_report_as_before() {
    let built = build(
        "ordinary",
        "module m;\n#[test] entity A {}\nimpl A { process { assert!(true, \"\"); } }\n\
         #[test] entity B {}\nimpl B { process { assert!(false, \"no\"); } }\n",
    );
    let (_, out, _) = built.run(&[]);
    assert!(
        out.starts_with("\nrunning 2 tests\ntest m::A ... ok\ntest m::B ... FAILED\n    no\n")
            && out.ends_with("\n\ntest result: FAILED. 1 passed; 1 failed; 0 filtered out\n"),
        "{out}"
    );
}

#[test]
fn hardware_has_no_simulator_to_ask() {
    let built = build(
        "hardware",
        r#"module m;
use std::sim::now;
use std::fs;
fn later() -> time { return now() + 1ns; }
entity E { t: integer out }
impl E {
    let a: time = now();
    let b: time = later();
    process { fs::write("x", "y"); t = 1; }
}
#[should_fail] entity NoTest {}
extern "runtime" { fn own() -> integer; }
"#,
    );
    assert!(!built.succeeded);
    for expected in [
        "`now` is only available in a testbench",
        "`later` reaches `now`, which only a testbench can run",
        "`std::fs::write` is only available in a testbench",
        "`#[should_fail]` needs a test, and `NoTest` is none",
        "`extern \"runtime\"` is reserved for `std`",
    ] {
        let text = &built.diagnostics;
        assert!(text.contains(expected), "{expected} in {text}");
    }
}

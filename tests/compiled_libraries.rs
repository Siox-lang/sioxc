//! Programs that use compiled libraries (`--emit metadata`, `--extern`, `-L`): the
//! library's source is gone, and messages, output and waveforms are those of the
//! build that reads the source.
#![cfg(feature = "llvm")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(output: &Output) -> String {
    let [out, err] = [&output.stdout, &output.stderr].map(|bytes| String::from_utf8_lossy(bytes));
    format!("{out}{err}")
}

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let directory =
            std::env::temp_dir().join(format!("siox_compiled_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(directory.join("deps")).unwrap();
        let project = Self(directory);
        for (path, text) in files {
            project.write(path, text);
        }
        project
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn sioxc(&self, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(arguments)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }

    #[track_caller]
    fn compiles(&self, arguments: &[&str]) {
        let output = self.sioxc(arguments);
        assert!(output.status.success(), "{arguments:?}: {}", text(&output));
    }

    #[track_caller]
    fn refused(&self, arguments: &[&str], message: &str) {
        let output = self.sioxc(arguments);
        assert!(!output.status.success(), "{arguments:?} succeeded");
        assert!(text(&output).contains(message), "{}", text(&output));
    }

    /// Compile a library to `deps`, with these options, and delete its source.
    #[track_caller]
    fn library(&self, name: &str, options: &[&str]) {
        let (source, file) = (format!("{name}.siox"), format!("deps/{name}.smeta"));
        let mut arguments = vec![source.as_str(), "--emit", "metadata", "-o", &file];
        arguments.extend(options);
        self.compiles(&arguments);
        std::fs::remove_file(self.0.join(&source)).unwrap();
        let _ = std::fs::remove_dir_all(self.0.join(name));
    }

    /// Build the tests of `app.siox` with these options and run them: what they print,
    /// and the waveforms.
    #[track_caller]
    fn runs(&self, options: &[&str]) -> (String, String) {
        let binary = self.0.join("app.bin");
        let mut arguments = vec!["app.siox", "--test", "-o", "app.bin"];
        arguments.extend(options);
        self.compiles(&arguments);
        let waves = self.0.join("app.vcd");
        let output = Command::new(Path::new(&binary))
            .arg("-o")
            .arg(&waves)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        let waves = std::fs::read_to_string(waves).unwrap();
        // It says when it was written.
        let waves = waves.split("$end").skip(1).collect::<Vec<_>>().join("$end");
        (text(&output), waves)
    }
}

/// Everything a program can take from a library: macros, operators, enums with
/// payloads, traits, derived impls, generic functions and entities, entity methods,
/// aliases, constants, views, tuples.
const BASE: &str = r#"module base;
use std::bits::unsigned;
pub const DEPTH: integer = 4;
pub type Byte = unsigned<8>;
pub macro double($x: expr) { $x + $x }
#[derive(Eq, Ord)]
pub struct Pair<T> { pub a: T, pub b: T }
pub enum Shape { Round(integer), Box { w: integer, h: integer }, Flat }
pub trait Score { fn score() -> integer; fn twice() -> integer { return self.score() * 2; } }
impl Score for Shape {
    fn score() -> integer {
        return match self {
            Shape::Round(r) => r,
            Shape::Box { w, h } => w * h,
            Shape::Flat => 0
        };
    }
}
impl BinaryOperator<"plus3", unsigned<8>, unsigned<8>> for unsigned<8> {
    attr precedence = 55;
    fn apply(rhs: unsigned<8>) -> unsigned<8> { return self + rhs + 3; }
}
pub fn larger<T: Ord>(a: T, b: T) -> T { if a > b { return a; } return b; }
pub fn split(x: integer) -> (integer, Bool) { return (x / 2, x % 2 == 1); }
pub struct Stream { pub valid: Logic, pub data: unsigned<8> }
pub view Source for Stream { valid out, data out }
pub view Sink for Stream { valid in, data in }
"#;

const FIFO: &str = r#"module fifo;
use std::bits::unsigned;
use base::{larger, split, double, Shape, Score, Stream, Source, Sink, Byte};
use fifo::count::Counter;
pub entity Register<N: natural> { clk: Logic in, d: unsigned<N> in, q: unsigned<N> out }
impl<N: natural> Register<N> {
    let held: unsigned<N> = 0;
    process { if clk.rising() { held = d; } }
    q = held;
}
pub entity Producer { clk: Logic in, bus: Stream Source }
impl Producer {
    let count: Byte;
    let c: Counter = { .clk = clk, .q = count };
    bus.data = count;
    bus.valid = '1';
}
pub entity Total { clk: Logic in, bus: Stream Sink, sum: unsigned<8> out }
impl Total {
    let total: unsigned<8> = 0;
    process { if clk.rising() and bus.valid == '1' { total = total + bus.data; } }
    sum = total;
}
pub fn best(x: integer, y: integer) -> integer {
    let (half, odd): (integer, Bool) = split(larger(x, y));
    if odd { return double!(half) + 1; }
    return Shape::Box { .w = half, .h = 2 }.score();
}
"#;

const COUNT: &str = r#"module fifo::count;
use std::bits::unsigned;
pub entity Counter { clk: Logic in, q: unsigned<8> out }
impl Counter {
    let count: unsigned<8> = 0;
    process { if clk.rising() { count = count + 1; } }
    q = count;
}
"#;

const APP: &str = r#"module app;
use std::bits::unsigned;
use base::{Pair, Shape, Score, double, larger, split, Byte, DEPTH, Stream};
use fifo::{Register, Producer, Total, best};
use fifo::count::Counter;
#[test] entity Tb {}
impl Tb {
    let clk: Logic = '0';
    let q: unsigned<8>;
    let r: unsigned<8>;
    let wide: unsigned<5>;
    let sum: unsigned<8>;
    let bus: Stream;
    let c: Counter = { .clk = clk, .q = q };
    let reg: Register<8> = { .clk = clk, .d = q, .q = r };
    let small: Register<5> = { .clk = clk, .d = 9, .q = wide };
    let p: Producer = { .clk = clk, .bus = bus };
    let t: Total = { .clk = clk, .bus = bus, .sum = sum };
    clk = not clk after 5ns;
    process {
        let one: Byte = 1;
        let pair: Pair<integer> = { .a = double!(4), .b = -1 };
        let other: Pair<integer> = { .a = 2, .b = 5 };
        let (half, odd): (integer, Bool) = split(7);
        print!("{} {} {}\n", larger(pair, other).a, half, odd);
        print!("{} {}\n", Shape::Round(3).twice(), Shape::Box { .w = 2, .h = DEPTH }.score());
        print!("{} {}\n", one plus3 one, larger(one, 7));
        print!("{} {}\n", best(4, 9), best(8, 1));
        await 52ns;
        print!("{} {} {} {}\n", q, r, wide, sum);
    }
}
"#;

fn project(name: &str) -> Project {
    Project::new(
        name,
        &[
            ("base.siox", BASE),
            ("fifo.siox", FIFO),
            ("fifo/count.siox", COUNT),
            ("app.siox", APP),
        ],
    )
}

const FROM_SOURCE: [&str; 4] = ["--module", "base=base.siox", "--module", "fifo=fifo.siox"];
const COMPILED: [&str; 4] = [
    "--extern",
    "base=deps/base.smeta",
    "--extern",
    "fifo=deps/fifo.smeta",
];

#[test]
fn a_program_is_the_same_with_the_library_compiled() {
    let project = project("same");
    let source = project.runs(&FROM_SOURCE);
    assert!(source.0.contains("8 3 true\n"), "{}", source.0);
    assert!(source.1.contains("$var"), "{}", source.1);
    let debug = project.runs(&[&FROM_SOURCE[..], &["-g"]].concat());
    project.library("base", &[]);
    project.library("fifo", &COMPILED[..2]);
    assert_eq!(source, project.runs(&COMPILED));
    assert_eq!(debug, project.runs(&[&COMPILED[..], &["-g"]].concat()));
}

/// The program names the library as it likes; the library keeps its own name.
#[test]
fn a_library_goes_by_another_name() {
    let app = "module app;
use words::{Shape, Score, double};
#[test] entity Tb {}
impl Tb { process {
    let words: integer = 1;
    print!(\"{} {}\\n\", double!(Shape::Round(4).score()), words::double_it(words));
} }
";
    let base = format!("{BASE}pub fn double_it(x: integer) -> integer {{ return 2 * x; }}\n");
    let project = Project::new("alias", &[("base.siox", &base), ("app.siox", app)]);
    project.library("base", &[]);
    let (printed, _) = project.runs(&["--extern", "words=deps/base.smeta"]);
    assert!(printed.contains("8 2\n"), "{printed}");
}

/// A library of a library is found by what it is, in the named directories, and is
/// not the program's to use.
#[test]
fn a_library_of_a_library_is_found_in_a_directory() {
    let app = "module app;
use fifo::best;
#[test] entity Tb {}
impl Tb { process { print!(\"{}\\n\", best(4, 9)); } }
";
    let project = project("nested");
    project.write("app.siox", app);
    project.library("base", &[]);
    project.library("fifo", &COMPILED[..2]);
    std::fs::rename(
        project.0.join("deps/base.smeta"),
        project.0.join("deps/any-name.smeta"),
    )
    .unwrap();
    let fifo = COMPILED[2..].to_vec();
    let arguments = |options: &[&'static str]| {
        let start = ["app.siox", "--test", "-o", "app.bin"];
        [&start[..], &fifo, options].concat()
    };
    project.refused(
        &arguments(&[]),
        "was compiled with `base`, which this build does not have",
    );
    let found = ["-L", "dependency=deps"];
    let (printed, _) = project.runs(&[&fifo[..], &found].concat());
    assert!(printed.contains("9\n"), "{printed}");
    project.write("app.siox", &app.replace("fifo::best", "base::split"));
    project.refused(&arguments(&found), "`base` is in a library of a library");
}

#[test]
fn what_does_not_belong_together_is_refused() {
    let project = project("refused");
    project.library("base", &[]);
    project.library("fifo", &COMPILED[..2]);
    let build = |options: &[&'static str]| {
        let start = ["app.siox", "--test", "-o", "app.bin"];
        [&start[..], options].concat()
    };
    // Another build of a library.
    project.write(
        "base.siox",
        &BASE.replace("DEPTH: integer = 4", "DEPTH: integer = 5"),
    );
    project.library("base", &[]);
    project.refused(
        &build(&COMPILED),
        "was compiled with another build of `base`",
    );
    // Two of one name.
    project.write("base.siox", BASE);
    project.compiles(&["base.siox", "--emit", "metadata", "-o", "deps/other.smeta"]);
    let two = [
        "--extern",
        "base=deps/base.smeta",
        "--extern",
        "b=deps/other.smeta",
    ];
    project.refused(&build(&two), "both hold module `base`");
    // A module of the program that a library it uses has as well.
    let own = ["base.siox", "--emit", "metadata", "-o", "x.smeta"];
    project.refused(
        &[&own[..], &["--extern", "b=deps/other.smeta"]].concat(),
        "module `base` is given as source, and is in library",
    );
    // Not a library at all.
    project.refused(&build(&["--extern", "base=app.siox"]), "library app.siox: ");
    project.refused(&build(&["--extern", "base"]), "expected NAME=PATH");
    project.refused(&build(&["-L", "deps"]), "expected dependency=DIR");
}

/// A library reports its own lints, and an error it makes is not written.
#[test]
fn a_library_reports_its_own_faults() {
    let lib = "module lib;
pub fn first<T>(x: T) -> integer { let unused: integer = 1; return x.no_such(); }
pub fn plain() -> integer { let unused: integer = 1; return 2; }
";
    let app = "module app;
use lib::plain;
#[test] entity Tb {}
impl Tb { process { assert!(plain() == 2); } }
";
    let project = Project::new("lints", &[("lib.siox", lib), ("app.siox", app)]);
    let library = ["lib.siox", "--emit", "metadata", "-o", "deps/lib.smeta"];
    let warned = text(&project.sioxc(&library));
    let consumer = ["app.siox", "--test", "-o", "app.bin", "-D", "warnings"];
    let consumer = [&consumer[..], &["--extern", "lib=deps/lib.smeta"]].concat();
    assert!(
        !text(&project.sioxc(&consumer)).contains("lib.siox"),
        "{warned}"
    );
    project.compiles(&consumer);
    // A generic body is checked for the program's types, and shown.
    project.write(
        "app.siox",
        &app.replace("lib::plain", "lib::first")
            .replace("plain()", "first(3)"),
    );
    std::fs::remove_file(project.0.join("lib.siox")).unwrap();
    project.refused(&consumer, "return x.no_such();");
    project.write(
        "lib.siox",
        "module lib; pub fn f() -> integer { return true; }",
    );
    std::fs::remove_file(project.0.join("deps/lib.smeta")).unwrap();
    project.refused(&library, "error");
    assert!(!project.0.join("deps/lib.smeta").exists());
}

/// A build tool sees the file that was read, not the source it was made from.
#[test]
fn dependency_info_lists_the_library_file() {
    let project = project("depinfo");
    project.library("base", &[]);
    project.library("fifo", &COMPILED[..2]);
    let info = ["app.siox", "--test", "-o", "app.bin", "--dep-info", "app.d"];
    project.compiles(&[&info[..], &COMPILED].concat());
    let info = std::fs::read_to_string(project.0.join("app.d")).unwrap();
    for (name, listed) in [
        ("app.siox", true),
        ("deps/base.smeta", true),
        ("deps/fifo.smeta", true),
        ("base.siox", false),
        ("count.siox", false),
    ] {
        assert_eq!(info.contains(name), listed, "{name}: {info}");
    }
}

/// `--crate-name` and `-C metadata` are what other libraries refer to.
#[test]
fn a_library_has_a_name_and_a_version() {
    let project = project("identity");
    project.library("base", &["--crate-name", "base", "-C", "metadata=2.1"]);
    project.library("fifo", &COMPILED[..2]);
    let header = |name: &str| {
        let bytes = std::fs::read(project.0.join(format!("deps/{name}.smeta"))).unwrap();
        siox::library::header(&bytes).unwrap()
    };
    let (base, fifo) = (header("base"), header("fifo"));
    assert_eq!(base.unit.identity.metadata, "2.1");
    assert_eq!(fifo.unit.identity.name, "fifo");
    let [needed] = &fifo.unit.dependencies[..] else {
        panic!("{:?}", fifo.unit)
    };
    assert_eq!(
        (&needed.identity, needed.hash),
        (&base.unit.identity, base.hash)
    );
    project.refused(
        &["app.siox", "-C", "metadata=1", "--emit", "tree"],
        "-C metadata needs --crate-name",
    );
}

/// A library compiled with another one's source holds it, and a build has one copy.
#[test]
fn a_module_compiled_into_a_library_comes_from_there() {
    let library = |name: &str| {
        format!("module {name}; use part::f; pub fn {name}_f() -> integer {{ return f(); }}")
    };
    let (one, two) = (library("one"), library("two"));
    let part = "module part; pub fn f() -> integer { return 1; }";
    let app = "module app;
use one::one_f;
use part::f;
#[test] entity Tb {}
impl Tb { process { print!(\"{} {}\", one_f(), f()); } }
";
    let project = Project::new(
        "bundled",
        &[
            ("one.siox", &one),
            ("two.siox", &two),
            ("app.siox", app),
            ("sources/part.siox", part),
        ],
    );
    let with_part = ["--module", "part=sources/part.siox"];
    project.library("one", &with_part);
    project.library("two", &with_part);
    let (printed, _) = project.runs(&["--extern", "one=deps/one.smeta"]);
    assert!(printed.contains("1 1\n"), "{printed}");
    let start = ["app.siox", "--test", "-o", "app.bin"];
    let one = ["--extern", "one=deps/one.smeta"];
    let two = ["--extern", "two=deps/two.smeta"];
    project.refused(
        &[&start[..], &one, &with_part].concat(),
        "module `part` is given as source, and is in library",
    );
    project.refused(
        &[&start[..], &one, &two].concat(),
        "both hold module `part`",
    );
}

/// Two versions of a library are in one program under names of their own, and a renamed
/// library is still the one its files declare.
#[test]
fn two_versions_of_a_library_have_two_names() {
    let project = project("versions");
    let next = COUNT.replace("count + 1", "count + 2");
    let library = |name: &'static str, file: &'static str| {
        let options = ["fifo.siox", "--emit", "metadata", "-o", file];
        [&options[..], &["--crate-name", name], &COMPILED[..2]].concat()
    };
    project.library("base", &[]);
    project.compiles(&library("fifo_1", "deps/one.smeta"));
    project.write("fifo/count.siox", &next);
    project.compiles(&library("fifo_2", "deps/two.smeta"));
    // One is used by a library, under the name that both declare.
    project.write(
        "old.siox",
        "module old; use fifo::count::Counter; use std::bits::unsigned;
        pub entity Old { clk: Logic in, q: unsigned<8> out }
        impl Old { let c: Counter = { .clk = clk, .q = q }; }",
    );
    let old = ["old.siox", "--emit", "metadata", "-o", "deps/old.smeta"];
    project.compiles(
        &[
            &old[..],
            &["--extern", "fifo=deps/one.smeta"],
            &["-L", "dependency=deps"],
        ]
        .concat(),
    );
    for file in ["fifo.siox", "fifo/count.siox", "old.siox"] {
        std::fs::remove_file(project.0.join(file)).unwrap();
    }
    project.write(
        "app.siox",
        "module app; use fifo::count::Counter; use fifo::best; use old::Old; use std::bits::unsigned;
        #[test] entity Tb {}
        impl Tb {
            let clk: Logic = '0'; let a: unsigned<8>; let b: unsigned<8>;
            let new: Counter = { .clk = clk, .q = a };
            let old: Old = { .clk = clk, .q = b };
            clk = not clk after 5ns;
            process { await 52ns; print!(\"{} {} {}\\n\", a, b, best(4, 9)); }
        }",
    );
    let fifo = [
        "--extern",
        "fifo=deps/two.smeta",
        "--extern",
        "old=deps/old.smeta",
    ];
    let (printed, _) = project.runs(&[&fifo[..], &["-L", "dependency=deps"]].concat());
    assert!(printed.contains("10 5 9\n"), "{printed}");
    project.write("base.siox", BASE);
    project.refused(
        &[
            "base.siox",
            "--emit",
            "metadata",
            "-o",
            "x.smeta",
            "--crate-name",
            "std",
        ],
        "`std` cannot name a library",
    );
}

/// As in a package whose program and library have one name.
#[test]
fn a_program_with_the_name_of_a_library_is_itself() {
    let project = project("own");
    project.library("base", &[]);
    let build = ["base.siox", "--test", "-o", "app.bin"];
    let build = [&build[..], &["--extern", "base=deps/base.smeta"]].concat();
    project.write("base.siox", "module base; #[test] entity Tb {} impl Tb {}");
    project.compiles(&build);
    project.write(
        "base.siox",
        "module base; use base::split; #[test] entity Tb {}",
    );
    project.refused(
        &build,
        "library `base` is not used: a module of the program has",
    );
}

/// One run writes the object and the library, which is the one written alone.
#[test]
fn an_object_and_its_library_are_written_together() {
    let project = project("both");
    let both = [
        "base.siox",
        "--emit",
        "object,metadata",
        "--crate-type",
        "lib",
    ];
    let names =
        project.sioxc(&[&both[..], &["--print", "file-names", "-o", "deps/b-1.o"]].concat());
    assert_eq!(String::from_utf8_lossy(&names.stdout), "b-1.o\nb-1.smeta\n");
    project.compiles(&[&both[..], &["-o", "deps/b-1.o"]].concat());
    assert!(project.0.join("deps/b-1.o").exists());
    let library = std::fs::read(project.0.join("deps/b-1.smeta")).unwrap();
    project.library("base", &[]);
    assert_eq!(
        library,
        std::fs::read(project.0.join("deps/base.smeta")).unwrap()
    );
    project.write("base.siox", BASE);
    project.refused(
        &[&both[..], &["--test"]].concat(),
        "--emit takes one artifact",
    );
    project.refused(
        &["base.siox", "--emit", "ir,metadata"],
        "--emit takes one artifact",
    );
}

//! A pattern's bare name is the variant or the constant that is in scope, as in
//! Rust, and binds a new name only where there is none: `Some(Idle)` after
//! `use self::State::Idle` took every `Some`.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;
use std::process::Command;

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const SHAPES: &str = "module shapes;
pub enum Dir { Up, Down }
pub const TOP: integer = 7;
pub const bottom: integer = 2;
pub use inner::LEFT;
pub fn helper() -> integer { return 1; }
pub macro kind($o: expr) { match $o { Some(TOP) => 1, Some(x) => x, None => 0 } }
";

impl Project {
    fn new(name: &str) -> Self {
        let directory =
            std::env::temp_dir().join(format!("siox_pattern_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let project = Self(directory);
        project.write("shapes.siox", SHAPES);
        project.write(
            "inner.siox",
            "module inner;\npub const LEFT: integer = 11;\n",
        );
        project.write(
            "other.siox",
            "module other;\npub const LEFT: integer = 12;\n",
        );
        project
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }

    fn compile(&self, source: &str, emit: Emit) -> siox::compiler::Compilation {
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory(self.0.join("m.siox"), source.to_string()),
                emit,
            )
            .with_output(self.0.join("m")),
        )
    }

    /// What a program's tests print.
    #[track_caller]
    fn runs(&self, source: &str) -> String {
        let compilation = self.compile(source, Emit::TestExecutable);
        let said = compilation.render_diagnostics();
        assert!(compilation.succeeded(), "{said}");
        let output = Command::new(self.0.join("m")).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{text}");
        text
    }

    #[track_caller]
    fn prints(&self, source: &str, lines: &[&str]) {
        let text = self.runs(source);
        for line in lines {
            assert!(text.contains(line), "{line}: {text}");
        }
    }

    #[track_caller]
    fn refused(&self, source: &str, message: &str) {
        let said = self.compile(source, Emit::Metadata).render_diagnostics();
        assert_eq!(said.matches(message).count(), 1, "{said}");
    }
}

#[test]
fn a_field_names_a_variant_or_a_constant_in_scope() {
    Project::new("field").prints(
        r#"module m;
use shapes::*;
use shapes::Dir::*;
use self::Level::High;
enum Level { Low, High }
enum Cmd { Pair { a: Level, b: integer }, Tup((Level, integer)), Deep((Level, (integer, integer))) }
fn some(x: integer) -> Option<integer> { return Some(x); }
fn dir(o: Option<Dir>) -> integer { return match o { Some(Up) => 1, Some(Down) => 2, None => 3 }; }
fn num(o: Option<integer>) -> integer {
    return match o { Some(TOP) => 1, Some(LEFT) => 2, Some(bottom) => 3, Some(helper) => helper, None => 0 };
}
fn cmd(c: Cmd) -> integer {
    return match c {
        Cmd::Pair { a: High, b } => b,
        Cmd::Pair { b: TOP, .. } => 70,
        Cmd::Pair { b, .. } => 0 - b,
        Cmd::Tup((High, x)) => x,
        Cmd::Tup((_, TOP)) => 71,
        Cmd::Tup((_, z)) => 0 - z,
        Cmd::Deep((High, (TOP, q))) => q,
        Cmd::Deep((_, (p, q))) => p * q,
    };
}
fn either(o: Option<integer>) -> integer {
    match o { Some(TOP) | Some(LEFT) => { return 1; } Some(v) => { return v; } None => {} }
    return 0;
}
#[test] entity Tb {}
impl Tb { process {
    print!("dir {} {} {}", dir(Some(Dir::Up)), dir(Some(Dir::Down)), dir(None));
    print!("num {} {} {} {} {}", num(Some(7)), num(Some(11)), num(Some(2)), num(Some(50)), num(None));
    print!("pair {}", cmd(Cmd::Pair { .a = Level::High, .b = 7 }));
    print!("pair {}", cmd(Cmd::Pair { .a = Level::Low, .b = 7 }));
    print!("pair {}", cmd(Cmd::Pair { .a = Level::Low, .b = 6 }));
    print!("tup {} {}", cmd(Cmd::Tup((Level::High, 7))), cmd(Cmd::Tup((Level::Low, 7))));
    print!("tup {}", cmd(Cmd::Tup((Level::Low, 6))));
    print!("deep {} {}", cmd(Cmd::Deep((Level::High, (7, 5)))), cmd(Cmd::Deep((Level::High, (6, 5)))));
    print!("or {} {} {} {}", either(Some(7)), either(Some(11)), either(Some(3)), either(None));
    print!("macro {} {}", kind!(some(7)), kind!(some(8)));
} }
"#,
        &[
            "dir 1 2 3",
            "num 1 2 3 50 0",
            "pair 7\npair 70\npair -6",
            "tup 7 71\ntup -6",
            "deep 5 30",
            "or 1 1 3 0",
            "macro 1 8",
        ],
    );
}

#[test]
fn a_constant_stands_at_the_top_and_in_a_tuple() {
    Project::new("top").prints(
        r#"module m;
enum State { Idle, Busy }
const LIMIT: integer = 4;
const START: State = State::Busy;
const HALF: real = 0.5;
const Z: Logic = 'Z';
const WAIT: time = 5ns;
fn top(x: integer) -> integer { return match x { LIMIT => 1, self::LIMIT..9 => 2, _ => 0 }; }
fn state(x: State) -> integer { return match x { START => 1, _ => 0 }; }
fn logic(x: Logic) -> integer { return match x { Z => 1, _ => 0 }; }
fn format(x: Option<real>) -> real {
    let f: std::float::float<16, 10> = std::float::float<16, 10>(1.5);
    return match x { Some(HALF) => real(f), _ => 0.0 };
}
fn delay(x: time) -> integer { return match x { WAIT => 1, _ => 0 }; }
fn pair(x: State, y: integer) -> integer { return match (x, y) { (START, LIMIT) => 1, (_, LIMIT) => 2, _ => 0 }; }
#[test] entity Tb {}
impl Tb { process {
    print!("top {} {} {}", top(4), top(5), top(1));
    print!("state {} {}", state(State::Busy), state(State::Idle));
    print!("logic {} {} {}", logic('Z'), logic('1'), logic('X'));
    print!("format {}", format(Some(0.5)));
    print!("delay {} {}", delay(5ns), delay(6ns));
    print!("pair {} {} {}", pair(State::Busy, 4), pair(State::Idle, 4), pair(State::Busy, 5));
} }
"#,
        &["top 1 2 0", "state 1 0", "logic 1 0 0", "format 1.5", "delay 1 0", "pair 1 2 0"],
    );
}

/// A parameter, a local and a port hide a constant, so the name binds. An
/// implementation's constants and value parameters are constants.
#[test]
fn the_nearest_declaration_decides() {
    Project::new("scope").prints(
        r#"module m;
const TOP: integer = 7;
const LIMIT: unsigned<8> = 9;
fn parameter(o: Option<integer>, TOP: integer) -> integer {
    return match o { Some(TOP) => TOP, None => TOP };
}
fn local(o: Option<integer>) -> integer {
    use inner::LEFT;
    let TOP: integer = 5;
    return match o { Some(LEFT) => 1, Some(TOP) => TOP + 100, None => TOP };
}
struct Win<N: integer> { pub v: [integer; N] }
impl<N: integer> Win<N> {
    const EDGE: integer = 3;
    pub fn at(o: Option<integer>) -> integer {
        return match o { Some(N) => 1, Some(Self::EDGE) => 2, Some(x) => x, None => 0 };
    }
    pub fn edge(o: Option<integer>) -> integer { return match o { Some(EDGE) => 1, _ => 0 }; }
}
enum Req { Idle, One(unsigned<8>) }
entity E { r: Req in, LIMIT: unsigned<8> in, y: unsigned<8> out, z: unsigned<8> out }
impl E {
    const STEP: unsigned<8> = 2;
    process { match r { Req::One(STEP) => { y = 1; } Req::One(LIMIT) => { y = LIMIT; } Req::Idle => { y = 0; } } }
    z = LIMIT;
}
#[test] entity Tb {}
impl Tb {
    let r: Req = Req::Idle;
    let limit: unsigned<8> = 200;
    let y: unsigned<8>;
    let z: unsigned<8>;
    let e: E = { .r = r, .LIMIT = limit, .y = y, .z = z };
    process {
        let w: Win<5>;
        print!("parameter {} {}", parameter(Some(9), 1), parameter(Some(7), 1));
        print!("local {} {}", local(Some(11)), local(Some(7)));
        print!("win {} {} {}", w.at(Some(5)), w.at(Some(3)), w.at(Some(4)));
        print!("edge {} {}", w.edge(Some(3)), w.edge(Some(4)));
        r = Req::One(2); await 1ns; print!("port {} {}", y, z);
        r = Req::One(30); await 1ns; print!("port {} {}", y, z);
    }
}
"#,
        &[
            "parameter 9 7",
            "local 1 107",
            "win 1 2 4",
            "edge 1 0",
            "port 1 200\nport 30 200",
        ],
    );
}

#[test]
fn what_cannot_be_matched_is_an_error() {
    let project = Project::new("refused");
    project.refused(
        "module m;
struct Pt { pub x: integer }
const P: Pt = Pt { .x = 1 };
fn f(o: Option<Pt>) -> integer { return match o { Some(P) => 1, _ => 0 }; }
",
        "a constant pattern needs an ordered value",
    );
    project.refused(
        "module m;
use inner::*;
use other::*;
fn f(o: Option<integer>) -> integer { return match o { Some(LEFT) => 1, Some(x) => x, None => 0 }; }
",
        "`LEFT` is ambiguous",
    );
}

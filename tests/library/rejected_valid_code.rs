//! Valid programs the compiler rejected, and tool output it got wrong, from
//! the retest of the December 16-17 issues: #946, #947, #951, #952, #959,
//! #960, #961, #962, #963, #977, #978 and #979.

#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> (std::path::PathBuf, Compilation) {
    let dir = std::env::temp_dir().join(format!("siox_rejected_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // `//# name.siox` starts another file beside the program's own.
    let mut files = source.split("//# ");
    let app = files.next().unwrap();
    for file in files {
        let (name, text) = file.split_once('\n').unwrap();
        std::fs::write(dir.join(name.trim()), text).unwrap();
    }
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("app.siox"), app),
            Emit::TestExecutable,
        )
        .with_output(dir.join("test.bin")),
    );
    (dir, compilation)
}

/// Whether the tests pass, and what they print.
fn run(name: &str, source: &str) -> (bool, String) {
    let (dir, compilation) = compile(name, source);
    assert!(
        compilation.succeeded(),
        "{name}: {}{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(dir.join("test.bin"))
        .current_dir(&dir)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let text = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    (output.status.success(), text)
}

/// `print!` ends its line; the words are what is compared.
fn prints(name: &str, source: &str, expected: &str) {
    let (ok, text) = run(name, source);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(ok && text.contains(expected), "{name}: {text}");
}

fn rejected(name: &str, source: &str, expected: &[&str]) {
    let (dir, compilation) = compile(name, source);
    let _ = std::fs::remove_dir_all(&dir);
    let text = compilation.render_diagnostics();
    assert!(!compilation.succeeded(), "{name} compiled");
    for part in expected {
        assert!(text.contains(part), "{name}: no {part:?} in {text}");
    }
}

/// `Option<integer>::None`, a generic type's constant and a function with
/// arguments of its own were read as attributes of a value (#946).
#[test]
fn an_applied_type_names_its_variants_constants_and_functions() {
    prints(
        "applied",
        r#"module m;
pub struct Box1<W: integer> { pub v: integer }
impl<W: integer> Box1<W> {
    const DOUBLE: integer = W * 2;
    pub attr w: integer = W;
    pub static fn get() -> integer { return Box1<W>::DOUBLE + Self::DOUBLE - DOUBLE; }
}
pub struct Plain { pub v: integer }
impl Plain {
    const K: integer = 8;
    pub fn sum() -> integer { return Self::K + Plain::K + v; }
}
pub struct Pair<A> { pub a: A }
impl<A> Pair<A> {
    pub static fn second<B>(a: A, b: B) -> B { return b; }
}
#[test] entity Tb {}
impl Tb { process {
    let a: Option<integer> = Option<integer>::None;
    let b: Option<integer> = Option<integer>::Some(4);
    print!("{} {} {}", a.is_none(), b.is_none(), Option<integer>::None.is_none());
    let plain: Plain = Plain { .v = 1 };
    print!("{} {} {}", Box1<16>::get(), Box1<3>::get(), plain.sum());
    print!("{} {:?}", Box1<5>::w, Pair<integer>::second<Bit>(42, '1'));
} }
"#,
        "true false true 32 6 17 5 '1'",
    );
}

/// One type may implement two traits that each have an `Item`, and a local
/// trait for a type of another module (#947).
#[test]
fn associated_types_belong_to_their_trait() {
    prints(
        "two_traits",
        r#"module m;
pub trait Source { type Item; fn read_item() -> Self::Item; }
pub trait Sink { type Item; fn write_item(x: Self::Item) -> integer; }
pub struct Pipe { pub n: integer }
impl Source for Pipe { type Item = integer; fn read_item() -> Self::Item { return n; } }
impl Sink for Pipe { type Item = String; fn write_item(x: Self::Item) -> integer { return x.len(); } }
fn take<S: Source>(s: S) -> S::Item { return s.read_item(); }
#[test] entity Tb {}
impl Tb { process {
    let p: Pipe = Pipe { .n = 4 };
    let t: integer = take(p);
    print!("{} {} {}", p.read_item(), p.write_item("abc"), t);
} }
"#,
        "4 3 4",
    );
    prints(
        "foreign",
        r#"module app;
use mod_a::ForeignBox;
pub struct LocalTag { pub code: integer }
pub trait Tagged { type Item; fn get_tag() -> Self::Item; }
impl Tagged for ForeignBox {
    type Item = LocalTag;
    fn get_tag() -> Self::Item { return LocalTag { .code = id }; }
}
fn tag<S: Tagged>(s: S) -> S::Item { return s.get_tag(); }
#[test] entity Tb {}
impl Tb { process {
    let p: ForeignBox = ForeignBox { .id = 4 };
    let t: LocalTag = tag(p);
    print!("{} {}", p.get_tag().code, t.code);
} }
//# mod_a.siox
module mod_a;
pub struct ForeignBox { pub id: integer }
"#,
        "4 4",
    );
    rejected(
        "ambiguous",
        r#"module m;
pub trait Source { type Item; fn a() -> Self::Item; }
pub trait Sink { type Item; fn b() -> Self::Item; }
pub struct Pipe { pub n: integer }
impl Source for Pipe { type Item = integer; fn a() -> Self::Item { return n; } }
impl Sink for Pipe { type Item = Bool; fn b() -> Self::Item { return true; } }
#[test] entity Tb {}
impl Tb { process { let x: Pipe::Item = 1; print!("{}", x); } }
"#,
        &["error"],
    );
}

/// A re-exported sum type or trait is the one it names, whatever other
/// modules declare (#951).
#[test]
fn a_reexport_reaches_its_declaration() {
    prints(
        "reexport",
        r#"module app;
use m_distract::touch;
use m_again::{Msg, Source};
pub struct MySrc { pub v: integer }
impl Source for MySrc { type Item = integer; fn fetch() -> Self::Item { return v; } }
#[test] entity Tb {}
impl Tb { process {
    let m: Msg = Msg::Ping(42);
    let s: MySrc = MySrc { .v = 7 };
    match m { Msg::Ping(n) => { print!("{} {} {}", touch(), n, s.fetch()); } Msg::Done => {} }
} }
//# m_orig.siox
module m_orig;
pub enum Msg { Ping(integer), Done }
pub trait Source { type Item; fn fetch() -> Self::Item; }
//# m_reexport.siox
module m_reexport;
pub use m_orig::{Msg, Source};
//# m_again.siox
module m_again;
pub use m_reexport::*;
//# m_distract.siox
module m_distract;
pub enum Msg { Other(String) }
pub trait Source { type OtherAssoc; fn other_fn() -> Self::OtherAssoc; }
pub fn touch() -> integer { return 1; }
"#,
        "1 42 7",
    );
}

/// A method parameter's attributes, and an entity named like another
/// module's (#959).
#[test]
fn entity_methods_know_their_parameters_and_their_entity() {
    prints(
        "parameter",
        r#"module m;
entity Acc { out_v: integer out }
impl Acc {
    let last_w: integer = 0;
    out_v = last_w;
    pub fn record(p: [Bit; 4]) -> integer { last_w = p::length; return p::high; }
}
#[test] entity Tb {}
impl Tb {
    let o: integer;
    let a: Acc = { .out_v = o };
    process { let h: integer = a.record("1010"); print!("high {} {}", h, o); }
}
"#,
        "high 3",
    );
    prints(
        "namesake",
        r#"module app;
use m_other_cell::touch_cell;
entity Cell { q: integer out }
impl Cell {
    let cur: integer = 0;
    q = cur;
    pub fn put(v: integer) -> integer { cur = v; return cur + 1; }
}
#[test] entity Tb {}
impl Tb {
    let q: integer;
    let c: Cell = { .q = q };
    process { let r: integer = c.put(5); print!("{} {} {}", r, q, touch_cell()); }
}
//# m_other_cell.siox
module m_other_cell;
pub entity Cell { cur: Bit in }
impl Cell {}
pub fn touch_cell() -> integer { return 1; }
"#,
        "6 5 1",
    );
}

/// `valid` is `self.valid` in a view's impl as in a struct's (#960).
#[test]
fn a_view_method_reads_its_fields_by_name() {
    prints(
        "view",
        r#"module m;
pub struct Stream { pub valid: Bit, pub ready: Bit }
pub view Sink for Stream { valid in, ready out }
impl Stream Sink { pub fn fire() -> Bool { return valid == '1' and ready == '1'; } }
entity E { s: Stream Sink, f: Bool out }
impl E { s.ready = '1'; f = s.fire(); }
#[test] entity Tb {}
impl Tb {
    let w: Stream; let f: Bool;
    let e: E = { .s = w, .f = f };
    process { w.valid = '1'; await 1ns; let on: Bool = f; w.valid = '0'; await 1ns; print!("{} {}", on, f); }
}
"#,
        "true false",
    );
}

/// `total = self::w + 1` beside `w = W` (#961).
#[test]
fn a_type_attribute_reads_another_of_its_application() {
    prints(
        "chained",
        r#"module m;
pub struct Box1<W: integer> { pub v: integer }
impl<W: integer> Box1<W> {
    pub attr w: integer = W;
    pub attr total: integer = self::w + 1;
    pub attr twice: integer = self::total * self::w;
}
#[test] entity Tb {}
impl Tb { process {
    let b: Box1<16> = Box1<16> { .v = 5 };
    print!("{} {} {} {}", Box1<16>::total, b::total, Box1<4>::twice, Box1<3>::total);
} }
"#,
        "17 17 20 4",
    );
}

/// A derived `Ord` over arrays of arrays says so at the derive (#962).
#[test]
fn a_derived_ord_reports_any_array() {
    rejected(
        "ord",
        "module m;\n#[derive(Eq, Ord)]\npub struct Grid { pub m: [[integer; 2]; 2] }\n#[test] entity Tb {}\nimpl Tb { process { } }\n",
        &["error[E-P040]", "cannot derive `Ord` for `Grid`", "[[integer; 2]; 2]"],
    );
}

/// `'a'..'c'` is a pattern as `('a')..'c'` is (#979), and escaped characters
/// print as they are written (#978).
#[test]
fn character_ranges_parse_and_escapes_print_back() {
    let source = r#"module m;
fn kind(c: Char) -> integer {
    match c {
        '\n' | '\'' | '\\' | '\t' => { return 1; }
        '"' => { return 2; }
        _ => { return 0; }
    }
}
#[test] entity Tb {}
impl Tb { process {
    let q: Char = '\'';
    print!("{} {} {} {} {}", kind('\n'), kind(q), kind('\\'), kind('"'), kind('a'));
} }
"#;
    prints("escapes", source, "1 1 1 2 0");
    let printed = |name: &str, source: &str| {
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory(format!("{name}.siox"), source),
                Emit::Source,
            ),
        );
        assert!(
            compilation.succeeded(),
            "{}",
            compilation.render_diagnostics()
        );
        match compilation.artifact {
            Some(siox::compiler::Artifact::Text(text)) => text,
            _ => panic!("no text"),
        }
    };
    let once = printed("once", source);
    assert_eq!(once, printed("twice", &once));
    prints("reprinted", &once, "1 1 1 2 0");
    let range = "module m;\nfn f(l: Logic) -> Bool { match l { '0'..'1' => { return true; } _ => { return false; } } }\n";
    let printed_range = printed("range", range);
    assert!(printed_range.contains("'0'..'1'"), "{printed_range}");
}

/// A field named like a mounted dependency's root shadows its attribute
/// reads, not its functions (#952), and `--out` takes a text artifact (#963).
#[test]
fn the_command_line_mounts_and_writes() {
    let dir = std::env::temp_dir().join(format!("siox_rejected_cli_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("uart_shadow.siox"),
        "module uart;\npub struct BoardCfg { pub uart: integer }\npub const BASE: integer = 100;\npub fn helper() -> integer { return 115200; }\npub fn baud() -> integer { return uart::helper() + uart::BASE; }\npub fn width(uart: unsigned<6>) -> integer { return uart::length; }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("app.siox"),
        "module app;\nuse serial::{baud, width};\n#[test] entity Tb {}\nimpl Tb { process { let u: unsigned<6> = 1; print!(\"{} {}\", baud(), width(u)); } }\n",
    )
    .unwrap();
    let sioxc = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .current_dir(&dir)
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(args)
            .output()
            .unwrap()
    };
    let mount = ["--module", "serial=uart_shadow.siox", "app.siox"];
    let built = sioxc(&[&["--test", "-o", "t"], &mount[..]].concat());
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = std::process::Command::new(dir.join("t")).output().unwrap();
    let text = String::from_utf8_lossy(&ran.stdout).into_owned();
    assert!(text.contains("115300 6"), "{text}");

    let wrote = sioxc(&[
        "--emit",
        "source",
        "--out",
        "printed.siox",
        "uart_shadow.siox",
    ]);
    assert!(wrote.status.success() && wrote.stdout.is_empty());
    let printed = std::fs::read_to_string(dir.join("printed.siox")).unwrap();
    assert!(printed.contains("module uart"), "{printed}");
    let refused = sioxc(&[
        "--emit",
        "source",
        "--out",
        "no/such/dir",
        "uart_shadow.siox",
    ]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("cannot write"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A view alone is no type (#960): the applied type names its struct first.
#[test]
fn a_bare_view_is_not_a_type() {
    let views = "module m;\npub struct Stream { pub valid: Bit, pub ready: Bit }\npub view Sink for Stream { valid in, ready out }\npub struct Bus<T> { pub data: T, pub valid: Bit }\npub view Source<T> for Bus<T> { data out, valid out }\n";
    let test = "#[test] entity Tb {}\nimpl Tb { process { BODY } }\n";
    for (name, rest, expected) in [
        (
            "local",
            test.replace("BODY", "let v: Sink;"),
            "`Stream Sink`",
        ),
        (
            "array",
            test.replace("BODY", "let v: [Sink; 2];"),
            "`Stream Sink`",
        ),
        (
            "port",
            format!(
                "entity E {{ tx: Source<unsigned<8>> }}\nimpl E {{}}\n{}",
                test.replace("BODY", "")
            ),
            "Source`",
        ),
    ] {
        rejected(
            &format!("bare_view_{name}"),
            &format!("{views}{rest}"),
            &["is a view, not a type of its own", expected],
        );
    }
    prints(
        "applied_view",
        &format!(
            "{views}{}",
            test.replace(
                "BODY",
                "let s: Stream Sink; s.valid = '1'; print!(\"{:?}\", s.valid);"
            )
        ),
        "'1'",
    );
}

/// An arm of a `match` used as a value yields one expression; a longer one
/// was skipped by the checker and printed as `{ .. }` (#977).
#[test]
fn a_match_value_arm_is_one_expression() {
    let source = |arm: &str| {
        format!(
            "module m;\nfn f(x: integer) -> integer {{\n    let r: integer = match x {{ 1 => {arm}, _ => 0 }};\n    return r;\n}}\n#[test] entity Tb {{}}\nimpl Tb {{ process {{ print!(\"{{}} {{}}\", f(1), f(2)); }} }}\n"
        )
    };
    let block = source("{ let tmp: integer = 40; return tmp + 2; }");
    rejected(
        "block_arm",
        &block,
        &[
            "an arm of a `match` used as a value is one expression",
            "`match` statement",
        ],
    );
    prints("value_arm", &source("40 + 2"), "42 0");
    prints("return_arm", &source("{ return 42; }"), "42 0");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory("printed.siox", block), Emit::Source),
    );
    let Some(siox::compiler::Artifact::Text(text)) = compilation.artifact else {
        panic!("no text");
    };
    assert!(
        text.contains("{ let tmp: integer = 40; return tmp + 2; }"),
        "{text}"
    );
}

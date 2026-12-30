//! Regression tests for the seventh bug-board batch: same-named items in two
//! modules, which the syntax passes keyed by bare name (#912, #913, #915,
//! #916), and `?` in a macro (#913).

use siox::compiler::{CompileRequest, Compiler, Emit, ModuleSource, SourceInput};
use std::process::Command;

fn compile(
    name: &str,
    source: &str,
    modules: &[(&str, &str)],
) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_issues_board7_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let modules = modules
        .iter()
        .map(|(module, text)| {
            ModuleSource::new(
                *module,
                SourceInput::memory(dir.join(format!("{name}_{module}.siox")), text.to_string()),
            )
        })
        .collect::<Vec<_>>();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_module_sources(modules)
        .with_output(&binary),
    );
    (
        compilation.succeeded(),
        compilation.render_diagnostics(),
        binary,
    )
}

/// Build `source` with `modules` as a test executable and run it: its
/// stdout and stderr.
fn run(name: &str, source: &str, modules: &[(&str, &str)]) -> String {
    let (ok, diagnostics, binary) = compile(name, source, modules);
    assert!(ok, "{diagnostics}");
    let output = Command::new(&binary).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// A module's own `type Out` is the one its `?` function returns, not
/// another module's (#913).
#[test]
fn issue_913_own_alias_wins() {
    let out = run(
        "alias",
        r#"module app;
use m_alias::unused;
type Out = Option<integer>;
fn compute(x: Option<integer>) -> Out { let v: integer = x?; return Some(v + 1); }
#[test]
entity Tb {}
impl Tb {
    process { print!("got={}\n", compute(Some(41)).unwrap()); }
}
"#,
        &[(
            "m_alias",
            "module m_alias; pub type Out = integer; pub fn unused() -> integer { return 0; }",
        )],
    );
    assert!(out.contains("got=42"), "{out}");
}

/// `$x?` expanded on two types reads each expansion's own value (#913).
#[test]
fn issue_913_question_mark_in_a_macro() {
    let out = run(
        "try_macro",
        r#"module try_macro;
macro unwrap_or_ret($x: expr) { $x? }
fn both(a: Option<integer>, b: Option<String>) -> Option<integer> {
    let x: integer = unwrap_or_ret!(a);
    let s: String = unwrap_or_ret!(b);
    return Some(x + s.len());
}
#[test]
entity Tb {}
impl Tb {
    process { print!("got={}\n", both(Some(10), Some("abc")).unwrap()); }
}
"#,
        &[],
    );
    assert!(out.contains("got=13"), "{out}");
}

/// Another module's payload enum of the same name neither replaces a
/// module's plain enum nor its own payload enum (#912).
#[test]
fn issue_912_same_named_enums_in_two_modules() {
    let out = run(
        "enums",
        r#"module app;
use m1::ping;
enum State { Off, On }
enum Msg { Start(Bool), Stop }
fn code(s: State) -> integer { return match s { State::Off => 0, State::On => 1 }; }
fn start(m: Msg) -> integer {
    match m {
        Msg::Start(b) => { return if b { 7 } else { 6 }; }
        Msg::Stop => { return 5; }
    }
}
#[test]
entity Tb {}
impl Tb {
    process { print!("got={} {} {}\n", code(State::On), start(Msg::Start(true)), ping()); }
}
"#,
        &[(
            "m1",
            "module m1;
pub enum State { Idle, Busy(integer) }
pub enum Msg { Ping(integer) }
pub fn ping() -> integer {
    let m: Msg = Msg::Ping(3);
    match m { Msg::Ping(n) => { return n; } }
    return 0;
}",
        )],
    );
    assert!(out.contains("got=1 7 3"), "{out}");
}

/// A struct named as another module's entity keeps its methods (#916).
#[test]
fn issue_916_struct_named_as_a_foreign_entity() {
    let out = run(
        "entity_name",
        r#"module app;
use m_ent::has_ent;
pub struct Counter { pub val: integer }
impl Counter { pub fn next_val() -> integer { return self.val + 1; } }
#[test]
entity Tb {}
impl Tb {
    process {
        let c: Counter = Counter { .val = 4 };
        print!("got={} {}\n", c.next_val(), has_ent());
    }
}
"#,
        &[("m_ent", "module m_ent; pub entity Counter { clk: Bit in } impl Counter {} pub fn has_ent() -> integer { return 1; }")],
    );
    assert!(out.contains("got=5 1"), "{out}");
}

/// A defaulted field inside a generic struct, and inside a struct named as
/// another module's, takes its default (#916).
#[test]
fn issue_916_struct_defaults_generic_and_per_module() {
    let out = run(
        "defaults",
        r#"module app;
use m_other::unused;
pub struct Magic { pub x: integer }
impl Default for Magic { static fn default() -> Magic { return Magic { .x = 99 }; } }
pub struct GenOuter<T> { pub m: Magic, pub v: T }
pub struct Outer { pub right: Magic }
#[test]
entity Tb {}
impl Tb {
    process {
        let b: GenOuter<integer>;
        let o: Outer;
        print!("got={} {}\n", b.m.x, o.right.x);
    }
}
"#,
        &[("m_other", "module m_other; pub struct Outer { pub wrong: integer } pub fn unused() -> integer { return 0; }")],
    );
    assert!(out.contains("got=99 99"), "{out}");
}

/// An impl of an imported trait checks that trait's associated types, not
/// those of another module's trait of the same name; `const` and duplicate
/// `type` items (#915).
#[test]
fn issue_915_associated_types() {
    let out = run(
        "assoc",
        r#"module app;
use m_tr1::ping1;
use m_tr2::Codec;
pub struct Plain { pub x: integer }
impl Codec for Plain { fn tag() -> integer { return self.x; } }
trait Source { type Item; fn zero() -> Self::Item; }
pub struct Src { pub v: integer }
impl Source for Src {
    type Item = integer;
    const Z: Self::Item = 3;
    fn zero() -> integer { return Z; }
}
#[test]
entity Tb {}
impl Tb {
    process {
        let p: Plain = Plain { .x = 8 };
        let s: Src = Src { .v = 0 };
        print!("got={} {} {}\n", p.tag(), s.zero(), ping1());
    }
}
"#,
        &[
            ("m_tr1", "module m_tr1; pub trait Codec { type Input; fn accept(x: Self::Input) -> integer; } pub fn ping1() -> integer { return 1; }"),
            ("m_tr2", "module m_tr2; pub trait Codec { fn tag() -> integer; }"),
        ],
    );
    assert!(out.contains("got=8 3 1"), "{out}");

    let bad = |name: &str, item: &str| {
        let source = format!(
            "module app;\ntrait Source {{ type Item; }}\npub struct Src {{ pub v: integer }}\n\
             impl Source for Src {{\n    type Item = Bit;\n    {item}\n}}\n"
        );
        let (ok, diagnostics, _) = compile(name, &source, &[]);
        assert!(!ok, "{name}");
        diagnostics
    };
    let twice = bad("assoc_twice", "type Item = integer;");
    assert!(twice.contains("named twice"), "{twice}");
    let attribute = bad("assoc_attr", "#[completely_nonexistent] type Item = Bit;");
    assert!(attribute.contains("only allowed on `let`"), "{attribute}");
}

/// A tuple payload destructured in a variant pattern (#912).
#[test]
fn issue_912_tuple_in_a_variant_pattern() {
    let out = run(
        "opt_tup",
        r#"module opt_tup;
fn sum_pair(o: Option<(integer, integer)>) -> integer {
    match o {
        Some((a, b)) => { return a + b; }
        None => { return -1; }
    }
}
fn nested(o: Option<(integer, (integer, integer))>) -> integer {
    match o {
        Some((a, (_, c))) => { return a * c; }
        None => { return 0; }
    }
}
#[test]
entity Tb {}
impl Tb {
    process {
        print!("got={} {} {}\n", sum_pair(Some((3, 4))), sum_pair(None), nested(Some((5, (6, 7)))));
    }
}
"#,
        &[],
    );
    assert!(out.contains("got=7 -1 35"), "{out}");
}

/// A concrete type's associated type, `IntSrc::Item`, in signatures, fields
/// and locals, and through an import (#901, part).
#[test]
fn issue_901_concrete_associated_type_projection() {
    let out = run(
        "projection",
        r#"module a901;
trait Source {
    type Item;
    fn read_one() -> Self::Item;
}
struct IntSrc { pub v: integer }
impl Source for IntSrc {
    type Item = integer;
    fn read_one() -> integer { return self.v; }
}
struct Holder { pub item: IntSrc::Item }
fn twice(x: IntSrc::Item) -> IntSrc::Item { return x * 2; }
#[test]
entity Tb {}
impl Tb {
    process {
        let s: IntSrc = IntSrc { .v = 88 };
        let x: IntSrc::Item = s.read_one();
        let h: Holder = Holder { .item = twice(x) };
        print!("got={} {}\n", x, h.item);
    }
}
"#,
        &[],
    );
    assert!(out.contains("got=88 176"), "{out}");

    let out = run(
        "projection_import",
        r#"module app;
use m_src::IntSrc;
#[test]
entity Tb {}
impl Tb {
    process {
        let s: IntSrc = IntSrc { .v = 5 };
        let x: IntSrc::Item = s.read_one();
        print!("got={}\n", x);
    }
}
"#,
        &[(
            "m_src",
            "module m_src;
pub trait Source { type Item; fn read_one() -> Self::Item; }
pub struct IntSrc { pub v: integer }
impl Source for IntSrc { type Item = integer; fn read_one() -> integer { return self.v; } }",
        )],
    );
    assert!(out.contains("got=5"), "{out}");
}

/// A member's attribute, `sig::event` or `arr::length`, inside a scoped
/// block and a labelled generate (#914).
#[test]
fn issue_914_member_attributes_in_blocks_and_generates() {
    let out = run(
        "block_attrs",
        r#"module b914;
entity Blk {
    clk: Bit in,
    cnt: integer out,
}
impl Blk {
    blk: {
        let arr: [Bit; 4] = "1010";
        let sig: Bit;
        sig = clk;
        process {
            if sig::event and sig == '1' { cnt = arr::length; }
        }
    }
}
entity Gen {
    clk: Bit in,
    seen: [integer; 2] out,
}
impl Gen {
    stages: for k in 0..1 {
        let sig: Bit;
        let arr: [Bit; 3];
        sig = clk;
        process {
            if sig::event and sig == '1' { seen[k] = arr::length; }
        }
    }
}
#[test]
entity Tb {}
impl Tb {
    let clk: Bit = '0';
    let cnt: integer;
    let seen: [integer; 2];
    let b: Blk = Blk { .clk = clk, .cnt = cnt };
    let g: Gen = Gen { .clk = clk, .seen = seen };
    process {
        await 1ns;
        clk = '1';
        await 1ns;
        print!("got={} {} {}\n", cnt, seen[0], seen[1]);
    }
}
"#,
        &[],
    );
    assert!(out.contains("got=4 3 3"), "{out}");
}

/// What C writes through an aggregate pointer reaches a runtime-indexed
/// element, `arr[i]`, and only that element (#918).
#[test]
fn issue_918_c_writes_reach_a_runtime_indexed_element() {
    let out = run(
        "ffi_writeback",
        r#"module f918;
use std::ffi::{c_int, c_long};
pub struct Timespec { pub tv_sec: c_long, pub tv_nsec: c_long }
pub struct Holder { pub ts: Timespec }
extern "C" {
    fn clock_gettime(clk_id: c_int, tp: Timespec) -> c_int;
}
#[test]
entity Tb {}
impl Tb {
    process {
        let h: Holder = Holder { .ts = Timespec { .tv_sec = -1, .tv_nsec = -1 } };
        let rc1: c_int = clock_gettime(0, h.ts);
        let arr: [Timespec; 3];
        let i: integer = 2;
        arr[0].tv_sec = -1;
        arr[2].tv_sec = -1;
        let rc2: c_int = clock_gettime(0, arr[i]);
        print!("field={} dyn={} untouched={}\n", h.ts.tv_sec > 1000000, arr[2].tv_sec > 1000000, arr[0].tv_sec == -1);
    }
}
"#,
        &[],
    );
    assert!(out.contains("field=true dyn=true untouched=true"), "{out}");
}

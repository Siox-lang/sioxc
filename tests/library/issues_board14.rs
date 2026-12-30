//! Regression tests for the fourteenth bug-board batch.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Build `source` as a test executable and run it: its stdout and stderr.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_issues_board14_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = Command::new(&binary).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// Compile `source` expecting it to fail: the rendered diagnostics.
fn errors(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_issues_board14_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(dir.join(name)),
    );
    assert!(!compilation.succeeded(), "{name} compiled");
    compilation.render_diagnostics()
}

/// A call compared as a tuple runs once, not once per position: `rand()`
/// inside it would otherwise draw twice (#917). In hardware, where a call
/// has no effect, the comparison is unchanged.
#[test]
fn issue_917_tuple_comparison_calls_once() {
    let out = run(
        "tuple_eq_once",
        r#"module e917;
extern "C" {
    fn srand(seed: integer);
    fn rand() -> integer;
}
fn draw_pair() -> (integer, integer) {
    let v: integer = rand();
    return (v, v);
}
fn id(x: integer) -> integer { return x; }
fn pair(a: integer) -> (integer, integer) { return (a, a + 1); }
entity Hw {
    a: integer in,
    y: Bool out,
    z: Bool out,
}
impl Hw {
    y = pair(a) == (a, a + 1);
    z = pair(a) != (a, a);
}
#[test]
entity Tb {}
impl Tb {
    let a: integer = 4;
    let y: Bool;
    let z: Bool;
    let h: Hw = Hw { .a = a, .y = y, .z = z };
    process {
        srand(12345);
        let first: integer = rand();
        srand(12345);
        let same: Bool = draw_pair() == (first, first);
        srand(12345);
        let differ: Bool = (first, first) != draw_pair();
        srand(12345);
        let around: Bool = draw_pair() == (id(first), first);
        await 1ns;
        print!("same={} differ={} around={} hw={} {}\n", same, differ, around, y, z);
    }
}
"#,
    );
    assert!(
        out.contains("same=true differ=false around=true hw=true true"),
        "{out}"
    );
}

/// Several such comparisons joined with `and`: the compiler crashed on two,
/// and took memory without end on three.
#[test]
fn joined_tuple_comparisons_each_call_once() {
    let out = run(
        "tuple_eq_joined",
        r#"module joined;
extern "C" {
    fn srand(seed: integer);
    fn rand() -> integer;
}
fn draw_pair() -> (integer, integer) {
    let v: integer = rand();
    return (v, v);
}
#[test]
entity Tb {}
impl Tb {
    process {
        srand(12345);
        let a: integer = rand();
        let b: integer = rand();
        let c: integer = rand();
        srand(12345);
        assert!(draw_pair() == (a, a) and draw_pair() == (b, b) and draw_pair() == (c, c));
        srand(12345);
        let two: Bool = draw_pair() == (a, a) and draw_pair() == (b, b);
        print!("two={} next={}", two, rand() == c);
    }
}
"#,
    );
    assert!(out.contains("two=true next=true"), "{out}");
}

/// A testbench's own signal passed to C by pointer receives what C writes,
/// as a process local does; hardware cannot pass an aggregate to C (#918).
#[test]
fn issue_918_c_writes_reach_a_testbench_signal() {
    let out = run(
        "ffi_signal",
        r#"module g918;
use std::ffi::{c_int, c_long};
pub struct Timespec { pub tv_sec: c_long, pub tv_nsec: c_long }
extern "C" {
    fn clock_gettime(clk_id: c_int, tp: Timespec) -> c_int;
}
#[test]
entity Tb {}
impl Tb {
    let ts: Timespec = Timespec { .tv_sec = -1, .tv_nsec = -1 };
    process {
        let rc: c_int = clock_gettime(0, ts);
        await 1ns;
        print!("tb={}\n", ts.tv_sec > 1000000);
    }
}
"#,
    );
    assert!(out.contains("tb=true"), "{out}");
}

/// `S::Item` in a generic function is the associated type of whatever `S`
/// is bound to, in the signature and in the body (#901).
#[test]
fn issue_901_generic_parameter_projection() {
    let out = run(
        "generic_projection",
        r#"module g901;
trait Source {
    type Item;
    fn read_one() -> Self::Item;
}
struct IntSrc { pub v: integer }
impl Source for IntSrc {
    type Item = integer;
    fn read_one() -> integer { return self.v; }
}
struct BitSrc { pub b: Bit }
impl Source for BitSrc {
    type Item = Bit;
    fn read_one() -> Bit { return self.b; }
}
fn pull<S: Source>(s: S) -> S::Item {
    return s.read_one();
}
fn pull_twice<S: Source>(s: S) -> S::Item {
    let x: S::Item = s.read_one();
    return x;
}
#[test]
entity Tb {}
impl Tb {
    process {
        let s: IntSrc = IntSrc { .v = 88 };
        let x: IntSrc::Item = pull(s);
        let b: BitSrc = BitSrc { .b = '1' };
        let y: Bit = pull_twice(b);
        print!("got={} {}\n", x, y);
    }
}
"#,
    );
    assert!(out.contains("got=88 '1'"), "{out}");
}

/// A projection the bound's trait does not declare is an error (#901).
#[test]
fn issue_901_undeclared_projection_is_an_error() {
    let out = errors(
        "generic_projection_bad",
        r#"module g901;
trait Source {
    type Item;
    fn read_one() -> Self::Item;
}
struct IntSrc { pub v: integer }
impl Source for IntSrc {
    type Item = integer;
    fn read_one() -> integer { return self.v; }
}
struct BitSrc { pub b: Bit }
impl Source for BitSrc {
    type Item = Bit;
    fn read_one() -> Bit { return self.b; }
}
fn pull<S: Source>(s: S) -> S::Nope {
    return s.read_one();
}
fn pull_twice<S: Source>(s: S) -> S::Item {
    let x: S::Item = s.read_one();
    return x;
}
#[test]
entity Tb {}
impl Tb {
    process {
        let s: IntSrc = IntSrc { .v = 88 };
        let x: IntSrc::Item = pull(s);
        let b: BitSrc = BitSrc { .b = '1' };
        let y: Bit = pull_twice(b);
        print!("got={} {}\n", x, y);
    }
}
"#,
    );
    assert!(
        out.contains("`Source` has no associated type `Nope`"),
        "{out}"
    );
}

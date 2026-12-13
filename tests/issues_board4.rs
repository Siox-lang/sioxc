//! Regression tests for #887, #889, #894, #899, #900, #914, #918, #919, #920 and `Vec::default()`.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Build `source` as a test executable and run it: its stdout and stderr.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_issues_board4_{}", std::process::id()));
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

/// Compile `source` as a test executable: whether it built, and its
/// rendered diagnostics.
fn diagnose(name: &str, source: &str) -> (bool, String) {
    let dir = std::env::temp_dir().join(format!("siox_issues_board4_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(dir.join(name)),
    );
    (compilation.succeeded(), compilation.render_diagnostics())
}

/// A reassigned local of a type parameter bound to a float format keeps the
/// format's range (`8..-23`), through a generic function and through a
/// generic struct's methods such as `Vector::dot` (#887).
#[test]
fn issue_887_generic_float_locals_keep_their_format() {
    let out = run(
        "generic_float",
        r#"module generic_float;
use std::linalg::{Vector, Matrix};
use std::float::float;
fn twice<T>(a: T) -> T { let acc: T = a; acc = acc + a; return acc; }
#[test]
entity Tb {}
impl Tb {
    process {
        let f1: float<32, 23> = float<32, 23>(1.5);
        let f2: float<32, 23> = float<32, 23>(2.0);
        let f3: float<32, 23> = float<32, 23>(3.0);
        let fa: Vector<float<32, 23>, 2> = [f1, f2];
        let fb: Vector<float<32, 23>, 2> = [f2, f3];
        let m: Matrix<float<32, 23>, 2, 2> = [[f1, f2], [f2, f1]];
        let p: Matrix<float<32, 23>, 2, 2> = m * m;
        print!("<{} {} {} {}>\n", real(twice(f1)), real(fa.dot(fb)), real(p[0][0]), real(p[0][1]));
    }
}
"#,
    );
    assert!(out.contains("<3 9 6.25 6>"), "{out}");
}

/// What C writes through an aggregate argument reaches a field or a fixed
/// element passed, not only a whole local (#918).
#[test]
fn issue_918_c_writes_reach_a_field_or_element() {
    let out = run(
        "ffi_writeback",
        r#"module ffi_writeback;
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
        let unset: Timespec = Timespec { .tv_sec = -1, .tv_nsec = -1 };
        let arr: [Timespec; 2] = [unset, unset];
        let rc2: c_int = clock_gettime(0, arr[1]);
        print!("<{} {} {}>\n", h.ts.tv_sec > 1000000, arr[1].tv_sec > 1000000, arr[0].tv_sec);
    }
}
"#,
    );
    assert!(out.contains("<true true -1>"), "{out}");
}

/// A struct element of a collection that wraps another (`LinkedList` over
/// `VecDeque` over `Vec`) keeps its fields past the first 64 bits, and a
/// generic function's `Option<T>` result unwraps (#889).
#[test]
fn issue_889_nested_collections_keep_struct_elements() {
    let out = run(
        "nested_collections",
        r#"module nested_collections;
use std::collections::{LinkedList, VecDeque};
struct Item { pub a: integer, pub b: integer }
fn front<T>(d: VecDeque<T>) -> Option<T> { return d.pop_front(); }
#[test]
entity Tb {}
impl Tb {
    process {
        let ll: LinkedList<Item> = LinkedList::default();
        ll.push_back(Item { .a = 3, .b = 30 });
        ll.push_back(Item { .a = 4, .b = 40 });
        let x: Item = ll.pop_back().unwrap();
        let y: Item = ll.pop_front().unwrap();
        let d: VecDeque<Item> = VecDeque::default();
        d.push_back(Item { .a = 2, .b = 20 });
        let z: Item = front(d).unwrap();
        print!("<{} {} {} {} {} {}>\n", x.a, x.b, y.a, y.b, z.a, z.b);
    }
}
"#,
    );
    assert!(out.contains("<4 40 3 30 2 20>"), "{out}");
}

/// `Vec::default()`, which W-P020 suggests for `Vec::new()`, is the empty
/// vector: it was rejected as "cannot initialize Vec with Vec".
#[test]
fn vec_default_is_the_empty_vector() {
    let out = run(
        "vec_default",
        r#"module vec_default;
struct Item { pub a: integer, pub b: integer }
#[test]
entity Tb {}
impl Tb {
    process {
        let v: Vec<integer> = Vec::default();
        let w: Vec<Item> = Vec::default();
        v.push(4);
        w.push(Item { .a = 1, .b = 2 });
        print!("<{} {} {}>\n", v.len(), w.len(), w[0].b);
    }
}
"#,
    );
    assert!(out.contains("<1 1 2>"), "{out}");
}

/// `float<128, 112>` predicates and conversions read the whole word, not
/// its low 64 bits; `-0.0` keeps its sign; `i64::MIN` converts exactly; and
/// a scalar early return (`1.0 / 0.0`) stays infinite (#920).
#[test]
fn issue_920_wide_floats_signed_zero_and_i64_min() {
    let out = run(
        "wide_float",
        r#"module wide_float;
use std::float::float;
use std::fixed::sfixed;
#[test]
entity Tb {}
impl Tb {
    process {
        let one: float<128, 112> = float<128, 112>(1.0);
        let zero: float<128, 112> = float<128, 112>(0.0);
        let inf: float<128, 112> = one / zero;
        let nan: float<128, 112> = zero / zero;
        print!("<{} {} {} {} {} {}>\n", one.is_zero(), zero.is_zero(), inf.is_infinite(), one.is_infinite(), nan.is_nan(), one.is_nan());
        let narrow: float<32, 23> = float<32, 23>(float<128, 112>(3.5));
        let wide: float<128, 112> = float<128, 112>(float<32, 23>(3.5));
        let fx: sfixed<16, 4> = sfixed<16, 4>(float<128, 112>(0.0 - 3.5));
        print!("<{} {} {}>\n", real(narrow), real(wide), real(fx));
        let nz: float<64, 52> = float<64, 52>(-1.0 * 0.0);
        let nzw: float<128, 112> = float<128, 112>(-1.0 * 0.0);
        let pz: float<64, 52> = float<64, 52>(0.0);
        print!("<{} {} {}>\n", real(float<64, 52>(1.0) / nz), real(one / nzw), real(float<64, 52>(1.0) / pz));
        let min_i64: integer = 0 - 9223372036854775807 - 1;
        print!("<{}>\n", real(float<64, 52>(min_i64)));
    }
}
"#,
    );
    assert!(out.contains("<false true true false true false>"), "{out}");
    assert!(out.contains("<3.5 3.5 -3.5>"), "{out}");
    assert!(out.contains("<-inf -inf inf>"), "{out}");
    assert!(out.contains("<-9223372036854776000>"), "{out}");
}

/// A call to a function returning `[integer; 3..5]` is labelled `3..5`: in
/// the checker's bound check and in its attributes and indexing (#894).
#[test]
fn issue_894_a_returned_array_keeps_its_declared_range() {
    let out = run(
        "returned_range",
        r#"module returned_range;
fn get_arr() -> [integer; 3..5] {
    return [10, 20, 30];
}
fn down() -> [integer; 5..3] {
    return [10, 20, 30];
}
#[test]
entity Tb {}
impl Tb {
    process {
        let i: integer = 4;
        print!("<{} {} {} {} {} {}>\n", get_arr()::left, get_arr()::right, get_arr()[3], get_arr()[5], get_arr()[i], down()::left);
    }
}
"#,
    );
    assert!(out.contains("<3 5 10 30 20 5>"), "{out}");
}

/// A `Packet<Bit, 8>` wired to a `Packet<Bit, 16>` port is a mismatch: a
/// type argument beside the value one hid it (#919).
#[test]
fn issue_919_mixed_generic_ports_are_width_checked() {
    let source = |inner: u32| {
        format!(
            r#"module mixed_ports;
pub struct Packet<T, W: integer> {{
    pub tag: T,
    pub data: [Bit; W],
}}
entity Sink<W: integer> {{
    pkt: Packet<Bit, W> in,
    y: Bit out,
}}
impl<W: integer> Sink<W> {{
    y = pkt.data[W - 1];
}}
entity Mid<W1: integer, W2: integer> {{
    y: Bit out,
}}
impl<W1: integer, W2: integer> Mid<W1, W2> {{
    let p: Packet<Bit, W1>;
    p.tag = '1';
    let s: Sink<W2> = Sink<W2> {{ .pkt = p, .y = y }};
}}
#[test]
entity Tb {{}}
impl Tb {{
    let y: Bit;
    let m: Mid<8, {inner}> = Mid<8, {inner}> {{ .y = y }};
}}
"#
        )
    };
    let compile = |text: String| {
        let dir = std::env::temp_dir().join(format!("siox_issues_board4_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory(dir.join("mixed_ports.siox"), text),
                Emit::TestExecutable,
            )
            .with_output(dir.join("mixed_ports")),
        )
    };
    let wrong = compile(source(16));
    let rendered = wrong.render_diagnostics();
    assert!(!wrong.succeeded(), "{rendered}");
    assert!(
        rendered.contains("the port is `Packet<Bit, 16>` but `p` is `Packet<Bit, 8>`"),
        "{rendered}"
    );
    let right = compile(source(8));
    assert!(right.succeeded(), "{}", right.render_diagnostics());
}

/// A labelled block's member may not shadow a port of its entity: it did
/// so in silence (#914).
#[test]
fn issue_914_a_block_member_does_not_shadow_a_port() {
    let (built, rendered) = diagnose(
        "block_shadow",
        r#"module block_shadow;
entity Worker { clk: Bit in, y: Bit out }
impl Worker {
    blk: {
        let clk: Bit = '1';
        y = clk;
    }
}
"#,
    );
    assert!(!built, "{rendered}");
    assert!(
        rendered.contains("`clk` is already visible from an enclosing scope"),
        "{rendered}"
    );
}

/// An `if` or `match` initializing a `String` or `Vec` takes arms of any
/// length: each is checked against the declared type, not the others, and
/// each becomes a runtime value (#900).
#[test]
fn issue_900_growable_arms_of_different_lengths() {
    let out = run(
        "growable_arms",
        r#"module growable_arms;
#[test]
entity Tb {}
impl Tb {
    process {
        let k: integer = 2;
        let a: String = if k == 1 { "one" } else { "twenty-two" };
        let b: String = match k { 1 => "one", 2 => "twenty-two", _ => "" };
        let c: Vec<integer> = match k { 1 => vec![1], _ => vec![10, 20, 30] };
        let d: Vec<integer> = if k == 1 { vec![1] } else { vec![10, 20, 30] };
        print!("<{} {} {} {}>\n", a, b, c.len(), d.len());
    }
}
"#,
    );
    assert!(out.contains("<twenty-two twenty-two 3 3>"), "{out}");
}

/// A derived `Eq`/`Ord` generic struct takes a `String` argument, whose
/// equality is built in, and linear algebra values compare (#899).
#[test]
fn issue_899_string_arguments_and_linalg_equality() {
    let out = run(
        "equality_gaps",
        r#"module equality_gaps;
use std::linalg::{Vector, Matrix};
#[derive(Eq, Ord)]
struct BoxPair<A, B> {
    pub a: A,
    pub b: B,
}
#[test]
entity Tb {}
impl Tb {
    process {
        let s1: BoxPair<String, integer> = BoxPair { .a = "hi", .b = 1 };
        let s2: BoxPair<String, integer> = BoxPair { .a = "hi", .b = 1 };
        let s3: BoxPair<String, integer> = BoxPair { .a = "ho", .b = 1 };
        let v1: Vector<integer, 3> = [1, 2, 3];
        let v2: Vector<integer, 3> = [1, 2, 4];
        let m1: Matrix<integer, 2, 2> = [[1, 2], [3, 4]];
        let m2: Matrix<integer, 2, 2> = [[1, 2], [3, 5]];
        print!("<{} {} {} {} {} {}>\n", s1 == s2, s1 == s3, s1 < s3, v1 == v1, v1 != v2, m1 == m2);
    }
}
"#,
    );
    assert!(out.contains("<true false true true true false>"), "{out}");
}

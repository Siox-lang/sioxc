//! Payload enums (sum types, payload-enums proposal): variants carry data,
//! `match` binds it, and core has `Option<T>` and `Result<T, E>` with bare
//! `Some`/`None`/`Ok`/`Err`. `syntax::sum` lowers each to a tag enum and a
//! struct before resolution, so testbenches and hardware run them as
//! structs.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str, emit: Emit) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_payload_enums_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            emit,
        )
        .with_output(&binary),
    );
    (
        compilation.succeeded(),
        compilation.render_diagnostics(),
        binary,
    )
}

fn run(name: &str, source: &str) -> String {
    let (ok, diagnostics, binary) = build(name, source, Emit::TestExecutable);
    assert!(ok, "{diagnostics}");
    let output = Command::new(&binary).output().unwrap();
    // Each `print!` reaches the report as its own line.
    String::from_utf8_lossy(&output.stdout).replace('\n', "")
}

#[test]
fn variants_carry_data_and_match_binds_it() {
    let out = run(
        "variants",
        r#"module m;
use std::bits::unsigned;
pub enum Maybe<T> { Nothing, Just(T) }
enum Command {
    Idle,
    Write { addr: unsigned<16>, data: unsigned<32> },
    Read(unsigned<16>),
}
fn half(n: integer) -> Maybe<integer> {
    if n % 2 == 0 { return Maybe::Just(n / 2); }
    return Maybe::Nothing;
}
#[test] entity Tb {}
impl Tb { process {
    print!("<");
    for cmd in [Command::Write { .addr = 16, .data = 255 }, Command::Read(7), Command::Idle] {
        match cmd {
            Command::Idle => print!("idle "),
            Command::Write { addr, data } => print!("w{}:{} ", addr, data),
            Command::Read(addr) => print!("r{} ", addr),
        }
    }
    match half(10) {
        Maybe::Just(x) => print!("half{} ", x),
        Maybe::Nothing => print!("odd "),
    }
    match half(7) {
        Maybe::Just(x) => print!("half{} ", x),
        Maybe::Nothing => print!("odd "),
    }
    let m: Maybe<integer> = Maybe::Just(3);
    let v: integer = match m {
        Maybe::Just(x) => x + 1,
        Maybe::Nothing => 0,
    };
    let c: Command = Command::Write { .addr = 1, .data = 2 };
    match c {
        Command::Write { addr, .. } => print!("a{} ", addr),
        _ => print!("other "),
    }
    print!("v{}>", v);
} }
"#,
    );
    assert!(out.contains("<w16:255 r7 idle half5 odd a1 v4>"), "{out}");
}

#[test]
fn option_and_result_are_in_core() {
    let out = run(
        "core",
        r#"module m;
fn find(xs: [integer; 4], wanted: integer) -> Option<integer> {
    for k in 0..3 {
        if xs[k] == wanted { return Some(k); }
    }
    return None;
}
fn digit(c: Char) -> Result<integer, [Char; 5]> {
    if c >= '0' and c <= '9' { return Ok(std::text::unicode(c) - 48); }
    return Err("digit");
}
#[test] entity Tb {}
impl Tb { process {
    let xs: [integer; 4] = [5, 7, 9, 11];
    print!("<");
    match find(xs, 9) {
        Some(at) => print!("at{} ", at),
        None => print!("missing "),
    }
    let miss: Option<integer> = find(xs, 4);
    print!("{} {} {} ", miss.is_none(), miss.unwrap_or(-1), find(xs, 11).unwrap());
    let d: Result<integer, [Char; 5]> = digit('7');
    let e: Result<integer, [Char; 5]> = digit('x');
    print!("{} {} {} {} ", d.is_ok(), d.unwrap(), e.is_err(), e.unwrap_or(0));
    match e {
        Ok(v) => print!("ok{}", v),
        Err(why) => print!("err:{}", why),
    }
    print!(">");
} }
"#,
    );
    assert!(
        out.contains("<at2 true -1 3 true 7 true 0 err:digit>"),
        "{out}"
    );
}

#[test]
fn a_sum_type_is_hardware_state() {
    let out = run(
        "hardware",
        r#"module m;
use std::bits::unsigned;
pub enum Op { Nop, Add(unsigned<8>), Set { value: unsigned<8> } }
pub entity Acc { clk: Bit in, op: Op in, total: unsigned<8> out, }
impl Acc {
    let sum: unsigned<8> = 0;
    process {
        if clk.rising() {
            match op {
                Op::Nop => {}
                Op::Add(n) => { sum = sum + n; }
                Op::Set { value } => { sum = value; }
            }
        }
    }
    total = sum;
}
#[test] entity Tb {}
impl Tb {
    let clk: Bit = '0';
    let op: Op = Op::Nop;
    let total: unsigned<8>;
    let dut: Acc = Acc { .clk = clk, .op = op, .total = total };
    process {
        op = Op::Set { .value = 5 };
        clk = '1'; await 1ns; clk = '0'; await 1ns;
        op = Op::Add(3);
        clk = '1'; await 1ns; clk = '0'; await 1ns;
        op = Op::Nop;
        clk = '1'; await 1ns; clk = '0'; await 1ns;
        print!("<{}>", total);
    }
}
"#,
    );
    assert!(out.contains("<8>"), "{out}");
}

#[test]
fn sum_type_rules_are_reported() {
    let (_, text, _) = build(
        "rules",
        r#"module m;
enum Mixed { A = 1, B(integer) }
enum Pair { One(integer), Two { a: integer, b: integer } }
#[test] entity Tb {}
impl Tb { process {
    let p: Pair = Pair::One(1);
    match p {
        Pair::One(x, y) => print!("{}", x),
        Pair::Two { a, c } => print!("{}", a),
    }
} }
"#,
        Emit::Metadata,
    );
    for expected in [
        "`Mixed` carries data, so its variants are names without discriminants",
        "`One` carries 1 value(s), not 2",
        "`Two` has no field `c`",
    ] {
        assert!(text.contains(expected), "{expected} in {text}");
    }
}

#[test]
fn a_sum_type_prints_its_variant() {
    let out = run(
        "printing",
        r#"module m;
use std::bits::unsigned;
enum Command { Idle, Write { addr: unsigned<16>, data: unsigned<32> }, Read(unsigned<16>) }
#[test] entity Tb {}
impl Tb { process {
    let a: Option<integer> = Some(3);
    let n: Option<integer> = None;
    let r: Result<integer, [Char; 3]> = Err("bad");
    let w: Command = Command::Write { .addr = 16, .data = 255 };
    print!("<{} {} {} {} {} {}>", a, n, r, w, Command::Read(7), Command::Idle);
} }
"#,
    );
    assert!(
        out.contains("<Some(3) None Err(bad) Write { addr: 16, data: 255 } Read(7) Idle>"),
        "{out}"
    );
}

#[test]
fn a_field_takes_a_nested_pattern() {
    let out = run(
        "nested",
        r#"module m;
use std::bits::unsigned;
enum Command { Idle, Write { addr: unsigned<16>, data: unsigned<32> }, Read(unsigned<16>) }
#[test] entity Tb {}
impl Tb { process {
    print!("<");
    for k in [3, 20] {
        let o: Option<integer> = Some(k);
        match o {
            Some(0..15) => print!("small "),
            Some(x) => print!("big{} ", x),
            None => print!("none "),
        }
    }
    let n: Option<integer> = None;
    let v: integer = match n {
        Some(0) => 100,
        Some(x) => x,
        _ => -1,
    };
    print!("v{} ", v);
    for c in [Command::Read(0), Command::Read(9), Command::Write { .addr = 1, .data = 7 }, Command::Idle] {
        match c {
            Command::Read(0) => print!("r0 "),
            Command::Write { addr: 1, data } => print!("w1:{} ", data),
            Command::Read(a) => print!("r{} ", a),
            _ => print!("other "),
        }
    }
    print!(">");
} }
"#,
    );
    assert!(out.contains("<small big20 v-1 r0 r9 w1:7 other >"), "{out}");
}

#[test]
fn another_modules_sum_type_matches() {
    let dir = std::env::temp_dir().join(format!("siox_payload_modules_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    std::fs::write(
        dir.join("shapes.siox"),
        "module shapes;\npub enum Shape { Dot, Circle(integer) }\n",
    )
    .unwrap();
    let binary = dir.join("main");
    let source = r#"module main;
use shapes::Shape;
#[test] entity Tb {}
impl Tb { process {
    let s: Shape = Shape::Circle(4);
    match s {
        Shape::Circle(r) => print!("<circle {}>", r),
        Shape::Dot => print!("<dot>"),
    }
} }
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("main.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let out = String::from_utf8_lossy(&Command::new(&binary).output().unwrap().stdout).into_owned();
    assert!(out.contains("<circle 4>"), "{out}");
}

#[test]
fn checked_arithmetic_returns_an_option() {
    let out = run(
        "checked",
        r#"module m;
use std::bits::unsigned;
#[test] entity Tb {}
impl Tb { process {
    let a: unsigned<8> = 200;
    let b: unsigned<8> = 100;
    let c: unsigned<8> = 20;
    print!("<{} {} {} {} {} {}>", a.checked_add(b), a.checked_add(c),
        c.checked_sub(a), a.checked_sub(c), c.checked_mul(c), c.checked_mul(b));
    match a.checked_add(c) {
        Some(sum) => print!("<sum {}>", sum),
        None => print!("<overflow>"),
    }
} }
"#,
    );
    assert!(
        out.contains("<None Some(220) None Some(180) None None><sum 220>"),
        "{out}"
    );
}

#[test]
fn variants_share_one_region() {
    // Only the tagged variant is ever read, so the variants overlap after
    // the tag (owner, 2026-12-02): `Cmd` is its 2-bit tag plus its widest
    // variant, 48 bits, not 2 + 48 + 16.
    let dir = std::env::temp_dir().join(format!("siox_payload_region_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(
                dir.join("region.siox"),
                "module m;\nuse std::bits::unsigned;\n\
                 pub enum Cmd { Idle, Write { addr: unsigned<16>, data: unsigned<32> }, Read(unsigned<16>) }\n\
                 pub entity E { cmd: Cmd in }\nimpl E {}\n"
                    .to_string(),
            ),
            Emit::Ir,
        ),
    );
    let design = compilation.design.expect("lowered");
    let cmd = design.source_layouts.get("E.cmd").expect("a layout");
    assert!(cmd.is_overlay(), "{cmd:#?}");
    assert_eq!(cmd.bit_width(), Some(50));
}

#[test]
fn collections_return_an_option_where_they_can_find_nothing() {
    // Owner, 2026-12-02: no try/catch; a lookup that can come up empty
    // returns `Option`, as Rust's does.
    let out = run(
        "collections",
        r#"module m;
use std::alloc::vec::Vec;
use std::collections::{VecDeque, BinaryHeap, LinkedList, BTreeSet, BTreeMap};
#[test] entity Tb {}
impl Tb { process {
    let v: Vec<integer>;
    let q: VecDeque<integer>;
    let h: BinaryHeap<integer>;
    let l: LinkedList<integer>;
    let s: BTreeSet<integer>;
    let m: BTreeMap<integer, integer>;
    print!("<{} {} {} {} {} {} {} {}>", v.pop(), v.first(), q.pop_front(), q.get(0),
        h.peek(), l.back(), s.last(), m.get(1));
    v.push(4); q.push_back(5); h.push(6); l.push_back(7); m.insert(1, 8);
    let added: Bool = s.insert(9);
    print!("<{} {} {} {} {} {} {} {}>", v.last(), q.front(), q.get(1), h.pop(), l.pop_front(),
        s.first(), m.get(1), m.remove(2));
    print!("<{} {}>", v.pop().unwrap_or(-1), v.pop().unwrap_or(-1));
} }
"#,
    );
    assert!(
        out.contains("<None None None None None None None None><Some(4) Some(5) None Some(6) Some(7) Some(9) Some(8) None><4 -1>"),
        "{out}"
    );
}

#[test]
fn a_called_sum_type_matches_in_hardware() {
    // `match mk(a)` in a hardware process: the scrutinee's hidden local takes
    // the function's written result type; a function returning different
    // variants from its branches has a hardware form.
    let out = run(
        "called",
        r#"module m;
use std::bits::unsigned;
pub enum Op { Nop, Add(unsigned<8>) }
fn mk(v: unsigned<8>) -> Op { if v == 0 { return Op::Nop; } return Op::Add(v); }
pub entity Q { a: unsigned<8> in, y: unsigned<8> out }
impl Q { process { match mk(a) { Op::Add(v) => { y = v; } Op::Nop => { y = 1; } } } }
#[test] entity Tb {}
impl Tb {
    let a: unsigned<8> = 200;
    let y: unsigned<8>;
    let dut: Q = Q { .a = a, .y = y };
    process { await 1ns; print!("<{}>", y); a = 0; await 1ns; print!("<{}>", y); }
}
"#,
    );
    assert!(out.contains("<200><1>"), "{out}");
}

#[test]
fn signed_checked_arithmetic_returns_an_option() {
    let out = run(
        "signed_checked",
        r#"module m;
use std::bits::signed;
#[test] entity Tb {}
impl Tb { process {
    let p: signed<8> = 100; let n: signed<8> = -100; let s: signed<8> = 20;
    let m1: signed<8> = -1; let mn: signed<8> = -128; let z: signed<8> = 0;
    let t: signed<8> = 12; let u: signed<8> = -11; let f: signed<8> = 5;
    print!("<{} {} {} {}>", p.checked_add(p), p.checked_add(s), n.checked_add(n), n.checked_add(p));
    print!("<{} {} {} {}>", n.checked_sub(p), p.checked_sub(n), p.checked_sub(s), z.checked_sub(mn));
    print!("<{} {} {} {} {} {}>", t.checked_mul(t), t.checked_mul(u), mn.checked_mul(m1),
        m1.checked_mul(mn), m1.checked_mul(s), f.checked_mul(u));
} }
"#,
    );
    assert!(
        out.contains("<None Some(120) None Some(0)><None None Some(80) None><None None None None Some(-20) Some(-55)>"),
        "{out}"
    );
}

#[test]
fn a_generic_functions_option_matches_in_hardware() {
    // `match wrap(a)` with `wrap<T>(x: T) -> Option<T>`: the scrutinee's
    // hidden local binds `T` from the argument's written type (a port, a
    // block local).
    let out = run(
        "generic_hardware",
        r#"module m;
use std::bits::unsigned;
fn wrap<T>(x: T) -> Option<T> { return Some(x); }
fn nonzero<T>(x: T, zero: Bool) -> Option<T> { if zero { return None; } return Some(x); }
pub entity Q { a: unsigned<8> in, z: Bit in, y: unsigned<8> out, w: unsigned<8> out }
impl Q {
    process { match wrap(a) { Some(v) => { y = v; } None => { y = 1; } } }
    process { let b: unsigned<8> = a + 1; match nonzero(b, z == '1') { Some(v) => { w = v; } None => { w = 7; } } }
}
#[test] entity Tb {}
impl Tb {
    let a: unsigned<8> = 200;
    let z: Bit = '0';
    let y: unsigned<8>;
    let w: unsigned<8>;
    let dut: Q = Q { .a = a, .z = z, .y = y, .w = w };
    process { await 1ns; print!("<{} {}>", y, w); z = '1'; await 1ns; print!("<{} {}>", y, w); }
}
"#,
    );
    assert!(out.contains("<200 201><200 7>"), "{out}");
}

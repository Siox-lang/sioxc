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
    Write { addr: unsigned[16], data: unsigned[32] },
    Read(unsigned[16]),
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
fn find(xs: integer[4], wanted: integer) -> Option<integer> {
    for k in 0..3 {
        if xs[k] == wanted { return Some(k); }
    }
    return None;
}
fn digit(c: Char) -> Result<integer, Char[5]> {
    if c >= '0' and c <= '9' { return Ok(std::text::unicode(c) - 48); }
    return Err("digit");
}
#[test] entity Tb {}
impl Tb { process {
    let xs: integer[4] = [5, 7, 9, 11];
    print!("<");
    match find(xs, 9) {
        Some(at) => print!("at{} ", at),
        None => print!("missing "),
    }
    let miss: Option<integer> = find(xs, 4);
    print!("{} {} {} ", miss.is_none(), miss.unwrap_or(-1), find(xs, 11).unwrap());
    let d: Result<integer, Char[5]> = digit('7');
    let e: Result<integer, Char[5]> = digit('x');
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
pub enum Op { Nop, Add(unsigned[8]), Set { value: unsigned[8] } }
pub entity Acc { clk: Bit in, op: Op in, total: unsigned[8] out, }
impl Acc {
    let sum: unsigned[8] = 0;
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
    let total: unsigned[8];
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
    match p {
        Pair::One(0..3) => print!("small"),
        _ => print!("other"),
    }
} }
"#,
        Emit::Metadata,
    );
    for expected in [
        "`Mixed` carries data, so its variants are names without discriminants",
        "`One` carries 1 value(s), not 2",
        "`Two` has no field `c`",
        "a nested pattern is not supported yet",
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
enum Command { Idle, Write { addr: unsigned[16], data: unsigned[32] }, Read(unsigned[16]) }
#[test] entity Tb {}
impl Tb { process {
    let a: Option<integer> = Some(3);
    let n: Option<integer> = None;
    let r: Result<integer, Char[3]> = Err("bad");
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

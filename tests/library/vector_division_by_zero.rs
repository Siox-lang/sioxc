//! `/` and `%` by zero on `unsigned` and `signed` stop the test, and std says
//! so in the bodies of their `Div` and `Rem`. An operator whose body is no
//! value (it checks, prints, loops) is a call of that body: it was dropped
//! for the kernel's operation, so `a / z` was 0 where `a.div(z)` stopped, and
//! a `signed` quotient was one of raw words (`-7 / 2` was 124).
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use siox::ir::Calls;
use std::process::Command;

/// Compile `source`'s tests: the diagnostics, and the output of a run with
/// whether it passed. A call expanded, always made, or kept for a debugger
/// says the same.
fn run(name: &str, source: &str) -> (String, Option<(bool, String)>) {
    let source = format!("module app;\nuse std::logic::*;\n{source}");
    let ways = [
        (Calls::Chosen, false),
        (Calls::Called, false),
        (Calls::InPlace, false),
        (Calls::Chosen, true),
    ];
    let mut results = ways.iter().enumerate().map(|(way, &(calls, debug))| {
        let file = format!("siox_vdz_{name}_{way}_{}", std::process::id());
        let binary = std::env::temp_dir().join(file);
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory("app.siox", source.clone()),
                Emit::TestExecutable,
            )
            .with_tests(true)
            .with_debug(debug)
            .with_calls(calls)
            .with_output(&binary),
        );
        let diagnostics = compilation.render_diagnostics();
        if !compilation.succeeded() {
            return (diagnostics, None);
        }
        let output = Command::new(&binary).output().unwrap();
        let _ = std::fs::remove_file(&binary);
        let text = [output.stdout, output.stderr].concat();
        let text = String::from_utf8_lossy(&text).into_owned();
        (diagnostics, Some((output.status.success(), text)))
    });
    let first = results.next().unwrap();
    for other in results {
        assert_eq!(first, other, "{name}");
    }
    first
}

fn passes(name: &str, source: &str) -> String {
    match run(name, source) {
        (_, Some((true, text))) => text,
        (diagnostics, other) => panic!("{name}: {diagnostics}\n{other:?}"),
    }
}

/// Every test of `source` stops at a division by zero and prints nothing
/// marked `after`.
fn stops(name: &str, source: &str) {
    let (diagnostics, Some((passed, text))) = run(name, source) else {
        panic!("{name} did not build");
    };
    let tests = source.matches("#[test]").count();
    assert!(!passed, "{name}: {text}");
    assert_eq!(text.matches("... FAILED").count(), tests, "{name}: {text}");
    assert_eq!(
        text.matches("division by zero").count(),
        tests,
        "{name}: {diagnostics}{text}"
    );
    // A report quotes the line that divides, which may print it.
    let after = text.lines().any(|line| line.starts_with("after"));
    assert!(!after, "{name}: {text}");
}

/// One test entity per statement list.
fn processes(bodies: &[&str]) -> String {
    let entity = |(index, body): (usize, &&str)| {
        format!("#[test] entity T{index} {{}} impl T{index} {{ process {{ {body} }} }}\n")
    };
    bodies.iter().enumerate().map(entity).collect()
}

#[test]
fn a_test_process_stops_at_a_division_by_zero() {
    stops(
        "process",
        &processes(&[
            "let a: unsigned<8> = 7; let z: unsigned<8> = 0; print!(\"after {}\", a / z);",
            "let a: unsigned<8> = 7; let z: unsigned<8> = 0; print!(\"after {}\", a % z);",
            "let a: signed<8> = -7; let z: signed<8> = 0; print!(\"after {}\", a / z);",
            "let a: signed<8> = -7; let z: signed<8> = 0; print!(\"after {}\", a % z);",
            "let a: unsigned<8> = 7; let z: unsigned<8> = 0; a /= z; print!(\"after\");",
            "let a: signed<8> = 7; let z: signed<8> = 0; a %= z; print!(\"after\");",
            "let a: unsigned<200> = 7; let z: unsigned<200> = 0; a = a / z; print!(\"after\");",
            "let a: signed<100> = 7; let z: signed<100> = 0; a = a % z; print!(\"after\");",
            "let z: unsigned<8> = 0; let q: unsigned<8> = 200 / z; print!(\"after\");",
            "let a: unsigned<8> = 7; let z: unsigned<8> = 0; if a / z == 0 { print!(\"after\"); }",
            "let a: unsigned<8> = 7; if a / (a - 7) == 0 { print!(\"after\"); }",
        ]),
    );
}

#[test]
fn a_function_stops_its_caller() {
    let functions = "
fn sized(a: unsigned<8>, b: unsigned<8>) -> unsigned<8> { return a / b; }
fn open(a: signed, b: signed) -> signed { return a % b; }
fn generic<W: integer>(a: unsigned<W>, b: unsigned<W>) -> unsigned<W> { return a / b; }
fn any<T: Div<T, T>>(a: T, b: T) -> T { return a / b; }
fn local(a: unsigned<8>, b: unsigned<8>) -> unsigned<8> { let q: unsigned<8> = a / b; return q + q; }
";
    let vectors = "let a: unsigned<8> = 7; let z: unsigned<8> = 0;";
    let bodies = [
        format!("{vectors} print!(\"after {{}}\", sized(a, z));"),
        "let a: signed<8> = 7; let z: signed<8> = 0; print!(\"after {}\", open(a, z));".into(),
        format!("{vectors} print!(\"after {{}}\", generic(a, z));"),
        format!("{vectors} print!(\"after {{}}\", any(a, z));"),
        format!("{vectors} print!(\"after {{}}\", local(a, z));"),
    ];
    let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
    stops("function", &format!("{functions}{}", processes(&bodies)));
}

#[test]
fn hardware_stops_at_a_division_by_zero() {
    let design = |ports: &str, body: &str, stimulus: &str| {
        format!(
            "entity D {{ clk: Bit in, a: {ports} in, b: {ports} in, q: {ports} out }}
impl D {{ {body} }}
#[test] entity T {{}}
impl T {{
    let clk: Bit; let a: {ports} = 12; let b: {ports} = 4; let q: {ports};
    let d: D = D {{ .clk = clk, .a = a, .b = b, .q = q }};
    process {{ await 1ns; {stimulus} await 1ns; print!(\"after\"); }}
}}"
        )
    };
    let zero = "b = 0;";
    let edge = "clk = '1'; await 1ns; assert_eq!(q, 3); clk = '0'; b = 0; await 1ns; clk = '1';";
    for (name, ports, body, stimulus) in [
        ("connected", "unsigned<8>", "q = a / b;", zero),
        ("wide_connected", "unsigned<130>", "q = a % b;", zero),
        ("signed", "signed<8>", "q = a / b;", zero),
        ("combinational", "signed<8>", "process { q = a % b; }", zero),
        (
            "clocked",
            "unsigned<8>",
            "process { if clk.rising() { q = a / b; } }",
            edge,
        ),
    ] {
        stops(name, &design(ports, body, stimulus));
    }
}

/// What is not selected does not run.
#[test]
fn a_division_that_is_not_selected_does_not_stop() {
    let text = passes(
        "unselected",
        "entity G { a: unsigned<8> in, b: unsigned<8> in, q: unsigned<8> out, s: signed<8> out,
    r: signed<8> out, big: Bool out, m: unsigned<8> out }
impl G {
    q = if b == 0 { 0 } else { a / b };
    s = if b == 0 { 0 } else { signed<8>(a) / signed<8>(b) };
    big = b != 0 and a / b > 1;
    m = match b { 0 => 99, _ => a % b };
    process { r = 0; if b != 0 and a / b > 1 { r = signed<8>(a) % signed<8>(b); } }
}
fn safe(a: unsigned<8>, b: unsigned<8>) -> unsigned<8> { if b == 0 { return 255; } return a / b; }
#[test] entity T {}
impl T {
    let a: unsigned<8>; let b: unsigned<8>; let q: unsigned<8>; let s: signed<8>;
    let r: signed<8>; let big: Bool; let m: unsigned<8>;
    let g: G = G { .a = a, .b = b, .q = q, .s = s, .r = r, .big = big, .m = m };
    process {
        await 1ns; print!(\"{} {} {} {} {}\", q, s, r, big, m);
        a = 17; b = 5; await 1ns; print!(\"{} {} {} {} {} {}\", q, s, r, big, m, safe(a, b));
        b = 0; await 1ns; print!(\"{} {} {} {} {} {}\", q, s, r, big, m, safe(a, b));
        let z: unsigned<8> = 0;
        let k: unsigned<8> = if z == 0 { 1 } else { a / z };
        if z != 0 and a / z > 1 { print!(\"wrong\"); }
        if z == 0 or a / z > 1 { print!(\"k {}\", k); }
        print!(\"{:?} {:?}\", a.checked_div(z), a.checked_rem(z));
    }
}",
    );
    for line in [
        // `m` is 99 as a `match` reads an unset `b` as 0
        // (`tests/mirror/open/logic_match_unknown`).
        "XXXXXXXX XXXXXXXX 0 false 99",
        "3 3 2 true 2 3",
        "0 0 0 false 99 255",
        "k 1",
        "None None",
    ] {
        assert!(text.lines().any(|l| l == line), "{line}: {text}");
    }
}

/// Every pair of `signed<4>` and `unsigned<4>` against Rust's own division,
/// as an expression, through a width-generic function and in hardware.
#[test]
fn quotients_and_remainders_are_as_before() {
    let text = passes(
        "values",
        "fn quotient(a: signed, b: signed) -> signed { return a / b; }
fn remainder(a: signed, b: signed) -> signed { return a % b; }
entity D { a: signed<4> in, b: signed<4> in, u: unsigned<4> in, v: unsigned<4> in,
    q: signed<4> out, r: signed<4> out, w: unsigned<4> out, x: unsigned<4> out }
impl D { q = a / b; r = a % b; w = u / v; x = u % v; }
#[test] entity T {}
impl T {
    let a: signed<4>; let b: signed<4> = 1; let u: unsigned<4>; let v: unsigned<4> = 1;
    let q: signed<4>; let r: signed<4>; let w: unsigned<4>; let x: unsigned<4>;
    let d: D = D { .a = a, .b = b, .u = u, .v = v, .q = q, .r = r, .w = w, .x = x };
    process {
        for i in 0..15 { for j in 1..15 {
            let b0: integer = if j < 8 { j } else { j - 16 };
            let a0: integer = if i < 8 { i } else { i - 16 };
            a = a0; b = b0; u = i; v = j;
            await 1ns;
            print!(\"s {} {} {} {} {} {} {} {}\", a, b, a / b, a % b, quotient(a, b), remainder(a, b), q, r);
            print!(\"u {} {} {} {} {} {}\", u, v, u / v, u % v, w, x);
        } }
    }
}",
    );
    let mut checked = 0;
    for line in text.lines() {
        let numbers: Vec<i32> = (line.split(' ').skip(1))
            .filter_map(|n| n.parse().ok())
            .collect();
        let wraps = |n: i32| if n == 8 { -8 } else { n };
        match (line.get(..2), numbers.as_slice()) {
            (Some("s "), &[a, b, ref given @ ..]) => {
                let (q, r) = (wraps(a / b), a % b);
                assert_eq!(given, [q, r, q, r, q, r], "{line}");
            }
            (Some("u "), &[a, b, ref given @ ..]) => {
                assert_eq!(given, [a / b, a % b, a / b, a % b], "{line}");
            }
            _ => continue,
        }
        checked += 1;
    }
    assert_eq!(checked, 2 * 16 * 15);
}

/// Past 64 bits, with each sign of each operand.
#[test]
fn wide_quotients_and_remainders_are_exact() {
    let text = passes(
        "wide_exact",
        &processes(&["
        let a: signed<100> = 1; a = (a << 80) + 7; let b: signed<100> = 12345;
        print!(\"{} {}\", a / b, a % b); print!(\"{} {}\", -a / b, -a % b);
        print!(\"{} {}\", a / -b, a % -b); print!(\"{} {}\", -a / -b, -a % -b);
        let u: unsigned<200> = 1; u = (u << 150) + 7; let v: unsigned<200> = 12345;
        print!(\"{} {}\", u / v, u % v);"]),
    );
    let (a, b) = ((1i128 << 80) + 7, 12345);
    let mut expected: Vec<String> = [(a, b), (-a, b), (a, -b), (-a, -b)]
        .map(|(a, b)| format!("{} {}", a / b, a % b))
        .to_vec();
    // 2^150 + 7, by Python.
    expected.push("115613421847384356505328956618023097317354 11501".into());
    let printed: Vec<&str> = (text.lines())
        .filter(|l| l.starts_with(|c: char| c == '-' || c.is_ascii_digit()))
        .collect();
    assert_eq!(printed, expected, "{text}");
}

/// A divisor with an `'X'` is not zero, whatever its value bits are.
#[test]
fn a_metavalue_divisor_is_not_zero() {
    let text = passes(
        "meta",
        &processes(&[
            "let a: unsigned<4> = 7; let b: unsigned<4> = \"00X0\"; let q: unsigned<4> = a / b;
             let r: unsigned<4> = a % b; let p: unsigned<4> = b / a;
             print!(\"{} {} {}\", q[3], r[0], p[1]);
             let u: signed<4> = \"UUUU\"; let s: signed<4> = 7; let t: signed<4> = s / u;
             print!(\"{}\", t[2]);",
        ]),
    );
    assert!(text.contains("\n'X' 'X' 'X'\n'X'\n"), "{text}");
}

/// The same in hardware, where the body is expanded in the design's process.
#[test]
fn a_metavalue_divisor_is_not_zero_in_hardware() {
    let text = passes(
        "hardware_meta",
        "entity D { clk: Bit in, a: unsigned<4> in, b: unsigned<4> in, q: unsigned<4> out,
    r: unsigned<4> out, t: signed<4> out }
impl D {
    q = a / b;
    process { r = a % b; }
    process { if clk.rising() { t = signed<4>(a) / signed<4>(b); } }
}
#[test] entity T {}
impl T {
    let clk: Bit; let a: unsigned<4> = 7; let b: unsigned<4> = \"00X0\";
    let q: unsigned<4>; let r: unsigned<4>; let t: signed<4>;
    let d: D = D { .clk = clk, .a = a, .b = b, .q = q, .r = r, .t = t };
    process {
        await 1ns; clk = '1'; await 1ns; print!(\"{} {} {}\", q[0], r[0], t[0]);
        b = \"UUUU\"; await 1ns; print!(\"{} {}\", q[0], r[0]);
    }
}",
    );
    assert!(text.contains("\n'X' 'X' 'X'\n'X' 'X'\n"), "{text}");
}

/// An operator of a type of the user's is its body, whatever is in it.
#[test]
fn an_operator_with_effects_runs_its_body() {
    let source = "
struct Meters(unsigned<8>);
impl Add<Meters, Meters> for Meters {
    fn add(rhs: Meters) -> Meters {
        if unsigned<8>(rhs) == 0 { error!(\"adds nothing\"); }
        return self + rhs + 100;
    }
}
impl Mul<Meters, Meters> for Meters {
    fn mul(rhs: Meters) -> Meters {
        let total: unsigned<8> = 0;
        for i in 0..2 { total = total + unsigned<8>(self); }
        return Meters(total + unsigned<8>(rhs));
    }
}
impl Neg<Meters> for Meters {
    fn neg() -> Meters { print!(\"negated\"); return Meters(200); }
}
impl Eq<Meters> for Meters {
    fn eq(rhs: Meters) -> Bool { print!(\"compared\"); return true; }
}
struct Bag { pub items: [integer; 4] }
impl Index<integer, integer> for Bag {
    fn index(at: integer) -> integer {
        if at > 3 { error!(\"no item {}\", at); }
        return self.items[at];
    }
}
#[vector] struct Nibble([Logic]);
impl BinaryOperator<\"mix\", Nibble, Nibble> for Nibble {
    attr precedence = 35;
    fn apply(rhs: Nibble) -> Nibble {
        let kept: Nibble<4> = self;
        for i in 0..3 { if rhs[i] == '1' { kept[i] = '0'; } }
        return kept;
    }
}
";
    let text = passes(
        "own",
        &format!(
            "{source}{}",
            processes(&[
                "let a: Meters = Meters(5); let b: Meters = Meters(7);
                 print!(\"add {}\", unsigned<8>(a + b));
                 print!(\"mul {}\", unsigned<8>(a * b));
                 print!(\"neg {}\", unsigned<8>(-a));
                 print!(\"same {}\", a == b);
                 a += b; print!(\"sum {}\", unsigned<8>(a));
                 let n: Nibble<4> = \"1111\"; let m: Nibble<4> = \"0101\"; print!(\"mix {:b}\", n mix m);
                 let g: Bag = Bag { .items = [1, 2, 3, 4] }; print!(\"item {}\", g[2]);",
            ])
        ),
    );
    for line in [
        "add 112",
        "mul 22",
        "negated",
        "neg 200",
        "compared",
        "same true",
        "sum 112",
        "mix 1010",
        "item 3",
    ] {
        assert!(text.lines().any(|l| l == line), "{line}: {text}");
    }
    let (_, Some((passed, text))) = run(
        "own_stops",
        &format!(
            "{source}{}",
            processes(&[
                "let a: Meters = Meters(5); print!(\"after {}\", unsigned<8>(a + Meters(0)));"
            ])
        ),
    ) else {
        panic!("did not build");
    };
    assert!(!passed && text.contains("adds nothing") && !text.contains("after"));
}

/// A fixed-point division by zero stops in its own body, narrow or wide, and
/// not in the word division under it.
#[test]
fn a_fixed_point_division_by_zero_stops() {
    let format = |format: &str| {
        format!("let a: {format} = {format}(3.5); let z: {format} = {format}(0.0); print!(\"after {{}}\", a / z);")
    };
    let bodies = [
        "ufixed<8, 4>",
        "sfixed<8, 4>",
        "ufixed<48, 24>",
        "sfixed<48, 24>",
    ]
    .map(format);
    let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
    let source = format!("use std::fixed::*;\n{}", processes(&bodies));
    stops("fixed", &source);
    let (_, Some((_, text))) = run("fixed_place", &source) else {
        panic!("did not build");
    };
    // `#[track_caller]`: at the program's line, not at std's.
    assert_eq!(text.matches("--> app.siox:").count(), 4, "{text}");
}

/// The smallest divisor is not zero, nor is one with a metavalue; and
/// floating point is IEEE's, whose word divisions never see a zero.
#[test]
fn other_fixed_and_floating_point_quotients_are_as_before() {
    let text = passes(
        "formats",
        "use std::fixed::*;
use std::float::*;
#[test] entity T {}
impl T { process {
    let a: ufixed<8, 4> = ufixed<8, 4>(3.5); let step: ufixed<8, 4> = ufixed<8, 4>(0.0625);
    let c: sfixed<48, 24> = sfixed<48, 24>(-3.5); let d: sfixed<48, 24> = sfixed<48, 24>(1.5);
    print!(\"fixed {} {} {}\", real(step / step), real(a / a), real(c / d) < -2.33);
    let x: ufixed<8, 4> = \"000000X0\"; let y: sfixed<48, 24>; y[0] = 'X';
    print!(\"meta {} {}\", real(a / x), real(c / y));
    let f: float<32, 23> = float<32, 23>(3.5); let fz: float<32, 23> = float<32, 23>(0.0);
    let g: float<64, 52> = float<64, 52>(3.5); let gz: float<64, 52> = float<64, 52>(0.0);
    let h: float<128, 112> = float<128, 112>(3.5); let hz: float<128, 112> = float<128, 112>(0.0);
    print!(\"float {} {} {} {} {}\", f / fz, g / gz, h / hz, g / g, gz / g);
    print!(\"nan {} {} {}\", fz / fz, gz / gz, hz / hz);
    let s: float<64, 52> = float<64, 52>(0.0625); let m: float<128, 112> = float<128, 112>(0.0625);
    print!(\"small {} {}\", s / s, m / m);
} }",
    );
    for line in [
        "fixed 1 1 true",
        "meta 0 0",
        "float inf inf inf 1 0",
        "nan NaN NaN NaN",
        "small 1 1",
    ] {
        assert!(text.lines().any(|l| l == line), "{line}: {text}");
    }
}

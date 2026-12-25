//! A call evaluates each of its arguments once, in source order, before its
//! body runs, whether the body needs them or not: `pick(z, 7 / z)` with `z` 0
//! stops, though `pick` returns 0 then. Only `and`, `or`, `nand` and `nor` of
//! `Bool` and `Bit` skip their right operand where the left one decides, as
//! VHDL's do.
#![cfg(feature = "llvm")]

use std::process::Command;

fn directory(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_eager_{}_{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn compile(name: &str, source: &str, flags: &[&str]) -> std::process::Output {
    let dir = directory(name);
    let file = dir.join("app.siox");
    std::fs::write(&file, source).unwrap();
    Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .args(flags)
        .arg("-o")
        .arg(dir.join("test"))
        .arg(&file)
        .output()
        .unwrap()
}

/// Build `source`'s tests with and without `-g` and run them: whether they
/// passed and what they printed, the same of both.
fn run(name: &str, source: &str) -> Option<(bool, String)> {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return None;
    }
    let mut results = Vec::new();
    for flags in [&[][..], &["-g"][..]] {
        let built = compile(name, source, flags);
        assert!(
            built.status.success(),
            "{name} {flags:?} did not build:\n{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let ran = Command::new(directory(name).join("test")).output().unwrap();
        results.push((
            ran.status.success(),
            String::from_utf8_lossy(&ran.stdout).to_string(),
        ));
    }
    std::fs::remove_dir_all(directory(name)).unwrap();
    assert_eq!(results[0], results[1], "{name} differs with -g");
    results.pop()
}

const DECLARATIONS: &str = r#"module app;
use std::logic::*;
use std::bits::*;
struct My { pub v: Bool, pub n: integer }
impl And<My, My> for My {
    fn and(rhs: My) -> My { if self.v { return rhs; } return self; }
}
impl BinaryOperator<"over", integer, integer> for My {
    attr precedence = 40;
    fn apply(rhs: integer) -> integer { if self.v { return rhs; } return 0; }
}
impl My {
    pub static fn first(a: integer, b: integer) -> integer { if a == 0 { return 0; } return b; }
    pub fn with(b: integer) -> integer { if self.v { return b; } return 0; }
}
fn pick(a: integer, b: integer) -> integer { if a == 0 { return 0; } return b; }
fn unread(a: integer, b: integer) -> integer { return a; }
#[inline(never)]
fn called(a: integer, b: integer) -> integer { if a == 0 { return 0; } return b; }
fn big(a: integer, b: integer) -> integer {
    if a == 0 { return 0; }
    if a == 1 { return b * 3 + a; }
    if a == 2 { return b * 5 - a * 7; }
    if a == 3 { return b * 5 - a * 9 + b * b; }
    return b * 11 - a * 9 + b * b * a;
}
fn looped(a: integer, b: integer) -> integer {
    let n: integer = 0;
    while n < 3 { if a == 0 { return 0; } n = n + b; }
    return n;
}
fn wrapped(a: integer, b: integer) -> integer { return pick(a, 7 / b); }
fn huge(z: integer) -> unsigned<80> { let v: unsigned<80> = 0; return v - unsigned<80>(z + 1); }
fn narrow(a: integer, b: unsigned<4>) -> integer { return a; }
fn left(a: Logic, b: Logic) -> Logic { return a; }
"#;

/// Calls that do not read the argument that fails, and what fails.
const STOPPING: [(&str, &str); 18] = [
    ("pick(z, 7 / z)", "division by zero"),
    ("pick(z, a[i])", "index 9 is outside declared range 0..3"),
    ("pick(z, integer(natural(z - 1)))", "natural"),
    ("unread(z, 7 / z)", "division by zero"),
    (
        "pick(z, integer(unsigned<8>(7) / unsigned<8>(z)))",
        "division by zero",
    ),
    (
        "unread(z, i * 9223372036854775807)",
        "does not fit in 64 bits",
    ),
    ("pick(z, integer(huge(z)))", "does not fit in 64 bits"),
    (
        "narrow(z, i * 100)",
        "a number does not fit the vector it is stored in",
    ),
    ("called(z, 7 / z)", "division by zero"),
    ("big(z, 7 / z)", "division by zero"),
    ("looped(z, 7 / z)", "division by zero"),
    ("wrapped(z, z)", "division by zero"),
    ("pick(z, pick(z, 7 / z))", "division by zero"),
    ("My::first(z, 7 / z)", "division by zero"),
    (
        "(My { .v = false, .n = 1 }).with(7 / z)",
        "division by zero",
    ),
    ("(My { .v = false, .n = 1 }) over 7 / z", "division by zero"),
    (
        "((My { .v = false, .n = 1 }) and (My { .v = true, .n = 7 / z })).n",
        "division by zero",
    ),
    ("unread(7 / z, a[i])", "division by zero"),
];

const VALUES: &str = "let z: integer = 5; while z > 0 { z = z - 1; }
    let i: integer = z + 9; let a: [integer; 4] = [1, 2, 3, 4];";

#[test]
fn an_argument_the_body_does_not_read_is_evaluated() {
    for (at, (call, message)) in STOPPING.iter().enumerate() {
        // Two divisions of one statement fail in order; the last pair is of
        // two kinds, which are reported index first.
        let message = if at + 1 == STOPPING.len() {
            "index 9 is outside declared range 0..3"
        } else {
            message
        };
        let source = format!(
            "{DECLARATIONS}#[test] entity T {{}}
impl T {{ process {{ {VALUES}
    print!(\"before\");
    print!(\"{{}}\", {call});
}} }}
"
        );
        let Some((passed, text)) = run(&format!("process{at}"), &source) else {
            return;
        };
        assert!(!passed, "{call} passed:\n{text}");
        assert!(text.contains(message), "{call}:\n{text}");
        assert!(text.contains("before"), "{call}:\n{text}");
    }
}

#[test]
fn hardware_evaluates_every_argument() {
    for (at, (call, message)) in STOPPING.iter().enumerate().take(16) {
        // Hardware has no `while`.
        if call.starts_with("looped") || call.contains("huge") {
            continue;
        }
        for body in [format!("y = {call};"), format!("process {{ y = {call}; }}")] {
            let source = format!(
                "{DECLARATIONS}entity D {{ z: integer in, i: integer in, a: [integer; 4] in, y: integer out }}
impl D {{ {body} }}
#[test] entity T {{}}
impl T {{
    let z: integer = 1; let i: integer = 2; let a: [integer; 4] = [1, 2, 3, 4]; let y: integer;
    let d: D = {{ .z = z, .i = i, .a = a, .y = y }};
    process {{ await 1ns; print!(\"first {{}}\", y); z = 0; i = 9; await 1ns; print!(\"second\"); }}
}}
"
            );
            let Some((passed, text)) = run(&format!("hardware{at}"), &source) else {
                return;
            };
            assert!(!passed, "{call} passed:\n{text}");
            assert!(text.contains(message), "{call}:\n{text}");
        }
    }
}

/// A function whose result is a constant text evaluates its arguments too.
#[test]
fn a_constant_text_is_a_call_too() {
    for (at, text) in ["named", ""].iter().enumerate() {
        let source = format!(
            "{DECLARATIONS}
fn label(x: integer) -> [Char] {{ return \"{text}\"; }}
#[test] entity T {{}}
impl T {{ process {{ {VALUES}
    print!(\"<{{}}>\", label(7 / (z + 1)));
    print!(\"<{{}}>\", label(7 / z));
}} }}
"
        );
        let Some((passed, printed)) = run(&format!("text{at}"), &source) else {
            return;
        };
        assert!(!passed, "{printed}");
        assert!(printed.contains(&format!("<{text}>")), "{printed}");
        assert!(printed.contains("division by zero"), "{printed}");
    }
}

/// The first argument that fails is the one reported, and a check of the body
/// is after both.
#[test]
fn arguments_are_evaluated_in_source_order() {
    let source = format!(
        "{DECLARATIONS}
fn late(a: integer, b: integer) -> integer {{ return 1 / (a - a) + b; }}
#[test] entity T {{}}
impl T {{ process {{ {VALUES}
    print!(\"{{}}\", late(z,
        8 / z));
}} }}
#[test] entity U {{}}
impl U {{ process {{ {VALUES}
    print!(\"{{}}\", unread(6 / z,
        8 / z));
}} }}
"
    );
    let Some((passed, text)) = run("order", &source) else {
        return;
    };
    assert!(!passed);
    let shown: Vec<_> = text.lines().filter(|line| line.contains(" / z")).collect();
    assert_eq!(shown.len(), 2, "{text}");
    assert!(shown[0].contains("8 / z));"), "{text}");
    assert!(shown[1].contains("unread(6 / z,"), "{text}");
}

/// What a call within an argument prints is printed once, before the body's.
#[test]
fn an_argument_with_an_effect_runs_once() {
    let source = format!(
        "{DECLARATIONS}
fn loud(a: integer) -> integer {{ print!(\"loud {{}}\", a); return a; }}
fn mine(a: integer) -> My {{ print!(\"mine {{}}\", a); return My {{ .v = true, .n = a }}; }}
fn code(a: integer) -> Logic {{ print!(\"code {{}}\", a); return '1'; }}
#[test] entity T {{}}
impl T {{ process {{ {VALUES}
    print!(\"{{}}\", pick(z, loud(1)));
    print!(\"{{}}\", unread(loud(2), loud(3)));
    print!(\"{{}}\", ((My {{ .v = false, .n = 4 }}) and mine(5)).n);
    let l: Logic = '0'; print!(\"{{}}\", l and code(6));
    print!(\"{{}}\", (My {{ .v = false, .n = 1 }}) over loud(7));
}} }}
"
    );
    let Some((passed, text)) = run("effects", &source) else {
        return;
    };
    assert!(passed, "{text}");
    let printed: Vec<_> = text.lines().skip(2).take(11).collect();
    assert_eq!(
        printed,
        ["loud 1", "0", "loud 2", "loud 3", "2", "mine 5", "4", "code 6", "'0'", "loud 7", "0"],
        "{text}"
    );
}

/// Calls in the arguments of calls, of an array's elements and of a selected
/// arm each run once, and a recursion that nothing stops is reported.
#[test]
fn calls_within_arguments_run_once() {
    let source = format!(
        "{DECLARATIONS}
fn num(a: integer) -> integer {{ print!(\"num {{}}\", a); return a; }}
fn yes(a: integer) -> Bool {{ print!(\"yes {{}}\", a); return true; }}
fn two(a: integer, b: integer, c: integer) -> integer {{ return if a == 1 {{ c }} else {{ b }}; }}
fn fib(n: integer) -> integer {{ if n < 2 {{ return n; }} return fib(n - 1) + fib(n - 2); }}
fn sum(n: integer) -> integer {{ return if n <= 0 {{ 0 }} else {{ pick(n, n + sum(n - 1)) }}; }}
#[test] entity T {{}}
impl T {{ process {{ {VALUES}
    let x: [Bool; 2] = [false, false]; let y: [Bool; 2] = x and [yes(1), yes(2)];
    print!(\"{{:?}}\", y);
    print!(\"{{}}\", two(num(1), num(2), num(3)));
    print!(\"{{}}\", two(1, num(4), pick(num(5), num(6))));
    print!(\"{{}}\", if z == 0 {{ pick(z, num(7)) }} else {{ pick(z, num(8)) }});
    print!(\"{{}}\", z != 0 and pick(z, num(9)) == 1);
    print!(\"{{}} {{}}\", fib(15), sum(100));
}} }}
"
    );
    let Some((passed, text)) = run("calls", &source) else {
        return;
    };
    assert!(passed, "{text}");
    let printed: Vec<_> = text.lines().skip(2).take(15).collect();
    assert_eq!(
        printed,
        [
            "yes 1",
            "yes 2",
            "[false, false]",
            "num 1",
            "num 2",
            "num 3",
            "3",
            "num 4",
            "num 5",
            "num 6",
            "6",
            "num 7",
            "0",
            "false",
            "610 5050"
        ],
        "{text}"
    );
    let source = format!(
        "{DECLARATIONS}
fn deep(n: integer) -> integer {{ return pick(n, deep(n - 1)); }}
#[test] entity T {{}}
impl T {{ process {{ {VALUES}
    print!(\"{{}}\", deep(i));
}} }}
"
    );
    let (passed, text) = run("deep", &source).unwrap();
    assert!(!passed && text.contains("too deep"), "{text}");
}

/// `and`, `or`, `nand` and `nor` of `Bool` and `Bit` skip what the left operand
/// decides, checks and effects; those of `Logic` and vectors, and `xor`, take
/// both sides.
#[test]
fn boolean_operators_skip_what_the_left_operand_decides() {
    let source = format!(
        "{DECLARATIONS}
fn yes(a: integer) -> Bool {{ print!(\"yes {{}}\", a); return true; }}
fn one(a: integer) -> Bit {{ print!(\"one {{}}\", a); return '1'; }}
#[test] entity T {{}}
impl T {{ process {{ {VALUES}
    let t: Bool = z == 0; let f: Bool = z != 0;
    let h: Bit = if t {{ '1' }} else {{ '0' }}; let l: Bit = if t {{ '0' }} else {{ '1' }};
    let v: [Bit; 4] = ['1', '1', '0', '0'];
    print!(\"{{}} {{}} {{}} {{}}\", f and 7 / z == 1, t or 7 / z == 1, f nand 7 / z == 1, t nor 7 / z == 1);
    print!(\"{{}} {{}} {{}} {{}}\", l and v[i], h or v[i], l nand v[i], h nor v[i]);
    print!(\"{{}} {{}} {{}} {{}}\", f and yes(1), t or yes(2), f nand yes(3), t nor yes(4));
    print!(\"{{}} {{}} {{}} {{}}\", l and one(1), h or one(2), l nand one(3), h nor one(4));
    print!(\"{{}} {{}}\", f.and(7 / z == 1), t.or(7 / z == 1));
    print!(\"{{}}\", pick(z, if z == 0 {{ 1 }} else {{ 7 / z }}));
    print!(\"{{}}\", match z {{ 0 => 2, _ => pick(z, 7 / z) }});
}} }}
"
    );
    let Some((passed, text)) = run("skips", &source) else {
        return;
    };
    assert!(passed, "{text}");
    let printed: Vec<_> = text.lines().skip(2).take(7).collect();
    assert_eq!(
        printed,
        [
            "false true true false",
            "'0' '1' '1' '0'",
            "false true true false",
            "'0' '1' '1' '0'",
            "false true",
            "0",
            "2"
        ],
        "{text}"
    );
    for (at, call) in [
        "f xor 7 / z == 1",
        "g and w[i]",
        "u and p[i]",
        "[f, f] and [7 / z == 1, t]",
        "left('0', w[i])",
    ]
    .iter()
    .enumerate()
    {
        let source = format!(
            "{DECLARATIONS}
#[test] entity T {{}}
impl T {{ process {{ {VALUES}
    let t: Bool = z == 0; let f: Bool = z != 0;
    let g: Logic = '0'; let w: [Logic; 4] = ['1', '1', '0', '0'];
    let u: unsigned<4> = 0; let p: [unsigned<4>; 4] = [1, 2, 3, 4];
    print!(\"{{:?}}\", {call});
}} }}
"
        );
        let (passed, text) = run(&format!("takes{at}"), &source).unwrap();
        assert!(!passed, "{call} passed:\n{text}");
    }
}

/// `valid and mem[i]`: a guard of an index, of `Bit`s, in hardware and in a
/// test.
#[test]
fn a_bit_guards_an_index() {
    let source = "module app;
entity Guard { valid: Bit in, i: integer<0..15> in, y: Bit out, w: Bit out }
impl Guard {
    let mem: [Bit; 4] = ['1', '0', '1', '1'];
    y = valid and mem[i];
    process { if valid nand mem[i] { w = '0'; } else { w = '1'; } }
}
#[test] entity T {}
impl T {
    let valid: Bit = '0'; let i: integer<0..15> = 9; let y: Bit; let w: Bit;
    let g: Guard = { .valid = valid, .i = i, .y = y, .w = w };
    process {
        let mem: [Bit; 4] = ['1', '0', '1', '1'];
        await 1ns; print!(\"{} {} {}\", y, w, valid and mem[i]);
        i = 2; valid = '1'; await 1ns; print!(\"{} {} {}\", y, w, valid and mem[i]);
        i = 1; await 1ns; print!(\"{} {} {}\", y, w, valid and mem[i]);
    }
}
";
    let Some((passed, text)) = run("guard", source) else {
        return;
    };
    assert!(passed, "{text}");
    let printed: Vec<_> = text.lines().skip(2).take(3).collect();
    assert_eq!(
        printed,
        ["'0' '0' '0'", "'1' '1' '1'", "'0' '0' '0'"],
        "{text}"
    );
}

/// Only `core` and `std` may say that an operator skips an operand.
#[test]
fn a_user_operator_cannot_skip_an_operand() {
    let source = "module app;
use core::attrs::short_circuit;
struct My { pub v: Bool }
impl And<My, My> for My {
    attr short_circuit = true;
    fn and(rhs: My) -> My { return rhs; }
}
#[test] entity T {}
impl T { process { print!(\"never\"); } }
";
    let built = compile("reserved", source, &[]);
    let text = String::from_utf8_lossy(&built.stderr);
    std::fs::remove_dir_all(directory("reserved")).unwrap();
    assert!(!built.status.success());
    assert!(
        text.contains("`short_circuit` is reserved to `core` and `std`"),
        "{text}"
    );
}

/// An argument that cannot fail adds nothing to the program.
#[test]
fn an_argument_that_cannot_fail_costs_nothing() {
    let source = |argument: &str| {
        format!(
            "module app;
fn pick(a: Bool, b: Bool) -> Bool {{ if a {{ return b; }} return a; }}
#[test] entity T {{}}
impl T {{ process {{
    let z: integer = 5; while z > 0 {{ z = z - 1; }}
    let t: Bool = z == 0;
    print!(\"{{}}\", pick(t, {argument}));
}} }}
"
        )
    };
    let ir = |name: &str, argument: &str| {
        let dir = directory(name);
        let file = dir.join("app.siox");
        std::fs::write(&file, source(argument)).unwrap();
        let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(["--test", "--emit", "llvm-ir"])
            .arg(&file)
            .output()
            .unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(built.status.success());
        String::from_utf8_lossy(&built.stdout).to_string()
    };
    assert!(!ir("free", "not t").contains("sdiv"));
    assert!(ir("fails", "7 / z == 1").contains("sdiv"));
}

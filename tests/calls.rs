//! Which functions native code calls and which it runs in place: chosen by
//! how often each is called, on the finished design. What a program does
//! never depends on it.

use siox::compiler::{Artifact, CompileRequest, Compiler, Emit, SourceInput};
use siox::ir::Calls;
use std::process::Command;

const SOURCE: &str = r#"module calls;

fn mixed(a: integer, b: integer) -> integer {
    let c: integer = a * 31 + b; let d: integer = c * 7 - a; let e: integer = d * c + 3; let f: integer = e - d * 5;
    let g: integer = f * 3 + c - e; let h: integer = g + f * 11 - d; let i: integer = h * 13 + g; let j: integer = i - h * 2 + f;
    return j + i * 3 - g + e * 2 - c;
}
fn once(a: integer, b: integer) -> integer {
    return mixed(a, b) + a * 3 - b * 5 + (a - b) * (a + b) - a * 7 + b * 9 - (a + 1) * (b + 1);
}
#[inline(never)] fn kept(a: integer, b: integer) -> integer {
    return a * 3 - b * 5 + (a - b) * (a + b) - a * 7 + b * 9 - (a + 1) * (b + 1);
}
fn sum(n: integer) -> integer { if n <= 0 { return 0; } return n + sum(n - 1); }
fn guarded(n: integer) -> integer {
    if n > 100 { return -1; }
    return sum(n) + n * 3 - (n + 1) * (n + 2) + n * 5 - (n - 4) * 6 + n * n * 9 - (n + 8) * 2 + n * 11;
}

entity Part { a: integer in, y: integer out }
impl Part { y = mixed(a, 2) + mixed(3, a); }

#[test] entity T {}
impl T {
    let a: integer = 4; let y: integer;
    let part: Part = { .a = a, .y = y };
    process {
        for i in 1..3 {
            a = i * 5;
            await 1ns;
            print!("{} {} {} {}", y, once(a, i), kept(i, a), mixed(i, i));
            print!("{} {} {}", guarded(i), guarded(a * 50), sum(a));
        }
    }
}
"#;

/// The program compiled as `emit` with its calls run as `calls` says.
fn compile(name: &str, emit: Emit, calls: Calls, debug: bool) -> (std::path::PathBuf, String) {
    compile_source(name, SOURCE, emit, calls, debug)
}

fn compile_source(
    name: &str,
    source: &str,
    emit: Emit,
    calls: Calls,
    debug: bool,
) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("siox_calls_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory(dir.join("calls.siox"), source), emit)
            .with_tests(true)
            .with_debug(debug)
            .with_calls(calls)
            .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{calls:?}: {}",
        compilation.render_diagnostics()
    );
    let text = match compilation.artifact {
        Some(Artifact::Text(text)) => text,
        _ => String::new(),
    };
    (binary, text)
}

/// The names of the functions `calls` leaves in the native code.
fn functions(calls: Calls) -> Vec<String> {
    functions_of(SOURCE, calls)
}

fn functions_of(source: &str, calls: Calls) -> Vec<String> {
    let (_, ir) = compile_source("ir", source, Emit::LlvmIr, calls, false);
    let mut names: Vec<String> = (ir.lines())
        .filter(|line| line.starts_with("define"))
        .filter_map(|line| line.split("@sx.fn.").nth(1)?.split('(').next())
        .filter_map(|name| Some(name.split('.').nth(1)?.to_string()))
        .collect();
    names.sort();
    names
}

/// A function called once is run where it is called, unless the source asks
/// for the call; one that calls itself can only be called.
#[test]
fn a_function_is_called_when_that_saves_a_copy() {
    assert_eq!(functions(Calls::Chosen), ["kept", "mixed", "sum"]);
    assert_eq!(functions(Calls::Called), ["kept", "mixed", "once", "sum"]);
    assert_eq!(functions(Calls::InPlace), ["sum"]);
}

/// Every choice gives the same results, for a debugger too.
#[test]
fn no_result_depends_on_the_choice() {
    let run = |name: &str, calls, debug| {
        let (binary, _) = compile(name, Emit::TestExecutable, calls, debug);
        let output = Command::new(&binary).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let chosen = run("chosen", Calls::Chosen, false);
    // sum(15), and guarded(750), where the recursion is not reached.
    assert!(chosen.contains(" -1 120\n"), "{chosen}");
    for (name, calls, debug) in [
        ("in_place", Calls::InPlace, false),
        ("called", Calls::Called, false),
        ("chosen_debug", Calls::Chosen, true),
        ("in_place_debug", Calls::InPlace, true),
    ] {
        assert_eq!(run(name, calls, debug), chosen, "{name}");
    }
}

/// A function that can fail runs only where it is called: `guard(4, 0)`
/// divides nothing. Its shared copy ran whatever was selected, and the test
/// failed on a division by zero. One that does fail stops the process there.
#[test]
fn a_function_that_can_fail_runs_only_where_it_is_selected() {
    let source = r#"module selected;
fn divided(a: integer, b: integer) -> integer {
    let c: integer = a * 31 + b; let d: integer = c * 7 - a; let e: integer = d * c + 3; let f: integer = e - d * 5;
    let g: integer = f * 3 + c - e; let h: integer = g + f * 11 - d; let i: integer = h * 13 + g; let j: integer = i - h * 2 + f;
    return (j + i * 3 - g + e * 2 - c) / b;
}
fn guard(a: integer, b: integer) -> integer {
    if b == 0 { return -7; }
    return divided(a, b) + divided(b, b);
}
entity E { a: integer in, b: integer in, y: integer out }
impl E { if b != 0 { y = divided(a, b) - divided(b, b); } else { y = -9; } }
#[test] entity T {}
impl T {
    let a: integer = 4; let b: integer; let y: integer;
    let e: E = { .a = a, .b = b, .y = y };
    process {
        await 1ns; print!("{} {}", guard(a, b), y);
        b = 3; await 1ns; print!("{} {}", guard(a, b), y);
        b = 0; let last: integer = divided(a, b); print!("not reached {}", last);
    }
}
"#;
    for (name, calls) in [
        ("selected_chosen", Calls::Chosen),
        ("selected_called", Calls::Called),
        ("selected_in_place", Calls::InPlace),
    ] {
        let (binary, _) = compile_source(name, source, Emit::TestExecutable, calls, false);
        let output = Command::new(&binary).output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            text.contains("-7 -9\n36937690 10322900\n"),
            "{name}: {text}"
        );
        assert!(text.contains("division by zero"), "{name}: {text}");
        assert!(!text.contains("not reached"), "{name}: {text}");
    }
}

/// Functions with equal bodies are one, whatever their arguments looked like
/// and whatever they are called, those that call themselves included. Two that
/// fail at different places are two: each reports its own.
#[test]
fn functions_that_do_the_same_are_one() {
    let source = r#"module same;
#[inline(never)] fn left(a: integer, b: integer) -> integer { return a * 3 - b * 5 + (a - b) * (a + b); }
#[inline(never)] fn right(x: integer, y: integer) -> integer { return x * 3 - y * 5 + (x - y) * (x + y); }
#[inline(never)] fn over(a: integer, b: integer) -> integer {
    return a * 3 / b;
}
#[inline(never)] fn under(a: integer, b: integer) -> integer {
    return a * 3 / b;
}
fn sum(n: integer) -> integer { if n <= 0 { return 0; } return n + sum(n - 1); }
#[inline(never)] fn kind(n: integer) -> integer { return n * n - 1; }
#[test] entity T {}
impl T {
    let a: integer; let b: integer; let c: integer<0..9>;
    process {
        a = 4; b = 7; c = 2; await 1ns;
        print!("{} {} {}", left(a, b), right(a, b), left(3, a));
        print!("{} {} {}", over(a, 2), under(b, 3), sum(a) + sum(3) + sum(b));
        print!("{} {}", left(3, c), kind(c));
        print!("{}", under(a, c - 2));
    }
}
"#;
    assert_eq!(
        functions_of(source, Calls::Chosen),
        // An argument with a range has a copy for itself.
        ["kind", "left", "left", "over", "sum", "under"]
    );
    for (name, calls) in [
        ("same_chosen", Calls::Chosen),
        ("same_called", Calls::Called),
        ("same_in_place", Calls::InPlace),
    ] {
        let (binary, _) = compile_source(name, source, Emit::TestExecutable, calls, false);
        let output = Command::new(&binary).output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            text.contains("-56 -56 -18\n6 7 44\n4 3\n"),
            "{name}: {text}"
        );
        assert!(text.contains("calls.siox:8:"), "{name}: {text}");
    }
}

/// What a function saves decides, not how large it is: a small one called
/// often is called, a constant is no call at all.
#[test]
fn the_calls_of_a_function_decide_with_its_size() {
    let source = r#"module size;
fn small(a: integer, s: integer) -> integer { return (a >> s) + (a << s) - (s >> a); }
fn folded(a: integer) -> integer { return a * 3 - (a + 2) * (a - 7) + a * a; }
#[test] entity T {}
impl T {
    let a: integer; let b: integer;
    process {
        for i in 1..2 {
            a = i * 40; b = i;
            await 1ns;
            print!("{} {} {}", small(a, b), small(b, i), small(a + b, b));
            print!("{} {}", folded(5), folded(9));
        }
    }
}
"#;
    assert_eq!(functions_of(source, Calls::Chosen), ["small"]);
    assert_eq!(functions_of(source, Calls::InPlace), [""; 0]);
}

/// An event is of the signal passed, and a parameter is a value: a function
/// that reads one always runs where it is called.
#[test]
fn a_function_that_reads_an_event_runs_in_place() {
    let source = r#"module event;
use std::logic::Bit;
trait Clocked { fn rose() -> Bool; }
impl Clocked for Bit {
    #[inline(never)] fn rose() -> Bool { return self::event and self::old == '0' and self == '1'; }
}
entity Count { clk: Bit in, n: integer out }
impl Count { let c: integer = 0; if clk.rose() { c = c + 1; } n = c; }
#[test] entity T {}
impl T {
    let clk: Bit = '0'; let n: integer;
    let count: Count = { .clk = clk, .n = n };
    for i in 1..6 { clk = not clk; await 1ns; }
    assert!(n == 3, "three rising edges, not {}", n);
}
"#;
    for calls in [Calls::Chosen, Calls::Called] {
        assert!(!functions_of(source, calls).contains(&"rose".to_string()));
    }
}

const BODIES: &str = r#"module bodies;
use std::bits::unsigned;

fn weight(v: unsigned<16>, limit: integer) -> integer {
    let n: integer = 0;
    for i in 0..15 {
        if v[i] == '1' { n = n + 1; }
        if v[i] == 'X' { return 0 - i; }
        if n > limit { return n; }
    }
    return n;
}
fn heaviest(a: unsigned<16>, b: unsigned<16>) -> integer {
    let best: integer = 0;
    for i in 0..1 {
        let w: integer = 0;
        if i == 0 { w = weight(a, 16); } else { w = weight(b, 16); }
        if w > best { best = w; }
    }
    return best;
}
fn pick(v: unsigned<16>, from: integer) -> unsigned<8> {
    let r: unsigned<8> = 0;
    for i in 0..7 { r[i] = v[from + i]; }
    return r;
}
fn quotients(n: integer, by: integer) -> integer {
    let sum: integer = 0; let d: integer = by;
    while d > 0 - 2 { sum = sum + n / d; d = d - 1; }
    return sum;
}
fn outer(n: integer, by: integer) -> integer {
    let t: integer = 1;
    for i in 1..n { t = t + quotients(i, by) * i; }
    return t;
}
fn checked(n: integer) -> integer {
    let t: integer = 0;
    for i in 0..n { let k: integer = i * 3; print!("k {}", k); assert!(k < 7, "k too large"); t = t + k; }
    return t;
}

#[test] entity Values {}
impl Values {
    process {
        let a: unsigned<16> = 0xF0F0; let b: unsigned<16> = 0x0001;
        print!("{} {} {}", weight(a, 16), weight(a, 2), heaviest(a, b));
        b[3] = 'X';
        print!("{} {} {} {}", weight(b, 16), heaviest(b, a), pick(b, 1)[2] == 'X', pick(a, 3));
        await 1ns;
        b = 0xFFFF;
        print!("{} {}", weight(b, 16), heaviest(b, a));
    }
    process { await 1ns; for i in 1..3 { print!("{}", weight(0xFF, i)); } }
}
#[test] entity Divides {}
impl Divides { process { for i in 1..2 { print!("{}", outer(i, 3)); } print!("not reached"); } }
#[test] entity Indexes {}
impl Indexes { process { let a: unsigned<16> = 0xF0F0; for i in 7..12 { print!("{}", pick(a, i)); } print!("not reached"); } }
#[test] entity Asserts {}
impl Asserts { process { for i in 1..5 { print!("{}", checked(i)); } print!("not reached"); } }
#[test] entity After {}
impl After { process { print!("{} {}", checked(2), quotients(4, 0 - 2)); } }
"#;

/// A function with loops is one body that every process calls, each call with
/// locals of its own. What fails in it, however deep, ends the test with the
/// message and place it has where the body is expanded, and a parameter takes
/// the codes beside its elements along.
#[test]
fn a_function_with_loops_is_called() {
    let called = |calls| {
        let (_, ir) = compile_source("ir", BODIES, Emit::LlvmIr, calls, false);
        ir.matches("%pv.body").count()
    };
    assert_eq!(called(Calls::InPlace), 0);
    assert!(called(Calls::Chosen) > 0);
    let run = |name: &str, calls, debug| {
        let (binary, _) = compile_source(name, BODIES, Emit::TestExecutable, calls, debug);
        let output = Command::new(&binary).output().unwrap();
        String::from_utf8_lossy(&output.stdout).to_string()
            + &String::from_utf8_lossy(&output.stderr)
    };
    let expanded = run("bodies_in_place", Calls::InPlace, false);
    for part in [
        "8 3 8\n-3 8 true 30\n16 16\n2\n3\n4\n",
        "division by zero\n",
        "calls.siox:29:35",
        "index 16 is outside declared range 15..0\n",
        "calls.siox:24:30",
        "k 0\nk 3\n3\nk 0\nk 3\nk 6\n9\nk 0\nk 3\nk 6\nk 9\n",
        "k too large\n",
        "k 0\nk 3\nk 6\n9 0\n",
        "2 passed; 3 failed",
    ] {
        assert!(expanded.contains(part), "{part:?} in {expanded}");
    }
    assert!(!expanded.contains("not reached"), "{expanded}");
    assert_eq!(run("bodies_chosen", Calls::Chosen, false), expanded);
    assert_eq!(run("bodies_called", Calls::Called, false), expanded);
    assert_eq!(run("bodies_debug", Calls::Chosen, true), expanded);
}

/// An argument outside the range of its parameter is reported at the call that
/// passes it, whichever call the body was built from.
#[test]
fn a_call_checks_the_range_of_what_it_passes() {
    let source = r#"module calls;
fn times(x: integer<0..7>, n: integer) -> integer { let t: integer = 0; for i in 1..n { t = t + x * i; if t > 900 { return t; } } return t; }
#[test] entity T {}
impl T { process {
    let k: integer = 3; print!("{} {}", times(k, 2), times(k + 1, 3));
    k = 9;
    print!("{}", times(k, 4));
} }
"#;
    for (name, calls) in [
        ("range_chosen", Calls::Chosen),
        ("range_called", Calls::Called),
        ("range_in_place", Calls::InPlace),
    ] {
        let (binary, _) = compile_source(name, source, Emit::TestExecutable, calls, false);
        let output = Command::new(&binary).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).to_string()
            + &String::from_utf8_lossy(&output.stderr);
        assert!(text.contains("9 24\n"), "{name}: {text}");
        assert!(
            text.contains("value 9 is outside declared range 0..7"),
            "{name}: {text}"
        );
        assert!(text.contains("calls.siox:7:24"), "{name}: {text}");
    }
}

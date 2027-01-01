//! Instances connected to the elements of an array of `Bit`, `Logic`, `Bool` or
//! a plain enum. Such an array is one vector, and each element is connected by
//! a process with its index. They share one body, which is given the index:
//! with a body each, 4,000 inputs took LLVM 10 s, for 2 s of `unsigned<8>`.

use std::path::PathBuf;
use std::process::{Command, Output};

fn sioxc(name: &str, source: &str, options: &[&str]) -> (PathBuf, Output) {
    let dir = std::env::temp_dir().join("siox_many_one_symbol_inputs");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let out = dir.join(format!("{name}.out"));
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .args(options)
        .arg("-o")
        .arg(&out)
        .arg(&file)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{name}: {errors}");
    (out, output)
}

fn run_to_the_end(name: &str, source: &str, options: &[&str]) {
    let (binary, _) = sioxc(name, source, options);
    let output = Command::new(binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let errors = String::from_utf8_lossy(&output.stderr);
    let ended = output.status.success() && text.contains("\ndone\n");
    assert!(ended, "{name}: {text}{errors}");
}

/// The type, a value of it that depends on `i`, and the one an instance
/// answers with for the element before.
const TYPES: [(&str, &str, &str); 6] = [
    ("Bit", "(if (I) % 3 == 1 { '1' } else { '0' })", "bit"),
    ("Logic", "(if (I) % 3 == 1 { 'Z' } else { 'H' })", "logic"),
    ("Bool", "((I) % 3 == 1)", "bool"),
    (
        "Mode",
        "(if (I) % 3 == 1 { Mode::Run } else { Mode::Stop })",
        "enum",
    ),
    ("unsigned<8>", "unsigned<8>((I) % 256)", "byte"),
    ("unsigned<1>", "unsigned<1>((I) % 2)", "one"),
];

/// `n` registers in an entity, and `n` more in the test. The ones in the test
/// take the elements from the last to the first.
fn registers(ty: &str, value: &str, range: &str, n: u32) -> String {
    let at = |index: &str| value.replace('I', index);
    let (low, high) = match range {
        "" => (0, n - 1),
        _ => (5, n + 4),
    };
    let array = match range {
        "" => format!("[{ty}; {n}]"),
        _ => format!("[{ty}; {low}..{high}]"),
    };
    format!(
        r#"module m;
use std::logic::*;
use std::bits::unsigned;
enum Mode {{ Idle, Run, Stop }}
entity Reg {{ clk: Bit in, d: {ty} in, q: {ty} out }}
impl Reg {{ let r: {ty}; process {{ if clk.rising() {{ r = d; }} }} q = r; }}
entity Regs {{ clk: Bit in, d: {array} in, q: {array} out }}
impl Regs {{ for i in {low}..{high} {{ let u: Reg = {{ .clk = clk, .d = d[i], .q = q[i] }}; }} }}
#[test] entity T {{}}
impl T {{
    let clk: Bit = '0';
    let d: {array}; let q: {array}; let back: {array};
    let all: Regs = {{ .clk = clk, .d = d, .q = q }};
    for i in {low}..{high} {{
        let u: Reg = {{ .clk = clk, .d = d[{last} - i], .q = back[i] }};
    }}
    process {{
        for round in 0..1 {{
            for i in {low}..{high} {{ d[i] = {written}; }}
            await 1ns; clk = '1'; await 1ns; clk = '0'; await 1ns;
            for i in {low}..{high} {{
                assert!(q[i] == {straight});
                assert!(back[i] == {turned});
            }}
        }}
        print!("done");
    }}
}}
"#,
        last = low + high,
        written = at("i + round"),
        straight = at("i + round"),
        turned = at(&format!("{} - i + round", low + high)),
    )
}

/// 45 elements of 32 bits and 267 of 4 end in a part of a word, and the last
/// in a part of a byte.
#[test]
fn each_instance_has_its_element() {
    for (ty, value, name) in TYPES {
        for (n, range, options) in [
            (70, "", &[][..]),
            (133, "from 5", &[][..]),
            (45, "from 5", &[][..]),
            (267, "", &[][..]),
            (45, "", &["-g"][..]),
        ] {
            let name = format!("values_{name}_{n}_{}_{}", range.len(), options.len());
            run_to_the_end(&name, &registers(ty, value, range, n), options);
        }
    }
}

/// A process whose index another one of its values has too, one that reads
/// another element and one that reads none are not taken for the others.
#[test]
fn processes_that_differ_in_more_keep_their_own() {
    let source = r#"module m;
use std::logic::*;
entity Inv { d: Bit in, q: Bit out, k: integer in, s: integer out }
impl Inv { q = not d; s = k + 1; }
#[test] entity T {}
impl T {
    let d: [Bit; 80]; let q: [Bit; 80]; let s: [integer; 80];
    for i in 0..79 {
        if i == 40 {
            let u: Inv = { .d = d[i] and d[i - 1], .q = q[i], .k = i, .s = s[i] };
        } else if i == 41 {
            let u: Inv = { .d = '1', .q = q[i], .k = i, .s = s[i] };
        } else {
            let u: Inv = { .d = d[i], .q = q[i], .k = i, .s = s[i] };
        }
    }
    process {
        for i in 0..79 { d[i] = if i % 2 == 0 { '1' } else { '0' }; }
        await 1ns;
        for i in 0..79 {
            let one: Bool = i % 2 == 0 and i != 40 or i == 41;
            assert!((q[i] == '0') == one);
            assert!(s[i] == i + 1);
        }
        print!("done");
    }
}
"#;
    run_to_the_end("differ", source, &[]);
}

/// The LLVM IR of `source`.
fn llvm_ir(name: &str, source: &str) -> String {
    let (out, output) = sioxc(name, source, &["--emit", "llvm-ir"]);
    match std::fs::read_to_string(out) {
        Ok(text) => text,
        Err(_) => String::from_utf8_lossy(&output.stdout).into_owned(),
    }
}

/// The functions of the processes, for `n` instances.
fn functions(ty: &str, value: &str, name: &str, n: u32) -> usize {
    let name = format!("functions_{name}_{n}");
    let text = llvm_ir(&name, &registers(ty, value, "", n));
    let of_processes = |line: &&str| line.starts_with("define") && line.contains("@sx.process.");
    let count = text.lines().filter(of_processes).count();
    assert!(count > 0, "{text}");
    count
}

#[test]
fn twice_the_elements_need_no_more_functions() {
    for (ty, value, name) in TYPES {
        let (few, many) = (
            functions(ty, value, name, 128),
            functions(ty, value, name, 256),
        );
        assert!(many < few + 16, "{ty}: {few} functions, then {many}");
    }
}

/// Each of the many signals of a test has its value and the one before.
#[test]
fn many_signals_of_a_test_are_committed() {
    let n = 150;
    let mut source = String::from("module m;\n#[test] entity T {}\nimpl T {\n");
    for i in 0..n {
        source += &format!("let a{i}: integer = {i}; let b{i}: integer;\n");
        source += &format!("b{i} = a{i} * 2;\n");
    }
    source += "process { await 1ns;\n";
    source.extend((0..n).map(|i| format!("a{i} = {};\n", i + 1)));
    source += "await 1ns;\n";
    source.extend((0..n).map(|i| format!("assert!(b{i} == {});\n", 2 * i + 2)));
    source.extend((0..n).map(|i| format!("assert!(b{i}::old == {});\n", 2 * i)));
    source += "print!(\"done\"); } }\n";
    run_to_the_end("signals", &source, &[]);
    run_to_the_end("signals_debug", &source, &["-g"]);
}

/// Two tests, so that the second starts after a reset. Each writes one element
/// at a time, and lets time pass in which none changes.
fn one_at_a_time(ty: &str, value: &str) -> String {
    let at = |index: &str| value.replace('I', index);
    let test = |name: &str, first: u32| {
        format!(
            r#"#[test] entity {name} {{}}
impl {name} {{
    let d: [{ty}; 70]; let q: [{ty}; 70]; let other: integer = 0;
    for i in 0..69 {{ let u: Same = {{ .d = d[i], .q = q[i] }}; }}
    process {{
        for i in 0..69 {{ d[i] = {start}; }}
        await 1ns;
        for i in 0..69 {{ assert!(q[i] == {start}); }}
        for k in 0..69 {{
            d[k] = {next}; await 1ns;
            other = k; await 1ns;
            for i in 0..69 {{ assert!(q[i] == (if i <= k {{ {then} }} else {{ {start} }})); }}
        }}
        print!("done");
    }}
}}
"#,
            start = at(&format!("i + {first}")),
            next = at(&format!("k + {}", first + 1)),
            then = at(&format!("i + {}", first + 1)),
        )
    };
    format!(
        r#"module m;
use std::logic::*;
use std::bits::unsigned;
enum Mode {{ Idle, Run, Stop }}
entity Same {{ d: {ty} in, q: {ty} out }}
impl Same {{ q = d; }}
{}{}"#,
        test("First", 0),
        test("Second", 1)
    )
}

#[test]
fn an_element_that_changes_alone_arrives() {
    for (ty, value, name) in TYPES {
        run_to_the_end(&format!("alone_{name}"), &one_at_a_time(ty, value), &[]);
    }
}

/// The values that the signals of a test start with arrive, also those that
/// never change.
#[test]
fn a_value_to_start_with_arrives() {
    let source = r#"module m;
entity Same { d: Bit in, q: Bit out }
impl Same { q = d; }
entity Add { a: integer in, b: integer in, y: integer out }
impl Add { y = a + b; }
#[test] entity First {}
impl First {
    let d: [Bit; 40] = ['1'; 40]; let q: [Bit; 40];
    for i in 0..39 { let u: Same = { .d = d[i], .q = q[i] }; }
    let a: integer = 1; let b: integer = 20; let y: integer; let sum: integer;
    let s: Add = {};
    s.a = a; s.b = b + 1; y = s.y; sum = s.y + a;
    process {
        await 1ns;
        for i in 0..39 { assert!(q[i] == '1'); }
        assert!(y == 22 and sum == 23);
        a = 2; await 1ns;
        assert!(y == 23 and sum == 25);
    }
}
#[test] entity Second {}
impl Second {
    let a: integer = 3; let y: integer;
    let s: Add = {};
    s.a = a; s.b = a * 2; y = s.y;
    process { await 1ns; assert!(y == 9); print!("done"); }
}
"#;
    run_to_the_end("start", source, &[]);
    run_to_the_end("start_debug", source, &["-g"]);
}

/// The connections run where their array has changed, all of them in one go.
/// Each ran in every commit, which took most of the time of a test.
#[test]
fn connections_wait_for_a_change() {
    let text = llvm_ir("wait", &one_at_a_time("Bit", TYPES[0].1));
    assert!(text.contains("@sx.wiring.stored"), "{text}");
    assert!(!text.contains("@sx.wiring.always"), "{text}");
    assert!(text.contains("@sx.process.together"), "{text}");
}

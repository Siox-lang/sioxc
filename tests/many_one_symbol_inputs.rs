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

/// The functions of the processes, for `n` instances.
fn functions(ty: &str, value: &str, name: &str, n: u32) -> usize {
    let name = format!("functions_{name}_{n}");
    let source = registers(ty, value, "", n);
    let (out, output) = sioxc(&name, &source, &["--emit", "llvm-ir"]);
    let text = match std::fs::read_to_string(out) {
        Ok(text) => text,
        Err(_) => String::from_utf8_lossy(&output.stdout).into_owned(),
    };
    let of_processes = |line: &&str| line.starts_with("define") && line.contains("@sx.process.");
    let count = text.lines().filter(of_processes).count();
    assert!(count > 0, "{text}");
    count
}

#[test]
fn twice_the_elements_need_no_more_functions() {
    for (ty, value, name) in TYPES {
        let (few, many) = (
            functions(ty, value, name, 64),
            functions(ty, value, name, 128),
        );
        assert!(many < few + 16, "{ty}: {few} functions, then {many}");
    }
}

/// More signals of a test than one function commits: each has its value and
/// the one before.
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

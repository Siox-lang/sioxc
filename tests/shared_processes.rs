//! Processes that differ only in what they work on run one body: each gives
//! its own results, and what goes wrong in one is reported as its own.
//!
//! A build with `-g` keeps a function for each process, so it is what a build
//! without must behave as.
#![cfg(feature = "llvm")]

use std::process::Command;

/// What the tests of `source` print and the waveform of the last of them,
/// built with `flags`.
fn run(name: &str, source: &str, flags: &[&str]) -> (String, String) {
    let name = format!("{name}{}", flags.concat());
    let dir = std::env::temp_dir().join(format!("siox_shared_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Both builds report the same path.
    let file = dir.join("shared.siox");
    let (bin, wave) = (dir.join(&name), dir.join(format!("{name}.vcd")));
    let dir = dir.join(format!("{name}.src"));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(file.file_name().unwrap());
    std::fs::write(&file, source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(flags)
        .arg("--test")
        .arg("shared.siox")
        .arg("-o")
        .arg(&bin)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = (Command::new(&bin).arg(format!("--output={}", wave.display())))
        .output()
        .unwrap();
    let wave = std::fs::read_to_string(&wave).unwrap();
    let wave = wave.lines().filter(|line| !line.starts_with("$date"));
    (
        String::from_utf8_lossy(&ran.stdout).to_string(),
        wave.collect::<Vec<_>>().join("\n"),
    )
}

/// Run `source` sharing bodies and not, and give what it prints.
fn same(name: &str, source: &str) -> String {
    let shared = run(name, source, &[]);
    let apart = run(name, source, &["-g"]);
    assert_eq!(shared.0, apart.0);
    assert_eq!(shared.1, apart.1, "waveforms");
    shared.0
}

/// The LLVM IR of `source`, before LLVM's own passes.
fn ir(source: &str) -> String {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory("shared.siox", source), Emit::Ir),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    siox::llvm::emit_module_ir(&compilation.design.expect("digital IR")).unwrap()
}

fn bodies(ir: &str) -> usize {
    ir.matches("define internal i8 @sx.process.body.").count()
}

/// The lines of the process functions in `ir`.
fn process_lines(ir: &str) -> usize {
    let mut inside = false;
    ir.lines()
        .filter(|line| {
            if line.starts_with("define") {
                inside = line.contains("i8 @sx.process.");
            }
            let counted = inside;
            inside &= !line.starts_with('}');
            counted
        })
        .count()
}

/// `count` registers with an increment, one after another.
fn chain(count: usize) -> String {
    let mut source = String::from(
        "module m;\nuse std::logic::Bit;\nuse std::bits::unsigned;\n\
         entity Leaf { clk: Bit in, d: unsigned<8> in, q: unsigned<8> out }\n\
         impl Leaf { process { if clk.rising() { let t: unsigned<8> = d; t = t + 1; q = t; } } }\n\
         entity Top { clk: Bit in, d: unsigned<8> in, q: unsigned<8> out }\n\
         impl Top {\nlet w0: unsigned<8>; w0 = d;\n",
    );
    for at in 0..count {
        source += &format!(
            "let w{}: unsigned<8>; let u{at}: Leaf = {{ .clk = clk, .d = w{at}, .q = w{} }};\n",
            at + 1,
            at + 1
        );
    }
    source
        + &format!(
            "q = w{count};\n}}\n#[test] entity T {{}}\nimpl T {{\n\
             let clk: Bit = '0'; let d: unsigned<8> = 5; let q: unsigned<8>;\n\
             let top: Top = {{ .clk = clk, .d = d, .q = q }};\n\
             process {{ for i in 1..{count} {{ clk = '1'; await 1ns; clk = '0'; await 1ns; }}\n\
             print!(\"q {{}}\", q); }}\n}}\n"
        )
}

/// One body serves every instance, and an instance adds the entries of its
/// register and of its two connections alone.
#[test]
fn equal_instances_have_one_body() {
    let (few, many) = (ir(&chain(4)), ir(&chain(40)));
    assert!(bodies(&few) > 0, "{few}");
    assert_eq!(bodies(&few), bodies(&many));
    let each = (process_lines(&many) - process_lines(&few)) as f64 / 36.0;
    // An entry of five lines for the register and each of its connections.
    assert!(each <= 15.0, "{each} lines for each instance");
    assert!(same("chain", &chain(40)).contains("q 45"));
}

/// Nested instances of a generic entity, in loops over arrays and with
/// signals of more than a word, with known and unknown inputs.
#[test]
fn each_instance_gives_its_own_results() {
    let printed = same(
        "results",
        "module m;\nuse std::logic::Bit;\nuse std::logic::Logic;\nuse std::bits::unsigned;\n\
         entity Leaf { clk: Bit in, d: unsigned<8> in, q: unsigned<8> out }\n\
         impl Leaf { process { if clk.rising() { q = d + 1; } } }\n\
         entity Pair { clk: Bit in, d: unsigned<8> in, q: unsigned<8> out }\n\
         impl Pair {\n\
         let m: unsigned<8>;\n\
         let a: Leaf = { .clk = clk, .d = d, .q = m };\n\
         let b: Leaf = { .clk = clk, .d = m, .q = q };\n\
         }\n\
         entity Most<W: integer> { x: [unsigned<W>; 5] in, sel: unsigned<3> in, y: unsigned<W> out, low: Logic out }\n\
         impl<W: integer> Most<W> { process {\n\
         let t: unsigned<W> = 0;\n\
         for i in 0..4 { if x[i] > t { t = x[i]; } }\n\
         y = t; low = if sel == 3 { 'Z' } else { x[sel][0] };\n\
         } }\n\
         entity Wide { clk: Bit in, d: unsigned<200> in, at: unsigned<3> in, q: unsigned<200> out }\n\
         impl Wide {\n\
         let store: unsigned<200> = 0;\n\
         process { if clk.rising() { store = d + 1; } }\n\
         process { q = store; q[at] = '1'; }\n\
         }\n\
         #[test] entity T {}\n\
         impl T {\n\
         let clk: Bit = '0'; let sel: unsigned<3> = 0;\n\
         let s: unsigned<8> = 5; let t: unsigned<8> = 50;\n\
         let p: unsigned<8>; let r: unsigned<8>;\n\
         let u: Pair = { .clk = clk, .d = s, .q = p };\n\
         let v: Pair = { .clk = clk, .d = t, .q = r };\n\
         let xs: [unsigned<8>; 5] = [1, 2, 9, 4, 5];\n\
         let ys: [unsigned<8>; 5] = [7, 6, 5, 4, 3];\n\
         let zs: [unsigned<12>; 5] = [700, 600, 500, 400, 3000];\n\
         let xm: unsigned<8>; let ym: unsigned<8>; let zm: unsigned<12>;\n\
         let xl: Logic; let yl: Logic; let zl: Logic;\n\
         let a: Most<8> = { .x = xs, .sel = sel, .y = xm, .low = xl };\n\
         let b: Most<8> = { .x = ys, .sel = sel, .y = ym, .low = yl };\n\
         let c: Most<12> = { .x = zs, .sel = sel, .y = zm, .low = zl };\n\
         let w0: unsigned<200> = 1; let w1: unsigned<200> = 2;\n\
         let q0: unsigned<200>; let q1: unsigned<200>;\n\
         let e: Wide = { .clk = clk, .d = w0, .at = sel, .q = q0 };\n\
         let f: Wide = { .clk = clk, .d = w1, .at = sel, .q = q1 };\n\
         process {\n\
         w1[190] = '1';\n\
         for i in 1..2 { clk = '1'; await 1ns; clk = '0'; await 1ns; }\n\
         print!(\"pairs {} {}\", p, r);\n\
         print!(\"wide {} {}\", q0, q1);\n\
         print!(\"most {} {} {} {} {} {}\", xm, ym, zm, xl, yl, zl);\n\
         sel = 2; ys[2][0] = 'U'; xs[2] = 0; await 1ns;\n\
         print!(\"then {} {} {} {} {}\", xm, zm, xl, yl, zl);\n\
         t[0] = 'X'; clk = '1'; await 1ns; print!(\"unknown {}\", r);\n\
         }\n}\n",
    );
    for line in [
        "pairs 7 52",
        "wide 3 1569275433846670190958947355801916604025588861116008628227",
        "most 9 7 3000 '1' '1' '0'",
        "then 5 3000 '0' 'U' '0'",
        "test m::T ... ok",
    ] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
}

/// A signal out of range is named by its own path, and a local out of range,
/// an index, and a division by zero show where they are written.
#[test]
fn a_failure_is_that_of_its_instance() {
    let test = |entity: &str, ty: &str, from: &str, to: &str| {
        same(
            "failure",
            &format!(
                "module m;\nuse std::logic::Bit;\nuse std::bits::unsigned;\n{entity}\n\
                 #[test] entity T {{}}\nimpl T {{\n\
                 let clk: Bit = '0'; let i: {ty} = {from}; let j: {ty} = {from}; let k: {ty} = {from};\n\
                 let x: {ty}; let y: {ty}; let z: {ty};\n\
                 let a: E = {{ .clk = clk, .d = i, .n = x }};\n\
                 let b: E = {{ .clk = clk, .d = j, .n = y }};\n\
                 let c: E = {{ .clk = clk, .d = k, .n = z }};\n\
                 process {{ clk = '1'; await 1ns; clk = '0'; await 1ns; print!(\"first {{}}\", y);\n\
                 j = {to}; clk = '1'; await 1ns; print!(\"not reached\"); }}\n}}\n"
            ),
        )
    };
    let signal = test(
        "entity E { clk: Bit in, d: integer in, n: integer out }\n\
         impl E { let held: integer<0..9>; process { if clk.rising() { held = d; } } n = held; }",
        "integer",
        "3",
        "12",
    );
    assert!(
        signal.contains("`T.b.held` left its range 0..9 (it was 12)"),
        "{signal}"
    );
    let local = test(
        "entity E { clk: Bit in, d: integer in, n: integer out }\n\
         impl E { process { if clk.rising() { let small: integer<0..9> = 1; small = d; n = small; } } }",
        "integer",
        "3",
        "12",
    );
    assert!(
        local.contains("`small` left its range 0..9 (it was 12)"),
        "{local}"
    );
    let index = test(
        "entity E { clk: Bit in, d: unsigned<4> in, n: unsigned<4> out }\n\
         impl E { let mem: [unsigned<4>; 10]; process { if clk.rising() { mem[d] = d; n = d; } } }",
        "unsigned<4>",
        "3",
        "12",
    );
    assert!(
        index.contains("index 12 is outside declared range 0..9"),
        "{index}"
    );
    let division = test(
        "entity E { clk: Bit in, d: integer in, n: integer out }\n\
         impl E { process { if clk.rising() { n = 100 / d; } } }",
        "integer",
        "3",
        "0",
    );
    assert!(division.contains("division by zero"), "{division}");
    for printed in [signal, local, index, division] {
        assert!(printed.contains("first ") && !printed.contains("not reached"));
    }
}

/// Entities that look alike do not share where the code differs: another
/// constant, another width, another place to report a failure at.
#[test]
fn processes_that_differ_keep_their_own_code() {
    let source = "module m;\nuse std::logic::Bit;\nuse std::bits::unsigned;\n\
         entity Add<K: integer, W: integer> { clk: Bit in, q: unsigned<W> out }\n\
         impl<K: integer, W: integer> Add<K, W> { process { if clk.rising() { q = q + K; } } }\n\
         #[test] entity T {}\nimpl T {\n\
         let clk: Bit = '0'; let x: unsigned<8>; let y: unsigned<8>; let z: unsigned<9>;\n\
         let a: Add<1, 8> = { .clk = clk, .q = x };\n\
         let b: Add<2, 8> = { .clk = clk, .q = y };\n\
         let c: Add<1, 9> = { .clk = clk, .q = z };\n\
         process { for i in 1..3 { clk = '1'; await 1ns; clk = '0'; await 1ns; } print!(\"{} {} {}\", x, y, z); }\n\
         }\n";
    assert_eq!(bodies(&ir(source)), 0);
    assert!(same("differ", source).contains("3 6 3"));
}

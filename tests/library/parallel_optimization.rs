//! Codegen units are optimized apart (`src/llvm/split.rs`): a design divided
//! into several must simulate as one unit does, in what it prints and in
//! every signal of its waveform.

#![cfg(feature = "llvm")]

use std::path::{Path, PathBuf};

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};

/// Entities that differ in width, so none share code, over everything units
/// share: signal state, a memory, functions called from several processes (one
/// with a loop, one that keeps a `static`), and wiring between instances.
fn design(entities: usize) -> String {
    let mut source = String::from(
        "module units;
use std::bits::unsigned;

enum Phase { Idle, Load, Run }

fn scramble(x: unsigned<32>) -> unsigned<32> {
    let y: unsigned<32> = x;
    for i in 0..4 {
        if y[0] == '1' { y = (y >> 1) xor 0xEDB88320; } else { y = y >> 1; }
    }
    return y;
}

fn ticket() -> integer {
    static let next: integer = 0;
    next = next + 1;
    return next;
}
",
    );
    let width = |k: usize| 8 + k % 23;
    for k in 0..entities {
        let (w, factor) = (width(k), k % 7 + 3);
        source += &format!(
            "
entity Queue{k} {{ clk: Logic in, push: Logic in, din: unsigned<{w}> in, dout: unsigned<{w}> out }}
impl Queue{k} {{
    let mem: [unsigned<{w}>; 8];
    let head: unsigned<3> = 0;
    let tail: unsigned<3> = 0;
    let phase: Phase = Phase::Idle;
    let sum: unsigned<{w}> = {k};
    process {{ if clk.rising() {{
        if push == '1' {{ mem[integer(head)] = din; head = head + 1; }} else {{ tail = tail + 1; }}
        match phase {{
            Phase::Idle => {{ if push == '1' {{ phase = Phase::Load; }} }}
            Phase::Load => {{ sum = sum + din; phase = Phase::Run; }}
            Phase::Run => {{ sum = (sum * {factor}) xor din; phase = Phase::Idle; }}
        }}
    }} }}
    dout = mem[integer(tail)] + sum;
}}
"
        );
    }
    source += "
#[test]
entity Units {}
impl Units {
    let clk: Logic = '0';
    let push: Logic = '0';
";
    for k in 0..entities {
        let w = width(k);
        source += &format!(
            "    let d{k}: unsigned<{w}> = 0;
    let q{k}: unsigned<{w}> = 0;
    let u{k}: Queue{k} = {{ .clk = clk, .push = push, .din = d{k}, .dout = q{k} }};
    process {{ await 7ns; print!(\"{k} is {{}}\\n\", ticket()); }}
"
        );
    }
    source += "    process {
        let seed: unsigned<32> = 0xACE1;
        for i in 0..40 {
            seed = scramble(seed);
            push = seed[3];
";
    for k in 0..entities {
        source += &format!("            d{k} = seed[{}..0] + {k};\n", width(k) - 1);
    }
    source += "            await 1ns; clk = '1'; await 1ns; clk = '0';\n        }\n";
    for k in 0..entities {
        source += &format!("        print!(\"{k} {{}}\\n\", q{k});\n");
    }
    source + "    }\n}\n"
}

fn build(dir: &Path, source: &str, units: usize) -> (Compilation, PathBuf) {
    let binary = dir.join(format!("units{units}"));
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("units.siox"), source),
            Emit::TestExecutable,
        )
        .with_output(&binary)
        .with_codegen_units(units),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    (compilation, binary)
}

/// What a simulation prints, and its waveform.
fn simulate(binary: &Path) -> (String, String) {
    let wave = binary.with_extension("vcd");
    let output = std::process::Command::new(binary)
        .arg("-o")
        .arg(&wave)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.contains("units1") && !line.contains("units4"))
        .collect::<Vec<_>>()
        .join("\n");
    (printed, std::fs::read_to_string(wave).unwrap())
}

#[test]
fn units_optimized_apart_simulate_as_one() {
    let dir = std::env::temp_dir().join(format!("siox_parallel_opt_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source = design(40);

    let (compilation, serial) = build(&dir, &source, 1);
    let objects = dir.join("objects");
    std::fs::create_dir_all(&objects).unwrap();
    let parts = siox::llvm::emit_link_objects(
        compilation.design.as_ref().unwrap(),
        &compilation.sources,
        &objects,
        false,
        4,
    )
    .unwrap();
    assert_eq!(parts.len(), 4, "the design is large enough for four units");

    let (_, parallel) = build(&dir, &source, 4);
    let (printed, wave) = simulate(&serial);
    assert!(printed.contains("1 passed"), "{printed}");
    assert!(printed.contains("is 40"), "{printed}");
    let (parallel_printed, parallel_wave) = simulate(&parallel);
    assert_eq!(parallel_printed, printed);
    assert!(wave.contains("$enddefinitions"));
    assert!(parallel_wave == wave, "the waveforms differ");
    let _ = std::fs::remove_dir_all(&dir);
}

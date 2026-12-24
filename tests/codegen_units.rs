//! Parallel code generation (`--codegen-units`, `split`) must not change a
//! test executable's behavior: the same design compiled as one unit and as
//! several runs to the same output.

#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};

/// Clocked entities that differ in width and in what they compute, so no two
/// share code and the optimized module keeps several functions to divide.
fn design(entities: usize) -> String {
    let mut source = String::from("module units;\nuse std::bits::unsigned;\n");
    let width = |k: usize| 8 + k % 25;
    for k in 0..entities {
        let (w, last, seed, step) = (width(k), width(k) - 1, k % 200, k % 100 + 1);
        source += &format!(
            "entity Mix{k} {{ clk: Logic in, a: unsigned<{w}> in, q: unsigned<{w}> out }}
impl Mix{k} {{
    let s: unsigned<{w}> = {seed};
    let t: unsigned<{w}> = 0;
    process {{ if clk.rising() {{
        if s > a {{ s = s * 3 + a; t = t + s / 3; }} else {{ s = s + {step}; t = t - a; }}
        for i in 0..{last} {{ if a[i] == '1' {{ t[i] = s[i]; }} }}
    }} }}
    q = s + t;
}}
"
        );
    }
    source += "#[test]\nentity Units {}\nimpl Units {\n    let clk: Logic = '0';\n";
    for k in 0..entities {
        source += &format!(
            "    let a{k}: unsigned<{}> = {};\n    let m{k}: Mix{k} = {{ .clk = clk, .a = a{k} }};\n",
            width(k),
            k % 7 + 1
        );
    }
    source += "    process {\n        for i in 0..20 { await 1ns; clk = not clk; }\n";
    for k in 0..entities {
        source += &format!("        print!(\"{k} {{}}\", m{k}.q);\n");
    }
    source + "    }\n}\n"
}

fn build(dir: &std::path::Path, source: &str, units: usize) -> (Compilation, std::path::PathBuf) {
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

fn run(binary: &std::path::Path) -> String {
    let output = std::process::Command::new(binary).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn parallel_codegen_splits_and_matches_serial() {
    let dir = std::env::temp_dir().join(format!("siox_codegen_units_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source = design(30);

    let (compilation, serial) = build(&dir, &source, 1);
    // The design is large enough to divide: four units give several objects.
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
    assert!(parts.len() > 1, "expected a split, got {parts:?}");
    // One unit never splits.
    let whole = dir.join("whole");
    std::fs::create_dir_all(&whole).unwrap();
    let one = siox::llvm::emit_link_objects(
        compilation.design.as_ref().unwrap(),
        &compilation.sources,
        &whole,
        false,
        1,
    )
    .unwrap();
    assert_eq!(one.len(), 1);

    let (_, parallel) = build(&dir, &source, 4);
    let expected = run(&serial);
    assert!(expected.contains("1 passed"), "{expected}");
    assert_eq!(run(&parallel), expected);
    let _ = std::fs::remove_dir_all(&dir);
}

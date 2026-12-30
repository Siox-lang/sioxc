//! Vector families are opt-in (owner ruling 2026-12-21): a struct over an
//! array is an ordinary struct holding the array as `.0`, generic or not; it
//! is a packed vector family — `Word<8>` widths, bit operators, indexing and
//! `::length` on the value — only when declared `#[vector]`, as std's
//! `unsigned`/`signed` are.
#![cfg(feature = "llvm")]

use std::process::{Command, Output};

/// Build `source` as a test executable; run it when the build succeeds.
fn build(name: &str, source: &str) -> (Output, Option<Output>) {
    let dir = std::env::temp_dir().join(format!("siox_vec_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let binary = dir.join(format!("{name}.bin"));
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .arg(&file)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    let run = build
        .status
        .success()
        .then(|| Command::new(&binary).output().unwrap());
    (build, run)
}

/// The test binary's stdout, after asserting the build and every test pass.
fn run(name: &str, source: &str) -> String {
    let (build, run) = build(name, source);
    let run = run.unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(&build.stderr)));
    let stdout = String::from_utf8_lossy(&run.stdout).into_owned();
    assert!(
        run.status.success(),
        "stdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    stdout
}

/// The build's stderr, after asserting it failed.
fn rejected(name: &str, source: &str) -> String {
    let (build, run) = build(name, source);
    let stderr = String::from_utf8_lossy(&build.stderr).into_owned();
    assert!(run.is_none(), "expected a compile error:\n{stderr}");
    stderr
}

#[test]
fn a_struct_over_an_array_is_an_ordinary_struct() {
    let out = run(
        "plain",
        r#"module plain;
use std::bits::unsigned;
pub struct P([unsigned<8>; 2]);
pub struct Pair<T>([T; 2]);
entity Src { y: unsigned<8> out, z: unsigned<8> out, w: unsigned<8> out }
impl Src {
    let p: P = P([2, 3]);
    let q: Pair<unsigned<8>> = Pair([4, 5]);
    y = p.0[1];
    z = p.0[0] + q.0[1];
    w = q.0[0];
}
#[test]
entity Tb {}
impl Tb {
    let dut: Src = {};
    let p: P = P([7, 9]);
    let q: Pair<integer> = Pair([-4, 70000]);
    process {
        await 1ns;
        print!("hw={} {} {}", dut.y, dut.z, dut.w);
        print!("tb={} {} {} {}", p.0[0], p.0[1], q.0[0], q.0[1]);
        p = P([11, 12]);
        await 1ns;
        print!("tb2={} {}", p.0[0], p.0[1]);
    }
}
"#,
    );
    assert!(out.contains("hw=3 7 4"), "{out}");
    assert!(out.contains("tb=7 9 -4 70000"), "{out}");
    assert!(out.contains("tb2=11 12"), "{out}");
}

#[test]
fn a_user_vector_family_has_widths_bit_operators_indexing_and_length() {
    let out = run(
        "family",
        r#"module family;
#[vector]
struct Flags([Bit]);
#[vector]
pub struct Word([Logic]);
entity Mask { a: Flags<4> in, b: Flags<4> in, y: Flags<4> out, top: Bit out }
impl Mask {
    y = a and not b;
    top = a[3];
}
#[test]
entity Tb {}
impl Tb {
    let a: Flags<4> = "1100";
    let b: Flags<4> = "1010";
    let y: Flags<4>;
    let top: Bit;
    let dut: Mask = { .a = a, .b = b, .y = y, .top = top };
    let w: Word<7..0> = 200;
    process {
        await 1ns;
        assert!(y == "0100", "a and not b");
        assert!(top == '1', "indexing");
        assert!(a::length == 4 and w::length == 8, "::length");
        assert!(w::high == 7, "range");
        assert!(w == 200, "literal");
        let x: Word<3..0> = "1010";
        let z: Word<8> = Word<8>(x);
        assert!(x[1] == '1' and x[0] == '0', "indexing a local");
        assert!(z::length == 8 and z[3] == '1' and z[1] == '1' and z[0] == '0', "constructor");
        print!("y={} w={} x={} z={}", y, w, x, z);
    }
}
"#,
    );
    assert!(out.contains("y=0100"), "{out}");
}

#[test]
fn std_families_are_unchanged() {
    let out = run(
        "std_words",
        r#"module std_words;
use std::bits::{unsigned, signed};
use std::fixed::ufixed;
use std::float::float;
#[test]
entity Tb {}
impl Tb {
    let u: unsigned<8> = 250;
    let s: signed<8> = -3;
    let f: ufixed<8, 4> = ufixed<8, 4>(2.5);
    let r: float<32, 23> = float<32, 23>(1.5);
    process {
        await 1ns;
        let v: unsigned<8> = u + unsigned<8>(10);
        assert!(v == 4, "wraps");
        assert!(s < signed<8>(0), "signed compare");
        assert!(u::length == 8 and f::high == 3 and r::length == 32, "shapes");
        print!("v={} s={} f={} r={}", v, s, real(f), real(r));
    }
}
"#,
    );
    assert!(out.contains("v=4 s=-3 f=2.5 r=1.5"), "{out}");
}

#[test]
fn family_syntax_without_vector_is_an_error_with_a_fix() {
    for (name, source) in [
        (
            "missing_type",
            "module missing_type;\npub struct Word([Logic]);\nfn f(x: Word<8>) -> Bit { return '0'; }\n",
        ),
        (
            "missing_range",
            "module missing_range;\nstruct Word([Logic]);\nfn f(x: Word<7..0>) -> Bit { return '0'; }\n",
        ),
        (
            "missing_call",
            "module missing_call;\nstruct Word([Logic]);\n#[test]\nentity Tb {}\nimpl Tb {\n    process { let x: [Logic; 4] = Word<4>(\"1010\").0; }\n}\n",
        ),
    ] {
        let stderr = rejected(name, source);
        assert!(stderr.contains("error[E-P043]"), "{name}: {stderr}");
        assert!(stderr.contains("needs `#[vector]`"), "{name}: {stderr}");
    }
}

#[test]
fn the_missing_vector_fix_is_machine_applicable() {
    use siox::diag::{Applicability, DiagnosticSink, FileId};
    let source = "module m;\npub enum Logic { Low, High }\nenum Bit { Low, High }\n\
                  pub struct Word([Logic]);\nstruct Other([Bit]);\n\
                  fn f(x: Word<8>, y: Other<2>) -> Bit { return Bit::Low; }\n";
    let mut sink = DiagnosticSink::new();
    let mut modules = vec![siox::syntax::parse_module(FileId(0), source, &mut sink)];
    let _ = siox::resolve::resolve(&mut modules, &mut sink);
    let mut fixed = source.to_string();
    let mut edits: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|d| d.code == Some(siox::diag::codes::VECTOR_FAMILY))
        .flat_map(|d| {
            assert_eq!(d.suggestions.len(), 1, "{d:?}");
            assert_eq!(
                d.suggestions[0].applicability,
                Applicability::MachineApplicable
            );
            d.suggestions[0].edits.clone()
        })
        .collect();
    assert_eq!(edits.len(), 2, "{:?}", sink.diagnostics());
    edits.sort_by_key(|edit| std::cmp::Reverse(edit.span.start));
    for edit in edits {
        fixed.replace_range(
            edit.span.start as usize..edit.span.end as usize,
            &edit.replacement,
        );
    }
    assert!(
        fixed.contains("#[vector] pub struct Word([Logic]);\n#[vector] struct Other([Bit]);"),
        "{fixed}"
    );
    let mut sink = DiagnosticSink::new();
    let mut modules = vec![siox::syntax::parse_module(FileId(0), &fixed, &mut sink)];
    let _ = siox::resolve::resolve(&mut modules, &mut sink);
    assert_eq!(sink.error_count(), 0, "{:?}", sink.diagnostics());
}

#[test]
fn vector_misuse_is_an_error() {
    for (name, source, expect) in [
        (
            "on_fn",
            "module on_fn;\n#[vector]\nfn f() -> integer { return 1; }\n",
            "error[E-P043]",
        ),
        (
            "on_record",
            "module on_record;\n#[vector]\nstruct R { a: Bit }\n",
            "error[E-P043]",
        ),
        (
            "on_scalar",
            "module on_scalar;\n#[vector]\nstruct Meter(real);\n",
            "error[E-P043]",
        ),
        (
            "with_value",
            "module with_value;\n#[vector = 1]\nstruct W([Bit]);\n",
            "error[E-P043]",
        ),
        (
            "non_enum_elements",
            "module non_enum_elements;\nuse std::bits::unsigned;\n#[vector]\nstruct P([unsigned<8>; 2]);\n",
            "elements must be an enum",
        ),
        (
            "type_parameter",
            "module type_parameter;\n#[vector]\nstruct V<T>([T; 4]);\n",
            "elements must be an enum",
        ),
    ] {
        let stderr = rejected(name, source);
        assert!(stderr.contains(expect), "{name}: {stderr}");
    }
}

#[test]
fn the_pretty_printer_round_trips_vector() {
    use siox::diag::{DiagnosticSink, FileId};
    let source = "module m;\n#[vector]\npub struct Word([Logic]);\npub struct P([Logic; 2]);\n\
                  fn f(x: Word<8>) -> Word<8> { return Word<8>(x); }\n";
    let mut sink = DiagnosticSink::new();
    let module = siox::syntax::parse_module(FileId(0), source, &mut sink);
    assert_eq!(sink.error_count(), 0, "{:?}", sink.diagnostics());
    let printed = siox::syntax::pretty::print_module(&module);
    assert!(
        printed.contains("#[vector]\npub struct Word([Logic]);"),
        "{printed}"
    );
    assert!(printed.contains("pub struct P([Logic; 2]);"), "{printed}");
    assert!(printed.contains("Word<8>(x)"), "{printed}");
    let mut sink = DiagnosticSink::new();
    let again = siox::syntax::parse_module(FileId(0), &printed, &mut sink);
    assert_eq!(sink.error_count(), 0, "{:?}", sink.diagnostics());
    assert_eq!(siox::syntax::pretty::print_module(&again), printed);
}

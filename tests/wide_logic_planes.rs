//! Logic operators on vectors wide enough that their metavalue companions are
//! built on whole bit planes rather than one element at a time.
//!
//! Each element of an 81-element operand pair is one of the 81 pairs of
//! `std_logic` values. The answer element by element comes from the same
//! operators on nine 9-element vectors, which are narrow enough to be built
//! one element at a time: the two constructions must agree on every cell of
//! every table. Arithmetic is all-or-nothing on an unknown anywhere in its
//! operands, including one far from the low word, and treats `'L'`/`'H'` as
//! definite.

#[cfg(feature = "llvm")]
fn run(name: &str, source: &str) -> String {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let dir = std::env::temp_dir().join(format!("siox_wide_planes_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    String::from_utf8_lossy(&output.stdout).replace('\'', "")
}

/// The value printed after `|tag `.
#[cfg(feature = "llvm")]
fn field<'a>(report: &'a str, tag: &str) -> &'a str {
    let start = report
        .find(&format!("|{tag} "))
        .unwrap_or_else(|| panic!("no |{tag} in {report}"))
        + tag.len()
        + 2;
    let rest = &report[start..];
    let end = rest.find(['|', '\n']).unwrap_or(rest.len());
    rest[..end].trim_end()
}

#[cfg(feature = "llvm")]
#[test]
fn wide_logic_operators_match_every_table_cell() {
    const VALUES: &str = "UX01ZWLH-";
    let rotated = |k: usize| format!("{}{}", &VALUES[k..], &VALUES[..k]);
    let wide_a = VALUES.repeat(9);
    let wide_b = (0..9).map(rotated).collect::<String>();
    let ops = ["and", "or", "xor", "nand", "nor", "xnor"];
    // Every element, leftmost first, as the literal spells them.
    let elements = |name: &str, width: usize| {
        let holes = "{}".repeat(width);
        let args = (0..width)
            .rev()
            .map(|i| format!("{name}[{i}]"))
            .collect::<Vec<_>>()
            .join(", ");
        (holes, args)
    };

    let ports = ops
        .iter()
        .map(|op| format!("{op}_o: unsigned<81> out"))
        .collect::<Vec<_>>()
        .join(", ");
    let drivers = ops
        .iter()
        .map(|op| format!("{op}_o = a {op} b;"))
        .collect::<String>();
    let narrow_b = (0..9)
        .map(|k| format!("let b{k}: unsigned<9> = \"{}\";", rotated(k)))
        .collect::<String>();
    let mut prints = String::new();
    for op in ops {
        let (tb_holes, tb_args) = elements(&format!("t_{op}"), 81);
        let (hw_holes, hw_args) = elements(&format!("h_{op}"), 81);
        prints.push_str(&format!(
            "let t_{op}: unsigned<81> = a {op} b; let h_{op}: unsigned<81> = e.{op}_o; \
             print!(\"|tb_{op} {tb_holes}|hw_{op} {hw_holes}\", {tb_args}, {hw_args});"
        ));
        for k in 0..9 {
            let (holes, args) = elements(&format!("n_{op}_{k}"), 9);
            prints.push_str(&format!(
                "let n_{op}_{k}: unsigned<9> = a9 {op} b{k}; print!(\"|n_{op}_{k} {holes}\", {args});"
            ));
        }
    }
    let source = format!(
        r#"module g;
use std::bits::unsigned;
entity E {{ a: unsigned<81> in, b: unsigned<81> in, {ports} }}
impl E {{ {drivers} }}
#[test] entity T {{}}
impl T {{
    let a: unsigned<81> = "{wide_a}"; let b: unsigned<81> = "{wide_b}";
    let a9: unsigned<9> = "{VALUES}"; {narrow_b}
    let e: E = {{ .a = a, .b = b }};
    check: process {{ await 1ns; {prints} }}
}}
"#
    );
    let report = run("tables", &source);
    for op in ops {
        let expected = (0..9)
            .map(|k| field(&report, &format!("n_{op}_{k}")))
            .collect::<String>();
        assert_eq!(expected.len(), 81, "{op}: {report}");
        assert_eq!(
            field(&report, &format!("tb_{op}")),
            expected,
            "testbench {op}"
        );
        assert_eq!(
            field(&report, &format!("hw_{op}")),
            expected,
            "hardware {op}"
        );
    }
}

#[cfg(feature = "llvm")]
#[test]
fn wide_arithmetic_is_unknown_only_for_unknowns() {
    let zeros = "0".repeat(36);
    let report = run(
        "arith",
        &format!(
            r#"module g;
use std::bits::unsigned;
entity E {{ a: unsigned<40> in, w: unsigned<40> in, x: unsigned<40> out, y: unsigned<40> out }}
impl E {{ x = a + 1; y = w + 1; }}
#[test] entity T {{}}
impl T {{
    let a: unsigned<40> = "00X{zeros}1"; let w: unsigned<40> = "{zeros}H01L";
    let e: E = {{ .a = a, .w = w }};
    check: process {{
        let x: unsigned<40> = a + 1; let y: unsigned<40> = w + 1;
        await 1ns;
        let hx: unsigned<40> = e.x; let hy: unsigned<40> = e.y;
        print!("|x {{}} {{}}|y {{}} {{}}|", x[39], hx[39], y, hy);
    }}
}}
"#
        ),
    );
    // numeric_std: an 'X' anywhere makes the sum all 'X'; 'H'/'L' are 1/0.
    assert_eq!(field(&report, "x"), "X X", "{report}");
    assert_eq!(field(&report, "y"), "11 11", "{report}");
}

//! One constant, one meaning: the checker, elaboration, IR lowering and the
//! native executable must agree on a constant's value and on the width,
//! labels and direction it gives a type (compiler-foundations §3).

#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use siox::elab::ParamValue;
use siox::ir::{LayoutKind, LayoutRange};
use siox::types::Ty;

const SOURCE: &str = r#"module typed_constant_parity;

use std::bits::unsigned;

pub const A: unsigned<8> = 200;
pub const B: unsigned<8> = 100;
// The sum wraps at its receiver's width before the shift: 44 >> 1.
pub const HALF: unsigned<8> = (A + B) >> 1;
// Arithmetic on literals alone is exact: 400 >> 2.
pub const EXACT: unsigned<8> = (300 + 100) >> 2;
pub const MASK: unsigned<64> = 1 << 63;
pub const LOW: unsigned<4> = 0 - 1;
pub const BYTE: range = 7..0;
pub const COUNT: integer = 3;
fn twice(n: integer) -> integer { return n * 2; }
pub const LANES: integer = twice(COUNT);

entity Leaf { val: unsigned<8> out }
impl Leaf { val = 42; }

entity Lanes<N: integer> { lanes: [Bit; N] out }
impl<N: integer> Lanes<N> { for k in 0..(N - 1) { lanes[k] = '1'; } }

entity Top {
    half_val: unsigned<8> out,
    mask_val: unsigned<8> out,
    lanes: [Bit; LANES] out,
}
impl Top {
    if HALF == 22 {
        let half: Leaf = {};
        half_val = half.val;
    } else {
        half_val = 0;
    }
    if MASK > 0 {
        let mask: Leaf = {};
        mask_val = mask.val;
    } else {
        mask_val = 0;
    }
    let wide: Lanes<LANES> = { .lanes = lanes };
}

#[test] entity Probe {}
impl Probe {
    let half_val: unsigned<8>;
    let mask_val: unsigned<8>;
    let lanes: [Bit; LANES];
    let top: Top = { .half_val = half_val, .mask_val = mask_val, .lanes = lanes };
    let half: unsigned<8> = HALF;
    let exact: unsigned<8> = EXACT;
    let mask: unsigned<64> = MASK;
    let low: unsigned<4> = LOW;
    let counted: [Bit; COUNT];
    let packed: unsigned<COUNT>;
    let ranged: [Logic; BYTE];
    process {
        await 1ns;
        assert!(half_val == 42 and mask_val == 42);
        assert!(half == 22 and exact == 100 and low == 15);
        assert!(mask == 0x8000_0000_0000_0000);
        assert!(HALF == 22 and EXACT == 100 and LOW == 15);
        assert!(lanes::length == 6 and lanes[0] == '1');
        assert!(counted::left == 0 and counted::right == 2 and counted::ascending == true);
        assert!(packed::left == 2 and packed::right == 0 and packed::ascending == false);
        assert!(ranged::left == 7 and ranged::right == 0 and ranged::length == 8);
        print!("parity ok\n");
    }
}
"#;

fn compile(name: &str, source: &str, emit: Emit) -> (std::path::PathBuf, Compilation) {
    let dir = std::env::temp_dir().join(format!("siox_cst_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory(dir.join("input.siox"), source), emit)
            .with_output(dir.join("test.bin")),
    );
    (dir, compilation)
}

/// The checker's array shape: element count and lowest label.
fn checked_shape(ty: &Ty) -> Option<(u32, i64)> {
    match ty {
        Ty::Array { len, low, .. } => Some((*len, *low)),
        _ => None,
    }
}

/// The IR's written labels for one storage layout.
fn layout_range(kind: &LayoutKind) -> Option<LayoutRange> {
    match kind {
        LayoutKind::Packed { range, .. } | LayoutKind::Array { range, .. } => *range,
        _ => None,
    }
}

#[test]
fn checker_elaboration_and_native_agree_on_typed_constants() {
    let (dir, compilation) = compile("parity", SOURCE, Emit::TestExecutable);
    assert!(
        compilation.succeeded(),
        "{}\n{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );

    // Elaboration took the branches the values select, and bound the
    // generic width from the source-pure function.
    let hierarchy = compilation.hierarchy.as_ref().unwrap();
    let top = hierarchy
        .instances
        .iter()
        .find(|instance| instance.entity == "Top")
        .expect("Top instance");
    let children: Vec<&str> = top
        .children
        .iter()
        .map(|child| hierarchy.instances[child.0 as usize].name.as_str())
        .collect();
    assert!(children.contains(&"half"), "{children:?}");
    assert!(children.contains(&"mask"), "{children:?}");
    let wide = hierarchy
        .instances
        .iter()
        .find(|instance| instance.entity == "Lanes")
        .expect("Lanes instance");
    assert!(
        wide.params
            .iter()
            .any(|(name, value)| name == "N" && *value == ParamValue::Int(6)),
        "{:?}",
        wide.params
    );

    // The checker's type and the IR's layout of each testbench value:
    // count, lowest label, and written left/right.
    let design = compilation.design.as_ref().unwrap();
    for (name, len, low, left, right) in [
        ("half", 8, 0, 7, 0),
        ("mask", 64, 0, 63, 0),
        ("low", 4, 0, 3, 0),
        ("lanes", 6, 0, 0, 5),
        ("counted", 3, 0, 0, 2),
        ("packed", 3, 0, 2, 0),
        ("ranged", 8, 0, 7, 0),
    ] {
        let storage = design
            .process_ir
            .storages
            .iter()
            .find(|storage| storage.name == name)
            .unwrap_or_else(|| panic!("storage {name}"));
        let checked = storage.ty.as_ref().and_then(checked_shape);
        assert_eq!(checked, Some((len, low)), "checker shape of {name}");
        let range = storage
            .layout
            .as_ref()
            .and_then(|layout| layout_range(&layout.kind));
        assert_eq!(
            range,
            Some(LayoutRange { left, right }),
            "IR labels of {name}"
        );
    }

    // The hardware side: the generated leaves exist with their widths, and
    // the generic array has one element per label of the folded count.
    let signals: Vec<(&str, u32)> = design
        .signals
        .iter()
        .map(|signal| (signal.path.as_str(), signal.width))
        .collect();
    for path in ["Probe.top.half.val", "Probe.top.mask.val"] {
        assert!(signals.contains(&(path, 8)), "{path}: {signals:?}");
    }
    let lanes: Vec<&str> = signals
        .iter()
        .filter_map(|(path, _)| path.strip_prefix("Probe.top.wide.lanes"))
        .collect();
    assert_eq!(lanes, [""], "one register");
    assert!(
        signals.contains(&("Probe.top.wide.lanes", 6)),
        "{signals:?}"
    );

    let output = std::process::Command::new(dir.join("test.bin"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("parity ok"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_constant_that_cannot_be_computed_is_reported_once_at_its_value() {
    let source = r#"module typed_constant_unfolded;

extern "C" { fn endpoint() -> integer; }
pub const EDGE: integer = endpoint();

#[test] entity Probe {}
impl Probe {
    let lanes: [Bit; EDGE];
    process { await 1ns; }
}
"#;
    let (dir, compilation) = compile("unfolded", source, Emit::Metadata);
    let reports: Vec<_> = compilation
        .diagnostics
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.code == Some("E-P021"))
        .collect();
    assert_eq!(reports.len(), 1, "{}", compilation.render_diagnostics());
    assert!(!compilation.succeeded());
    let _ = std::fs::remove_dir_all(dir);
}

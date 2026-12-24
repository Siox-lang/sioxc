//! Nested metavalue operands must be shared rather than deep-copied once per
//! element.
//!
//! `logical_meta` and `any_unknown` each read an operand once per element, so an
//! inlined operand was copied `width` times at every nesting level and the IR
//! grew as `width^depth`. `(a or b) - (a and b)` over 16 elements reached about
//! four million characters of dumped IR, and the nvc metavalue differential
//! sweep OOM-killed the compiler under a 14 GiB cap.
//!
//! This lives here rather than in `ir`'s unit tests because the per-element
//! logic tables come from elaborated `std` source, which the in-module lowering
//! helper does not load.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use siox::ir::{Design, Expr, ProcessValueKind};

fn lower_nested(width: usize) -> Design {
    let pad = "0".repeat(width - 8);
    let source = format!(
        "module m;\n\
         use std::bits::unsigned;\n\
         entity E {{ y: unsigned<{width}> out, }}\n\
         impl E {{\n\
         let a: unsigned<{width}> = \"{pad}0000X100\";\n\
         let b: unsigned<{width}> = \"{pad}000U0101\";\n\
         y = (a or b) - (a and b);\n\
         }}\n"
    );
    let compilation =
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
            SourceInput::memory("/virtual/nested.siox", &source),
            Emit::Ir,
        ));
    assert!(
        compilation.succeeded(),
        "lowering {width}-element nested metavalues failed:\n{}",
        compilation.render_diagnostics()
    );
    compilation.design.expect("digital IR")
}

/// Measure the actual canonical representation, not a derived sensitivity
/// list. A duplicated operand contributes new nodes; sharing its ID does not.
fn nodes(design: &Design) -> usize {
    design.process_ir.values.len()
}

/// Asserted as a shape rather than a golden size, so it survives ordinary
/// changes to the lowering: doubling the element count must not much more than
/// double the IR. It was 4x (quadratic) before the operands were hoisted and is
/// 2x (linear) after, so the 3x bound is what fails if an operand is copied
/// again. A companion whose bits are grouped is tested for unknowns a group at
/// a time, not once per element, and a table over the groups reads each plane
/// of an operand as one shared value: neither needs a signal of its own.
#[test]
fn nested_metavalue_operands_are_shared_not_duplicated() {
    let narrow = lower_nested(8);
    let wide = lower_nested(16);

    let result = (narrow.signals.iter()).position(|signal| signal.path.ends_with(".y"));
    assert!(
        result.is_some_and(|result| narrow.meta_of.contains_key(&(result as u32))),
        "the result has no companion, so no metavalue operand was lowered"
    );

    let (n, w) = (nodes(&narrow), nodes(&wide));
    assert!(
        w < n * 3,
        "doubling the element count more than tripled the IR ({n} -> {w} arena nodes): \
         a nested metavalue operand is being copied per element again"
    );
}

/// Several drivers of an array of `Logic` fold element by element through
/// std's `Resolve` table, which stays a lookup; a bitwise expression's
/// tables, and a vector's `Resolve` over its groups, become gates and leave
/// none.
#[test]
fn std_logic_tables_finish_as_interned_lookups() {
    assert!(lower_nested(8).lookup_tables.is_empty());
    assert!(lower_resolved(8).lookup_tables.is_empty());
    let source = "module m;\n\
                  entity E { a: [Logic; 4] in, b: [Logic; 4] in, y: [Logic; 4] out }\n\
                  impl E { y = a; y = b; }\n";
    let compilation =
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
            SourceInput::memory("/virtual/resolved_array.siox", source),
            Emit::Ir,
        ));
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let design = compilation.design.expect("digital IR");
    assert!(
        !design.lookup_tables.is_empty(),
        "std-derived logic tables were not interned in the finished design"
    );

    let ir = design.to_ir_string();
    assert!(
        ir.lines().any(|line| line.starts_with("lookup#")),
        "the normalized IR did not define its shared lookup tables:\n{ir}"
    );
    assert!(
        design
            .drivers
            .iter()
            .all(|driver| matches!(driver.expr, Expr::Canonical { .. })),
        "derived writes must retain canonical value IDs"
    );
    assert!(
        design
            .process_ir
            .values
            .iter()
            .any(|value| matches!(value.kind, ProcessValueKind::TableLookup { .. })),
        "the canonical value arena did not reference a shared lookup:\n{ir}"
    );
}

/// The same bound must hold when several drivers fold through `Resolve`.
///
/// Resolution folding ran its own per-element unroll, and its helpers hold
/// only `&self`, so they could not hoist and each contribution's value and
/// discriminant plane was deep-copied once per element. Two parallel drivers on
/// a resolved vector therefore grew as `width^2` and exhausted a 6 GiB compiler
/// scope at eight elements, while one driver on the same expression stayed
/// linear. It resolves every element at once now.
fn lower_resolved(width: usize) -> Design {
    let pad = "0".repeat(width - 8);
    let source = format!(
        "module m;\n\
         use std::bits::unsigned;\n\
         entity E {{ y: unsigned<{width}> out }}\n\
         impl E {{\n\
         let a: unsigned<{width}> = \"{pad}0000X100\";\n\
         let b: unsigned<{width}> = \"{pad}000U0101\";\n\
         y = (a or b) - (a and b);\n\
         y = (a and b) - (a or b);\n\
         }}\n"
    );
    let compilation =
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
            SourceInput::memory("/virtual/resolved.siox", &source),
            Emit::Ir,
        ));
    assert!(
        compilation.succeeded(),
        "lowering {width}-element resolved drivers failed:\n{}",
        compilation.render_diagnostics()
    );
    compilation.design.expect("digital IR")
}

/// The contributions resolve through one table over their groups, each read
/// as a shared value, so the IR stays linear in the element count.
#[test]
fn resolved_multi_driver_contributions_are_shared_not_duplicated() {
    let narrow = lower_resolved(8);
    let wide = lower_resolved(16);

    let (n, w) = (nodes(&narrow), nodes(&wide));
    assert!(
        w < n * 3,
        "doubling the element count more than tripled the IR ({n} -> {w} arena nodes): \
         a resolved driver contribution is being copied per element again"
    );
}

/// `terms` additions of one 16-element input that can carry a metavalue
/// (its parent drives it from one), in one driver: `y = (a + 1) + (a + 2) + ...`.
fn lower_repeated(terms: usize) -> Design {
    let sum = (1..=terms)
        .map(|term| format!("(a + {term})"))
        .collect::<Vec<_>>()
        .join(" + ");
    let source = format!(
        "module m;\n\
         use std::bits::unsigned;\n\
         entity E {{ a: unsigned<16> in, y: unsigned<16> out, }}\n\
         impl E {{ y = {sum}; }}\n\
         entity Top {{ y: unsigned<16> out, }}\n\
         impl Top {{\n\
         let src: unsigned<16> = \"00000000X1000000\";\n\
         let e: E = {{ .a = src, .y = y }};\n\
         }}\n"
    );
    let compilation =
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
            SourceInput::memory("/virtual/repeated.siox", &source),
            Emit::Ir,
        ));
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    compilation.design.expect("digital IR")
}

/// An arithmetic result is all-unknown when an operand has an unknown
/// element, tested element by element. One driver builds that test once per
/// operand read: each further `a + n` added a copy of `a`'s 16-element test,
/// which made procedure-heavy designs compile for seconds longer. Asserted
/// as growth per term (789 nodes with the copy, 531 without: the rest is the
/// addition and its own result plane), not a golden size.
#[test]
fn an_operand_unknown_test_is_built_once_per_driver() {
    let (few, many) = (nodes(&lower_repeated(2)), nodes(&lower_repeated(8)));
    let per_term = (many - few) / 6;
    assert!(
        per_term < 650,
        "each further use of the operand added {per_term} arena nodes ({few} -> {many}): \
         its element-wise unknown test is being rebuilt per operation"
    );
}

/// A signed shift by a constant fills with the sign through std's `Shr`, a
/// chain of `sign or (sign << k)` over the codes. Where the operand can carry
/// a metavalue, each step's planes were bound to a temporary signal of their
/// own: 34 for these two shifts of eight elements, 50 of 32. A table over the
/// groups reads them where the arena holds them, and the IR is smaller too.
#[test]
fn a_signed_shift_by_a_constant_makes_no_temporary_signal() {
    for width in [8, 32] {
        let pad = "0".repeat(width - 8);
        let source = format!(
            "module m;\n\
             use std::bits::signed;\n\
             entity E {{ a: signed<{width}> in, y: signed<{width}> out, z: signed<{width}> out }}\n\
             impl E {{ y = a >> 1; z = (a >> 3) and a; }}\n\
             entity Top {{ y: signed<{width}> out, z: signed<{width}> out }}\n\
             impl Top {{\n\
             let src: signed<{width}> = \"{pad}X1000001\";\n\
             let e: E = {{ .a = src, .y = y, .z = z }};\n\
             }}\n"
        );
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory("/virtual/signed_shift.siox", &source),
                Emit::Ir,
            ),
        );
        assert!(
            compilation.succeeded(),
            "{}",
            compilation.render_diagnostics()
        );
        let design = compilation.design.expect("digital IR");
        assert!(
            design.meta_of.len() > 1,
            "nothing can carry a metavalue, so nothing tests the shift's companion"
        );
        assert!(
            design.metavalue_temps.is_empty(),
            "a signed<{width}> shift by a constant made {} temporary signals",
            design.metavalue_temps.len()
        );
    }
}

/// A comparison of a computed operand (`(a or b) == "0101"`) and an element
/// of a computed vector (`(a xor b)[1]`) test the codes propagation builds
/// for that operand, after the comparison in the arena. They were driven
/// into a temporary signal for the comparison to read; reconstruction takes
/// them up before it now.
#[test]
fn a_comparison_of_a_computed_operand_makes_no_temporary_signal() {
    let source = "module m;\n\
                  use std::bits::unsigned;\n\
                  entity E { a: unsigned<4> in, b: unsigned<4> in, eq: Bit out, ne: Bit out, \
                  el: Logic out }\n\
                  impl E {\n\
                  eq = if (a or b) == \"0101\" { '1' } else { '0' };\n\
                  ne = if (a and b) != a { '1' } else { '0' };\n\
                  el = (a xor b)[1];\n\
                  }\n\
                  entity Top { eq: Bit out, ne: Bit out, el: Logic out }\n\
                  impl Top {\n\
                  let a: unsigned<4> = \"01X1\";\n\
                  let b: unsigned<4> = \"0001\";\n\
                  let e: E = { .a = a, .b = b, .eq = eq, .ne = ne, .el = el };\n\
                  }\n";
    let compilation =
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
            SourceInput::memory("/virtual/computed_compare.siox", source),
            Emit::Ir,
        ));
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let design = compilation.design.expect("digital IR");
    assert!(
        design.metavalue_temps.is_empty(),
        "comparisons of computed operands made {} temporary signals",
        design.metavalue_temps.len()
    );
}

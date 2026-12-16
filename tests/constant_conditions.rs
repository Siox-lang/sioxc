//! An `if` on a compile-time constant in an inlined operator body builds only
//! the branch it takes.
//!
//! `signed`'s `>>` widens its sign fill with `if self::length > k { sign =
//! sign or (sign << k); }` for `k` up to 2048. Both arms of each such `if` were
//! lowered and selected between, so every shift of any width built
//! 4103-element vectors. Test builds lower those per element: one `signed<8>`
//! `a >> b` became 116k LLVM instructions, and `tests/operator_literals.rs`'s
//! `signed<65>` shifts took 42 s and 4.5 GB to compile.
//!
//! This lives here rather than in `ir`'s unit tests because the operator comes
//! from elaborated `std` source, which the in-module lowering helper does not
//! load.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

/// The widest value in the lowered IR of `y = a >> b` over `signed<width>`.
fn widest_shift_value(width: u32) -> u32 {
    let source = format!(
        "module m;\n\
         use std::bits::signed;\n\
         entity E {{ a: signed<{width}> in, b: signed<{width}> in, y: signed<{width}> out }}\n\
         impl E {{ y = a >> b; }}\n"
    );
    let compilation =
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
            SourceInput::memory("/virtual/shift.siox", &source),
            Emit::Ir,
        ));
    assert!(
        compilation.succeeded(),
        "lowering a signed<{width}> shift failed:\n{}",
        compilation.render_diagnostics()
    );
    let design = compilation.design.expect("digital IR");
    design
        .process_ir
        .values
        .iter()
        .filter_map(|value| value.bit_width)
        .max()
        .expect("the shift lowered to values")
}

/// The sign fill doubles only up to the operand's width, `width + 2^k - 1`
/// bits for the first `2^k >= width`: under four times it, where the untaken
/// doublings built 4103 bits for every width.
#[test]
fn signed_shift_builds_only_the_doublings_its_width_takes() {
    for width in [8, 65] {
        let widest = widest_shift_value(width);
        assert!(
            widest < 4 * width,
            "a signed<{width}> shift built a {widest}-bit value: \
             a constant `if self::length > k` lowered both of its branches"
        );
    }
}

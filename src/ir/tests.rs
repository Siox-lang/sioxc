//! Tests for frontend lowering and the public IR contract.

use super::*;
use crate::diag::FileId;

/// A minimal `ClockLike` impl so self-contained test sources can use the
/// `clk.rising()` edge methods (std provides these for real designs).
const CLK_PRELUDE: &str = "\n\
        use core::primitive::Bool;\n\
        enum Bit { '0', '1' }\n\
        enum ULogic { 'U' = 4, 'X' = 3, '0' = 0, '1' = 1, 'Z' = 2, 'W' = 5, 'L' = 6, 'H' = 7, '-' = 8 }\n\
        enum Logic(ULogic);\n\
        impl LogicEncoding for Bit { fn to_bool() -> Bool { return self == '1'; } fn is_binary() -> Bool { return true; } fn is_high_impedance() -> Bool { return false; } fn to_x01() -> Bit { return self; } }\n\
        impl LogicEncoding for Logic { fn to_bool() -> Bool { return self == '1' or self == 'H'; } fn is_binary() -> Bool { return self == '0' or self == '1'; } fn is_high_impedance() -> Bool { return self == 'Z'; } fn to_x01() -> Logic { if self == '0' or self == 'L' { return '0'; } if self == '1' or self == 'H' { return '1'; } return 'X'; } }\n\
        impl Boolean for Bit { fn as_bool() -> Bool { return true; } }\n\
        impl Boolean for Bool { fn as_bool() -> Bool { return self; } }\n\
        impl And<Bool, Bool> for Bool { fn and(rhs: Bool) -> Bool { if self { return rhs; } return false; } }\n\
        impl Or<Bool, Bool> for Bool { fn or(rhs: Bool) -> Bool { if self { return true; } return rhs; } }\n\
        impl Not<Bool> for Bool { fn not() -> Bool { if self { return false; } return true; } }\n\
        trait ClockLike { fn rising() -> Bool; fn falling() -> Bool; fn edge() -> Bool; }\n\
        impl ClockLike for Bit { fn rising() -> Bool { return self::event and self::old == '0' and self == '1'; } fn falling() -> Bool { return self::event and self::old == '1' and self == '0'; } fn edge() -> Bool { return self::event; } }\n";

/// The code `design` stores for the variant `symbol` of `name`. Codes are the
/// compiler's choice, so a test looks one up.
fn code_of(design: &Design, name: &str, symbol: &str) -> u64 {
    let mut variants = design.enum_syms[name].iter();
    let variant = variants.find(|(_, variant)| *variant == symbol);
    *variant.expect("a variant of that name").0
}

/// A match naming every variant of its scrutinee is as complete as one
/// ending in `_`, so a signal every arm assigns is not a latch. Only the
/// wildcard half was implemented, so the natural spelling of an exhaustive
/// decode drew an inferred-latch warning whose suggested fix is a
/// redundant `_` arm.
/// An initializer is a signal's power-on value, folded at elaboration. One
/// that reads another signal cannot fold, and was dropped in silence: the
/// signal kept its type's default, so `let i: unsigned<8> = a + 1;` read 0
/// while `i = a + 1;` — a driver, and a different thing — read 201.
#[test]
fn a_non_constant_initializer_is_reported() {
    let count = |src: &str| {
        lower_diags(src)
            .into_iter()
            .filter(|d| d.contains("is not a constant"))
            .count()
    };
    assert_eq!(
        count(
            "module m;\nentity E { y: unsigned<8> out }\n\
                 impl E { let a: unsigned<8> = 200; let i: unsigned<8> = a + 1; y = i; }\n"
        ),
        1,
        "an initializer reading another signal"
    );
    // Driving it is the spelling that means "compute this", and is fine.
    assert_eq!(
        count(
            "module m;\nentity E { y: unsigned<8> out }\n\
                 impl E { let a: unsigned<8> = 200; let i: unsigned<8>; i = a + 1; y = i; }\n"
        ),
        0,
        "the driver spelling is not an initializer"
    );
    // Everything that can fold still seeds without complaint: a literal, a
    // module constant, an arithmetic fold, and a const-evaluable call.
    assert_eq!(
        count(
            "module m;\nconst K: unsigned<8> = 5;\n\
                 fn twice(n: unsigned<8>) -> unsigned<8> { return n * 2; }\n\
                 entity E { y: unsigned<8> out }\n\
                 impl E { let a: unsigned<8> = 200; let b: unsigned<8> = K;\n\
                 let c: unsigned<8> = 3 * 7; let d: unsigned<8> = twice(4);\n\
                 y = a + b + c + d; }\n"
        ),
        0,
        "literals, constants, folds and const calls all seed"
    );

    // The aggregate sites seed inits the same way and dropped a
    // non-constant the same way — and there, no undriven lint reaches a
    // struct leaf or an array element, so nothing was reported at all.
    assert_eq!(
        count(
            "module m;\nstruct P { x: unsigned<8>, y: unsigned<8> }\n\
                 entity E { src: unsigned<8> in, y: unsigned<8> out }\n\
                 impl E { let p: P = { .x = 7, .y = src + 1 }; y = p.y; }\n"
        ),
        1,
        "a struct-field initializer reading a signal"
    );
    assert_eq!(
        count(
            "module m;\nentity E { src: unsigned<8> in, y: unsigned<8> out }\n\
                 impl E { let arr: [unsigned<8>; 2] = [9, src + 2]; y = arr[1]; }\n"
        ),
        1,
        "an array-element initializer reading a signal"
    );
    // Constant aggregates keep seeding.
    assert_eq!(
        count(
            "module m;\nconst K: unsigned<8> = 5;\n\
                 struct P { x: unsigned<8>, y: unsigned<8> }\n\
                 entity E { y: unsigned<8> out }\n\
                 impl E { let p: P = { .x = K + 2, .y = 3 };\n\
                 let arr: [unsigned<8>; 2] = [1, 3 * 4]; y = p.x + arr[1]; }\n"
        ),
        0,
        "a constant struct literal and array literal still seed"
    );
}

#[test]
/// An exhaustive match assigns on every path, so it must not be reported as
/// an inferred latch.
fn an_exhaustive_match_is_not_an_inferred_latch() {
    let latches = |src: &str| {
        lower_diags(src)
            .into_iter()
            .filter(|d| d.contains("inferred latch"))
            .count()
    };
    const ENUM: &str = "module m;\nenum State { Idle, Run }\n";

    // Every variant named, every arm assigning `a`.
    assert_eq!(
        latches(&format!(
            "{ENUM}entity E {{ s: State in, a: unsigned<8> out }}\n\
                 impl E {{ match s {{ State::Idle => a = 10, State::Run => a = 20, }} }}\n"
        )),
        0,
        "a match over every variant drives on every path"
    );

    // The same over a character-valued enum.
    assert_eq!(
        latches(
            "module m;\nentity E { b: Bit in, a: unsigned<8> out }\n\
                 impl E { match b { '0' => a = 10, '1' => a = 20, } }\n"
        ),
        0,
        "and over `Bit`, whose variants are character literals"
    );

    // A variant left out is a genuine latch.
    assert_eq!(
        latches(&format!(
            "{ENUM}entity E {{ s: State in, a: unsigned<8> out }}\n\
                 impl E {{ match s {{ State::Idle => a = 10, }} }}\n"
        )),
        1,
        "an unmatched variant still holds the previous value"
    );

    // Exhaustive, but one arm does not assign the signal.
    assert_eq!(
        latches(&format!(
            "{ENUM}entity E {{ s: State in, a: unsigned<8> out, k: unsigned<8> out }}\n\
                 impl E {{ a = 0; match s {{ State::Idle => k = 1, State::Run => a = 2, }} }}\n"
        )),
        1,
        "a signal only one arm assigns is a latch even when the match is complete"
    );
}

/// Lower `src` with the minimal library types the tests need.
/// Resolve a [`CLK_PRELUDE`] fixture: its `ULogic` is the default logic
/// type and its `unsigned`/`signed` the integer words, the roles std binds
/// with `attr lang` (reserved to `core`/`std`).
fn resolve_fixture(
    modules: &mut [crate::syntax::ast::Module],
    sink: &mut DiagnosticSink,
) -> crate::resolve::Resolved {
    let mut resolved = crate::resolve::resolve(modules, sink);
    let ulogic = resolved
        .defs()
        .iter()
        .position(|d| d.name == "ULogic" && d.kind == crate::resolve::DefKind::Enum);
    if let Some(index) = ulogic {
        resolved.bind_lang("default_logic", crate::resolve::DefId(index as u32));
    }
    for (name, role) in [("unsigned", "packed_word"), ("signed", "signed_word")] {
        let word = resolved
            .defs()
            .iter()
            .position(|d| d.name == name && d.kind == crate::resolve::DefKind::Struct);
        if let Some(index) = word {
            resolved.bind_lang(role, crate::resolve::DefId(index as u32));
        }
    }
    resolved
}

fn lower_src(src: &str) -> Design {
    // unsigned/signed are library types (attribute-marked vectors), not seeded.
    let src = format!("{src}\n#[vector] struct unsigned([Logic]);\n#[vector] struct signed([Logic]);\n{CLK_PRELUDE}");
    let src = src.as_str();
    let mut sink = DiagnosticSink::new();
    let module = crate::syntax::parse_module(FileId(0), src, &mut sink);
    assert_eq!(sink.error_count(), 0, "parse errors:\n{src}");
    let core = crate::syntax::parse_module(
        FileId(1),
        include_str!("../../core/primitive.siox"),
        &mut sink,
    );
    let modules = &mut [module, core];
    let resolved = resolve_fixture(modules, &mut sink);
    let typed = crate::types::check(modules, &resolved, &mut sink);
    let hier = crate::elab::elaborate(modules, &resolved, &typed, &mut sink);
    let mut design = lower(modules, &resolved, &typed, &hier, &mut sink);
    expand_fixture_expressions(&mut design);
    design
}

fn expand_fixture_expressions(design: &mut Design) {
    // These historical unit fixtures inspect normalized expression shapes.
    // Expand only in this test helper; compiler products retain arena IDs.
    let expand = |expression: &mut Expr| {
        if let Expr::Canonical { value, .. } = expression {
            *expression = super::derive::materialize_digital_expression(&design.process_ir, *value)
                .expect("normalized fixture expression");
        }
    };
    for driver in &mut design.drivers {
        for expression in driver
            .cond
            .iter_mut()
            .chain(std::iter::once(&mut driver.expr))
        {
            expand(expression);
        }
    }
    for block in &mut design.event_blocks {
        expand(&mut block.condition);
        for update in &mut block.updates {
            for expression in update
                .cond
                .iter_mut()
                .chain(std::iter::once(&mut update.expr))
            {
                expand(expression);
            }
        }
    }
}

/// What the design writes to the whole of `signal`, as an expression: the
/// driver of a wire (a connection, a resolution), or else the last whole write
/// of the first hardware process that writes it.
fn written(design: &Design, signal: SignalId) -> Option<Expr> {
    if let Some(driver) = (design.drivers.iter()).find(|driver| driver.target == signal) {
        return Some(driver.expr.clone());
    }
    let ir = &design.process_ir;
    ir.processes.iter().find_map(|process| {
        let mut last = None;
        for block in &process.blocks {
            for instruction in &block.instructions {
                let ProcessInstruction::Assign { target, value, .. } = instruction else {
                    continue;
                };
                if matches!(
                    &ir.values[target.0 as usize].kind,
                    ProcessValueKind::Signal { signals, state: ProcessSignalState::Current }
                        if signals.as_slice() == [signal]
                ) {
                    last = Some(*value);
                }
            }
        }
        // A struct of one field is that field.
        let value = match &ir.values[last?.0 as usize].kind {
            ProcessValueKind::Construct {
                fields,
                spread: None,
                ..
            } if fields.len() == 1 => fields[0].value?,
            _ => last?,
        };
        super::derive::materialize_digital_expression(ir, value).ok()
    })
}

/// The values `design`'s processes use ([`ProcessIr::reachable_values`]).
fn reachable_values(design: &Design) -> std::collections::HashSet<ProcessValueId> {
    design.process_ir.reachable_values()
}

/// Whether a wire's driver or a hardware process writes `signal`, alone or
/// in a group of signals written as one.
fn writes(design: &Design, signal: SignalId) -> bool {
    let ir = &design.process_ir;
    (design.drivers.iter()).any(|driver| driver.target == signal)
        || (ir.processes.iter())
            .flat_map(|process| &process.blocks)
            .flat_map(|block| &block.instructions)
            .any(|instruction| {
                let ProcessInstruction::Assign { target, .. } = instruction else {
                    return false;
                };
                let mut at = *target;
                loop {
                    match &ir.values[at.0 as usize].kind {
                        ProcessValueKind::Signal { signals, .. } => {
                            return signals.contains(&signal)
                        }
                        ProcessValueKind::Index { base, .. }
                        | ProcessValueKind::Field { base, .. }
                        | ProcessValueKind::BitSlice { base, .. }
                        | ProcessValueKind::PackedSlice { base, .. } => at = *base,
                        _ => return false,
                    }
                }
            })
}

/// [`written`], of the signal whose path is `path`, or ends with it when it
/// starts with a `.`.
fn written_to(design: &Design, path: &str) -> Option<Expr> {
    let signal = (design.signals.iter())
        .position(|signal| match path.starts_with('.') {
            true => signal.path.ends_with(path),
            false => signal.path == path,
        })
        .unwrap_or_else(|| panic!("no signal `{path}`"));
    written(design, SignalId(signal as u32))
}

/// What the last whole assignment of the signal at `path` writes, as the
/// process holds it: the signal alone or the group it is a leaf of.
fn written_kind(design: &Design, path: &str) -> ProcessValueKind {
    let signal = (design.signals.iter())
        .position(|signal| match path.starts_with('.') {
            true => signal.path.ends_with(path),
            false => signal.path == path,
        })
        .unwrap_or_else(|| panic!("no signal `{path}`"));
    let signal = SignalId(signal as u32);
    let ir = &design.process_ir;
    let assigned = (ir.processes.iter())
        .flat_map(|process| &process.blocks)
        .flat_map(|block| &block.instructions)
        .filter_map(|instruction| match instruction {
            ProcessInstruction::Assign { target, value, .. } => Some((*target, *value)),
            _ => None,
        })
        .filter(|(target, _)| {
            matches!(&ir.values[target.0 as usize].kind,
                ProcessValueKind::Signal { signals, .. } if signals.contains(&signal))
        })
        .next_back();
    let (_, value) = assigned.unwrap_or_else(|| panic!("nothing writes `{path}`"));
    ir.values[value.0 as usize].kind.clone()
}

/// Lower `src` and return the diagnostics it produced.
fn lower_diagnostics(src: &str) -> Vec<crate::diag::Diagnostic> {
    let src = format!("{src}\n#[vector] struct unsigned([Logic]);\n#[vector] struct signed([Logic]);\n{CLK_PRELUDE}");
    let mut sink = DiagnosticSink::new();
    let module = crate::syntax::parse_module(FileId(0), &src, &mut sink);
    let core = crate::syntax::parse_module(
        FileId(1),
        include_str!("../../core/primitive.siox"),
        &mut sink,
    );
    let modules = &mut [module, core];
    let resolved = resolve_fixture(modules, &mut sink);
    let typed = crate::types::check(modules, &resolved, &mut sink);
    let hier = crate::elab::elaborate(modules, &resolved, &typed, &mut sink);
    let _ = lower(modules, &resolved, &typed, &hier, &mut sink);
    sink.diagnostics().to_vec()
}

/// Lower `src` and return its diagnostic messages as strings.
fn lower_diags(src: &str) -> Vec<String> {
    lower_diagnostics(src)
        .iter()
        .map(|d| format!("{:?}: {}", d.code, d.message))
        .collect()
}
const COUNTER: &str = "module m;\n\
        entity Counter<W: integer> {\n\
          clk: Bit in,\n\
          rst: Logic in,\n\
          en: Bit in,\n\
          count: unsigned<W> out,\n\
        }\n\
        impl<W: integer> Counter<W> {\n\
          let value: unsigned<W> = 0;\n\
          update: process {\n\
            if clk.rising() {\n\
              if rst == '1' {\n\
                value = 0;\n\
              } else if en {\n\
                value = value + 1;\n\
              }\n\
            }\n\
          }\n\
          count = value;\n\
        }\n\
        #[test]\n\
        entity H {}\n\
        impl H {\n\
          let clk: Bit = '0';\n\
          let rst: Logic = '1';\n\
          let en: Bit = '1';\n\
          let count: unsigned<8>;\n\
          let dut: Counter<W = 8> = { .clk = clk, .rst = rst, .en = en, .count = count };\n\
        }\n";

mod behavior;
mod constant_values;
mod control;
mod diagnostics;
mod identity;
mod values;

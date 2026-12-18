//! What hardware stores for a vector of logic elements, read back element by
//! element: the same codes wherever a companion keeps their bits.

use super::*;
use crate::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use crate::ir::storage::companion_parts;

/// A design run until its continuous drivers settle.
struct Settled {
    design: Design,
    signals: Vec<u128>,
    /// What they were before the clock rose; empty until it does.
    old: Vec<u128>,
}

impl Settled {
    fn new(body: &str) -> Self {
        let source = format!(
            "module packed;\nuse std::logic::{{Bit, ClockLike, Logic}};\nuse std::bits::unsigned;\n{body}"
        );
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory("/virtual/packed.siox", source),
                Emit::Metadata,
            ),
        );
        assert!(
            compilation.succeeded(),
            "{}",
            compilation.render_diagnostics()
        );
        let design = compilation.design.unwrap();
        let word = |words: &[u64], at: usize| u128::from(words.get(at).copied().unwrap_or(0));
        let signals = design.signals.iter();
        let signals = signals.map(|signal| word(&signal.init, 0) | word(&signal.init, 1) << 64);
        let mut settled = Self {
            signals: signals.collect(),
            old: Vec::new(),
            design,
        };
        settled.settle();
        // The clock rises, and every block it fires writes once.
        settled.old = settled.signals.clone();
        for (id, signal) in settled.design.signals.iter().enumerate() {
            if signal.path.ends_with(".clk") {
                settled.signals[id] = 1;
            }
        }
        settled.settle();
        let holds = |cond: &Expr| settled.value(root(cond), 1) != 0;
        let blocks = settled.design.event_blocks.iter();
        let updates = blocks.filter(|block| holds(&block.condition));
        let updates = updates
            .flat_map(|block| &block.updates)
            .filter_map(|update| {
                let width = settled.design.signals[update.target.0 as usize].width;
                let value = settled.value(root(&update.expr), width);
                let written = update.cond.as_ref().is_none_or(holds);
                written.then_some((update.target, value))
            });
        for (target, value) in updates.collect::<Vec<_>>() {
            settled.signals[target.0 as usize] = value;
        }
        settled.settle();
        settled
    }

    fn settle(&mut self) {
        for _ in 0..self.design.drivers.len() + 2 {
            for driver in &self.design.drivers {
                if driver
                    .cond
                    .as_ref()
                    .is_none_or(|cond| self.value(root(cond), 1) != 0)
                {
                    let width = self.design.signals[driver.target.0 as usize].width;
                    self.signals[driver.target.0 as usize] = self.value(root(&driver.expr), width);
                }
            }
        }
    }

    /// A value where `width` bits of it are read: an operation is as wide as
    /// what reads it, or as its operands if those are wider.
    fn value(&self, id: ProcessValueId, width: u32) -> u128 {
        let node = &self.design.process_ir.values[id.0 as usize];
        let own = node.bit_width.unwrap_or(1);
        let width = width.max(own).min(u128::BITS);
        let ones = |width: u32| u128::MAX >> (u128::BITS - width.clamp(1, u128::BITS));
        let value = match &node.kind {
            ProcessValueKind::Number(ProcessNumber::Integer(words)) => {
                assert!(words.iter().skip(2).all(|word| *word == 0));
                (0..2).fold(0, |all, at| {
                    all | u128::from(words.get(at).copied().unwrap_or(0)) << (64 * at)
                })
            }
            ProcessValueKind::Signal { signals, state } => match state {
                ProcessSignalState::Event => u128::from(!self.old.is_empty()),
                ProcessSignalState::Old if !self.old.is_empty() => self.old[signals[0].0 as usize],
                _ => self.signals[signals[0].0 as usize],
            },
            ProcessValueKind::BitSlice { base, high, low } => {
                // What lies past the widest number here is not looked at.
                let base = self.value(*base, high + 1);
                base.checked_shr(*low).unwrap_or(0) & ones(high - low + 1)
            }
            ProcessValueKind::RawResize { operand } => self.value(*operand, 1) & ones(own),
            ProcessValueKind::InlineCall { operand, .. } => self.value(*operand, width),
            ProcessValueKind::CheckedIndex { index, .. } => self.value(*index, width),
            ProcessValueKind::Unary {
                operation: ProcessUnaryOp::Not,
                operand,
            } => !self.value(*operand, width),
            ProcessValueKind::Unary { operand, .. } => self.value(*operand, width),
            ProcessValueKind::Binary {
                operation,
                left,
                right,
            } => {
                let (left, right) = (self.value(*left, width), self.value(*right, width));
                match operation {
                    ProcessBinaryOp::And => left & right,
                    ProcessBinaryOp::Or => left | right,
                    ProcessBinaryOp::Xor => left ^ right,
                    ProcessBinaryOp::Add | ProcessBinaryOp::SignedAdd => left.wrapping_add(right),
                    ProcessBinaryOp::Sub | ProcessBinaryOp::SignedSub => left.wrapping_sub(right),
                    ProcessBinaryOp::Mul => left.wrapping_mul(right),
                    ProcessBinaryOp::Shl => left.checked_shl(right as u32).unwrap_or(0),
                    ProcessBinaryOp::Shr => left.checked_shr(right as u32).unwrap_or(0),
                    ProcessBinaryOp::Eq => u128::from(left == right),
                    ProcessBinaryOp::Ne => u128::from(left != right),
                    ProcessBinaryOp::Lt => u128::from(left < right),
                    ProcessBinaryOp::Le => u128::from(left <= right),
                    ProcessBinaryOp::Gt => u128::from(left > right),
                    ProcessBinaryOp::Ge => u128::from(left >= right),
                    _ => panic!("unexpected operation: {operation:?}"),
                }
            }
            ProcessValueKind::Select {
                condition,
                then_value,
                else_value,
            } => match self.value(*condition, 1) {
                0 => self.value(*else_value, width),
                _ => self.value(*then_value, width),
            },
            ProcessValueKind::TableLookup { table, index } => {
                let values = &self.design.lookup_tables[table.0].values;
                let index = self.value(*index, 1) as usize;
                u128::from(values.get(index).copied().unwrap_or(0))
            }
            kind => panic!("unexpected value: {kind:?}"),
        };
        value & ones(width)
    }

    /// The elements of the vector at `path`, the highest first, as written.
    fn elements(&self, path: &str) -> String {
        let signals = &self.design.signals;
        let id = signals.iter().position(|signal| signal.path == path);
        let id = id.unwrap_or_else(|| panic!("no signal {path}"));
        let symbols = &self.design.enum_syms["Logic"];
        let code = |symbol: &str| code_of(&self.design, "Logic", symbol);
        let binary = [code("'0'"), code("'1'")];
        let width = signals[id].width;
        let companion = self.design.meta_of.get(&(id as u32));
        let element = |at: u32| {
            let bit = (self.signals[id] >> at & 1) as usize;
            let rest = companion.map_or(0, |&companion| {
                let parts = companion_parts(width, at, 1);
                parts.rev().fold(0, |rest, part| {
                    let bits = self.signals[companion as usize] >> part.whole;
                    rest << part.width | bits as u64 & ((1 << part.width) - 1)
                })
            });
            let code = match (crate::ir::storage::GROUPED, rest) {
                (true, rest) => rest << 1 | bit as u64,
                (false, 0) => binary[bit],
                (false, code) => code,
            };
            symbols[&code].trim_matches('\'').to_string()
        };
        (0..width).rev().map(element).collect()
    }
}

/// The arena value a finished write is.
fn root(expression: &Expr) -> ProcessValueId {
    match expression {
        Expr::Canonical { value, .. } => *value,
        _ => panic!("a finished design has its values in the arena"),
    }
}

/// Every operation that moves, joins or computes elements keeps each one's
/// code, the unknown and the weak ones among them.
#[test]
fn elements_keep_their_codes_through_hardware() {
    let settled = Settled::new(
        r#"entity E {
    a: unsigned<8> in, b: unsigned<8> in, k: unsigned<8> in, s: Logic in, c: Bit in,
    w: unsigned<8> in, i: integer in, y_put: unsigned<8> out, e_at: Logic out,
    y_both: unsigned<8> out, e_of: Logic out, clk: Bit in, q: unsigned<8> out, r: unsigned<8> out,
    u: unsigned<8> in, n: integer out, n_part: integer out,
    y_and: unsigned<8> out, y_or: unsigned<8> out, y_xor: unsigned<8> out,
    y_not: unsigned<8> out, y_copy: unsigned<8> out, y_slice: unsigned<4> out,
    y_shl: unsigned<8> out, y_shr: unsigned<8> out, y_sel: unsigned<8> out,
    y_add: unsigned<8> out, y_sum: unsigned<8> out, y_weak: unsigned<8> out,
    y_parts: unsigned<8> out, y_nest: unsigned<8> out, e: Logic out
}
impl E {
    y_and = a and b; y_or = a or b; y_xor = a xor b; y_not = not a;
    y_copy = a; y_slice = a[5..2]; y_shl = a << 2; y_shr = a >> 3;
    if c == '1' { y_sel = a; } else { y_sel = k; }
    y_add = a + k; y_sum = k + k; y_weak = w + k;
    y_parts[0] = a[7]; y_parts[3..1] = b[6..4]; y_parts[6..4] = k[2..0]; y_parts[7] = s;
    y_nest = (a and b) or (not k);
    e = a[3]; e_at = a[i]; e_of = (a and b)[2];
    y_both = a; n = integer(u); n_part = integer(u[5..1]);
    if clk.rising() { q = a xor b; r[i] = s; }
    put: process { y_put = a; y_put[i - 3] = s; }
}
impl E { y_both = "ZZZZ1111"; }
entity T {}
impl T {
    let a: unsigned<8> = "01XZUWLH"; let b: unsigned<8> = "1U0X1HL-";
    let k: unsigned<8> = "00110101"; let s: Logic = 'W'; let c: Bit = '1';
    let w: unsigned<8> = "0000LH01"; let i: integer = 6; let y_put: unsigned<8>; let e_at: Logic;
    let y_both: unsigned<8>; let e_of: Logic; let clk: Bit;
    let u: unsigned<8> = "LHU1U0H0"; let n: integer; let n_part: integer;
    let q: unsigned<8> = "00000000"; let r: unsigned<8> = "0000LH01";
    let y_and: unsigned<8>; let y_or: unsigned<8>; let y_xor: unsigned<8>;
    let y_not: unsigned<8>; let y_copy: unsigned<8>; let y_slice: unsigned<4>;
    let y_shl: unsigned<8>; let y_shr: unsigned<8>; let y_sel: unsigned<8>;
    let y_add: unsigned<8>; let y_sum: unsigned<8>; let y_weak: unsigned<8>;
    let y_parts: unsigned<8>; let y_nest: unsigned<8>; let e: Logic;
    let dut: E = { .a = a, .b = b, .k = k, .s = s, .c = c,
        .w = w, .i = i, .y_put = y_put, .e_at = e_at,
        .y_both = y_both, .e_of = e_of, .clk = clk, .q = q, .r = r,
        .u = u, .n = n, .n_part = n_part,
        .y_and = y_and, .y_or = y_or, .y_xor = y_xor, .y_not = y_not, .y_copy = y_copy,
        .y_slice = y_slice, .y_shl = y_shl, .y_shr = y_shr, .y_sel = y_sel, .y_add = y_add,
        .y_sum = y_sum, .y_weak = y_weak, .y_parts = y_parts, .y_nest = y_nest, .e = e };
}
"#,
    );
    let expected = [
        ("y_and", "0U0XUX0X"),
        ("y_or", "11XX1101"),
        ("y_xor", "1UXXUX0X"),
        ("y_not", "10XXUX10"),
        ("y_copy", "01XZUWLH"),
        ("y_slice", "XZUW"),
        ("y_shl", "XZUWLH00"),
        ("y_shr", "00001XZU"),
        ("y_sel", "01XZUWLH"),
        ("y_add", "XXXXXXXX"),
        ("y_sum", "01101010"),
        ("y_weak", "00111010"),
        ("y_parts", "W101U0X0"),
        ("y_nest", "110X1X1X"),
        ("y_put", "01XZWWLH"),
        ("y_both", "01XZU111"),
        ("q", "1UXXUX0X"),
        ("r", "0W000000"),
    ];
    for (path, elements) in expected {
        assert_eq!(settled.elements(&format!("T.{path}")), elements, "{path}");
    }
    // Read as a number, an element counts as its value: `'U'` as nothing.
    for (path, number) in [("n", 0b0101_0010), ("n_part", 0b0_1001)] {
        let id = settled.design.signals.iter();
        let id = id
            .clone()
            .position(|signal| signal.path == format!("T.{path}"));
        assert_eq!(settled.signals[id.unwrap()], number, "{path}");
    }
    for (path, symbol) in [("e", "'U'"), ("e_at", "'1'"), ("e_of", "'X'")] {
        let id = settled.design.signals.iter();
        let id = id
            .clone()
            .position(|signal| signal.path == format!("T.{path}"));
        let code = settled.signals[id.unwrap()] as u64;
        assert_eq!(code, code_of(&settled.design, "Logic", symbol), "{path}");
    }
}

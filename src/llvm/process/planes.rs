//! LLVM's side of [`logic_planes`](siox::ir::logic_planes).

use super::*;
use siox::ir::logic_planes::{self, binary_codes, every_code, Elementwise, Packed, PlaneOps};

/// Plane operations as instructions at the builder's position. An operation
/// whose result one of its operands already is, `x | 0` or a mask over bits
/// that are zero anyway, is no instruction.
struct LlvmPlanes<'b, 'ctx> {
    builder: &'b Builder<'ctx>,
    ty: inkwell::types::IntType<'ctx>,
    /// How many low bits of a value built here may be set; those above are
    /// zero.
    significant: HashMap<IntValue<'ctx>, u32>,
    /// The words of each constant built here.
    constants: HashMap<IntValue<'ctx>, Vec<u64>>,
}

impl<'b, 'ctx> LlvmPlanes<'b, 'ctx> {
    fn new(context: &'ctx Context, builder: &'b Builder<'ctx>, elements: u32) -> Option<Self> {
        let ty = companion_type(context, elements)?;
        Some(Self {
            builder,
            ty,
            significant: HashMap::new(),
            constants: HashMap::new(),
        })
    }

    fn amount(&self, amount: u32) -> IntValue<'ctx> {
        self.ty.const_int(u64::from(amount), false)
    }

    /// How many low bits of `value` may be set.
    fn significant(&self, value: &IntValue<'ctx>) -> u32 {
        let width = self.ty.get_bit_width();
        match self.words(value) {
            Some(words) => (0..).zip(&words).fold(0, |bits, (at, word)| match word {
                0 => bits,
                _ => 64 * at + u64::BITS - word.leading_zeros(),
            }),
            None => self.significant.get(value).copied().unwrap_or(width),
        }
        .min(width)
    }

    /// `value`, which has no bit set from `bits` on.
    fn known(&mut self, value: IntValue<'ctx>, bits: u32) -> IntValue<'ctx> {
        self.significant.insert(value, bits);
        value
    }

    /// Whether `mask` is a constant with every bit set that `value` may have.
    fn keeps_all(&self, mask: &IntValue<'ctx>, value: &IntValue<'ctx>) -> bool {
        let Some(words) = self.words(mask) else {
            return false;
        };
        let bits = self.significant(value) as usize;
        (0..bits).all(|bit| {
            words
                .get(bit / 64)
                .is_some_and(|word| word >> (bit % 64) & 1 == 1)
        })
    }

    fn is_zero(&self, value: &IntValue<'ctx>) -> bool {
        self.significant(value) == 0
    }
}

/// Every operand is fitted to one type and the builder has a position, all
/// that can fail in building these.
const BUILT: &str = "plane operands share one integer type";

impl<'ctx> PlaneOps for LlvmPlanes<'_, 'ctx> {
    type Value = IntValue<'ctx>;

    fn fit(&mut self, value: &Self::Value) -> Self::Value {
        let width = self.ty.get_bit_width();
        let bits = match value.get_type().get_bit_width() {
            from if from == width => self.significant(value),
            from => from.min(width),
        };
        let fitted = fit(self.builder, *value, width).expect(BUILT);
        self.known(fitted, bits)
    }

    fn constant(&mut self, words: Vec<u64>) -> Self::Value {
        let constant = self.ty.const_int_arbitrary_precision(&words);
        self.constants.insert(constant, words);
        constant
    }

    fn words(&self, value: &Self::Value) -> Option<Vec<u64>> {
        let ty = value.get_type();
        if let Some(words) = self.constants.get(value) {
            Some(words.clone())
        } else if value.is_null() {
            Some(vec![0])
        } else if *value == ty.const_all_ones() {
            Some(vec![u64::MAX; ty.get_bit_width().div_ceil(64) as usize])
        } else {
            // LLVM's C interface reads no wider constant.
            value.get_zero_extended_constant().map(|word| vec![word])
        }
    }

    fn and(&mut self, left: &Self::Value, right: &Self::Value) -> Self::Value {
        if self.is_zero(left) || self.keeps_all(right, left) {
            return *left;
        }
        if self.is_zero(right) || self.keeps_all(left, right) {
            return *right;
        }
        let bits = self.significant(left).min(self.significant(right));
        let and = self.builder.build_and(*left, *right, "pv.plane.and");
        self.known(and.expect(BUILT), bits)
    }

    fn or(&mut self, left: &Self::Value, right: &Self::Value) -> Self::Value {
        if self.is_zero(left) {
            return *right;
        }
        if self.is_zero(right) {
            return *left;
        }
        let bits = self.significant(left).max(self.significant(right));
        let or = self.builder.build_or(*left, *right, "pv.plane.or");
        self.known(or.expect(BUILT), bits)
    }

    fn xor(&mut self, left: &Self::Value, right: &Self::Value) -> Self::Value {
        if self.is_zero(left) {
            return *right;
        }
        if self.is_zero(right) {
            return *left;
        }
        let bits = self.significant(left).max(self.significant(right));
        let xor = self.builder.build_xor(*left, *right, "pv.plane.xor");
        self.known(xor.expect(BUILT), bits)
    }

    fn shl(&mut self, value: &Self::Value, amount: u32) -> Self::Value {
        if self.is_zero(value) {
            return *value;
        }
        let bits = self.significant(value).saturating_add(amount);
        let shifted = self
            .builder
            .build_left_shift(*value, self.amount(amount), "pv.plane.shl");
        self.known(shifted.expect(BUILT), bits.min(self.ty.get_bit_width()))
    }

    fn shr(&mut self, value: &Self::Value, amount: u32) -> Self::Value {
        if self.is_zero(value) {
            return *value;
        }
        let bits = self.significant(value).saturating_sub(amount);
        let shifted =
            self.builder
                .build_right_shift(*value, self.amount(amount), false, "pv.plane.shr");
        self.known(shifted.expect(BUILT), bits)
    }
}

/// An input of an element-wise expression: a value in a layout. Every mention
/// of a name is a value of its own, so two are the same input when they read
/// the same place: nothing is written between the operands of one expression.
#[derive(Clone)]
pub(super) struct ElementInput {
    id: ProcessValueId,
    layout: SourceLayout,
    /// The place it reads whole, if it does.
    place: Option<ProcessValueKind>,
}

impl ElementInput {
    fn new(design: &Design, id: ProcessValueId, layout: &SourceLayout) -> Option<Self> {
        let kind = &design.process_ir.values.get(id.0 as usize)?.kind;
        let place = matches!(
            kind,
            ProcessValueKind::Signal { .. }
                | ProcessValueKind::Local { .. }
                | ProcessValueKind::Storage(_)
                | ProcessValueKind::StorageState { .. }
        );
        Some(Self {
            id,
            layout: layout.clone(),
            place: place.then(|| kind.clone()),
        })
    }
}

impl PartialEq for ElementInput {
    fn eq(&self, other: &Self) -> bool {
        // Spans only anchor diagnostics.
        self.layout.kind == other.layout.kind
            && (self.id == other.id || self.place.is_some() && self.place == other.place)
    }
}

/// Value `id` as what it gives per element: its bitwise steps, in whatever
/// calls they are, as far down as two inputs give them. A debugged program
/// keeps every step, for each has a companion to inspect.
fn elementwise(
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
    cache: &mut ProcessValueCache<'_, '_>,
) -> Option<Elementwise<ElementInput>> {
    let key = (id, layout.clone());
    if let Some(known) = cache.elementwise.get(&key) {
        return Some(known.clone());
    }
    let (width, encoding) = packed_logic_layout(design, layout)?;
    let meta_free = cache.meta_free.get(id.0 as usize).copied();
    let value = design.process_ir.values.get(id.0 as usize)?;
    let mut operand = |operand: ProcessValueId, layout: &SourceLayout| {
        let (operand_width, operand_encoding) = packed_logic_layout(design, layout)?;
        // Above a narrower operand every element is `'0'`.
        if operand_width == width && operand_encoding == encoding && cache.debug.is_none() {
            return elementwise(design, operand, layout, cache);
        }
        let input = ElementInput::new(design, operand, layout)?;
        Some(Elementwise::input(input, every_code(encoding)))
    };
    let whole = width == 1 && process_scalar_logic_encoding(design, id).is_some()
        || aggregate_metadata_projection(design, id);
    // What a call evaluates beside its result, it does where that is built.
    let gives = matches!(&value.kind, ProcessValueKind::InlineCall { given, written, .. }
        if !given.is_empty() || !written.is_empty());
    let found = match &value.kind {
        _ if whole => None,
        ProcessValueKind::Number(ProcessNumber::Integer(words)) => {
            let bit = |element: u32| {
                let word = words.get(element as usize / 64).copied().unwrap_or(0);
                word >> (element % 64) & 1 == 1
            };
            let uniform = (1..width).all(|element| bit(element) == bit(0));
            let code = encoding.binary_value(bit(0));
            code.filter(|_| uniform).map(Elementwise::constant)
        }
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::Not,
            operand: not,
        } => {
            let table = encoding.unary_ops.get("not")?;
            Some(Elementwise::unary(table, &operand(*not, layout)?))
        }
        ProcessValueKind::Binary {
            operation:
                operation @ (ProcessBinaryOp::And
                | ProcessBinaryOp::Or
                | ProcessBinaryOp::Xor
                | ProcessBinaryOp::Resolve),
            left,
            right,
        } => {
            let table = encoding.binary_ops.get(match operation {
                ProcessBinaryOp::And => "and",
                ProcessBinaryOp::Or => "or",
                ProcessBinaryOp::Xor => "xor",
                _ => "resolve",
            })?;
            // Each in its own layout, zero-extended to the result's: a
            // narrower one reads as leading '0's (#322).
            let inputs = [*left, *right];
            let [left, right] =
                inputs.map(|side| packed_arithmetic_operand_layout(design, layout, side));
            let (left, right) = ((inputs[0], left?), (inputs[1], right?));
            let operands = [&operand(left.0, &left.1)?, &operand(right.0, &right.1)?];
            let whole = [
                ElementInput::new(design, left.0, &left.1)?,
                ElementInput::new(design, right.0, &right.1)?,
            ];
            Some(Elementwise::binary(table, operands, whole, encoding))
        }
        ProcessValueKind::RawResize { operand: resized }
        | ProcessValueKind::InlineCall {
            operand: resized, ..
        } if !gives => {
            let resized_layout = packed_operand_layout(design, layout, *resized)?;
            let (resized_width, _) = packed_logic_layout(design, &resized_layout)?;
            match resized_width == width {
                true => Some(operand(*resized, &resized_layout)?),
                false => None,
            }
        }
        _ => None,
    };
    let found = match found {
        Some(found) => found,
        None => {
            let holds = match meta_free {
                Some(true) => binary_codes(encoding),
                _ => every_code(encoding),
            };
            Elementwise::input(ElementInput::new(design, id, layout)?, holds)
        }
    };
    cache.elementwise.insert(key, found.clone());
    Some(found)
}

/// What `plan` gives for a bitwise value from its operands' planes and
/// companions: each element what std's tables give for its operands'.
#[allow(clippy::too_many_arguments)]
fn elementwise_part<'ctx, T>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
    plan: impl FnOnce(
        &mut LlvmPlanes<'_, 'ctx>,
        &Elementwise<ElementInput>,
        &[Packed<IntValue<'ctx>>],
        u32,
        &siox::ir::LogicEncoding,
    ) -> Option<T>,
) -> Option<T> {
    let (width, encoding) = packed_logic_layout(design, layout)?;
    let expression = elementwise(design, id, layout, cache)?;
    let mut inputs = Vec::new();
    for ElementInput { id, layout, .. } in expression.inputs() {
        let meta = process_packed_meta_in_layout(
            context,
            module,
            builder,
            design,
            *id,
            layout,
            active,
            index_sites,
            cache,
        )?;
        let value = process_value_in_layout(
            context,
            module,
            builder,
            design,
            *id,
            layout,
            active,
            index_sites,
            cache,
        )?;
        let meta = resize_companion(builder, meta, width)?;
        inputs.push((fit(builder, value, width)?, meta));
    }
    let mut planes = LlvmPlanes::new(context, builder, width)?;
    let inputs = inputs.iter().map(|(value, meta)| Packed { value, meta });
    let inputs = inputs.collect::<Vec<_>>();
    plan(&mut planes, &expression, &inputs, width, encoding)
}

/// The companion of a bitwise value, each element the one std's tables give
/// for its operands'.
#[allow(clippy::too_many_arguments)]
pub(super) fn elementwise_meta<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    elementwise_part(
        context,
        module,
        builder,
        design,
        id,
        layout,
        active,
        index_sites,
        cache,
        |planes, expression, inputs, width, encoding| {
            logic_planes::companion(planes, expression, inputs, width, encoding)
        },
    )
}

/// The value plane of a bitwise value where that is the lowest bit of each
/// code; `None` where the operation on its operands' planes gives it.
#[allow(clippy::too_many_arguments)]
pub(super) fn elementwise_plane<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    elementwise_part(
        context,
        module,
        builder,
        design,
        id,
        layout,
        active,
        index_sites,
        cache,
        |planes, expression, inputs, width, encoding| {
            let plane = logic_planes::value_plane(planes, expression, inputs, width, encoding)?;
            fit(builder, plane, width)
        },
    )
}

/// The bits a vector counts for as a number: of each element its value bit,
/// given its bit of the value `plane` and the `companion` beside it.
pub(super) fn number_bits<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    plane: IntValue<'ctx>,
    companion: IntValue<'ctx>,
    encoding: &siox::ir::LogicEncoding,
) -> Option<IntValue<'ctx>> {
    let elements = plane.get_type().get_bit_width();
    let mut planes = LlvmPlanes::new(context, builder, elements)?;
    let input = Packed {
        value: &plane,
        meta: &companion,
    };
    let holds = every_code(encoding);
    let number = logic_planes::number_plane(&mut planes, input, holds, elements, encoding);
    fit(builder, number, elements)
}

/// Whether any of the `elements` of `metadata` is an unknown code.
pub(super) fn packed_meta_unknown<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    metadata: IntValue<'ctx>,
    elements: u32,
    encoding: &siox::ir::LogicEncoding,
) -> Option<IntValue<'ctx>> {
    let mut planes = LlvmPlanes::new(context, builder, elements)?;
    let Some(unknown) = logic_planes::unknown_plane(
        &mut planes,
        &metadata,
        every_code(encoding),
        elements,
        encoding,
    ) else {
        return Some(context.bool_type().const_zero());
    };
    let zero = unknown.get_type().const_zero();
    builder
        .build_int_compare(IntPredicate::NE, unknown, zero, "pv.meta.unknown")
        .ok()
}

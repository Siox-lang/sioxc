//! LLVM's side of [`logic_planes`](siox::ir::logic_planes).

use super::*;
use siox::ir::logic_planes::{self, binary_codes, every_code, Elementwise, Packed, PlaneOps};

/// Plane operations as instructions at the builder's position.
struct LlvmPlanes<'b, 'ctx> {
    builder: &'b Builder<'ctx>,
    ty: inkwell::types::IntType<'ctx>,
}

impl<'b, 'ctx> LlvmPlanes<'b, 'ctx> {
    fn new(context: &'ctx Context, builder: &'b Builder<'ctx>, elements: u32) -> Option<Self> {
        let width = std::num::NonZeroU32::new(elements.checked_mul(CODE_BITS)?)?;
        let ty = context.custom_width_int_type(width).ok()?;
        Some(Self { builder, ty })
    }

    fn amount(&self, amount: u32) -> IntValue<'ctx> {
        self.ty.const_int(u64::from(amount), false)
    }
}

/// Every operand is fitted to one type and the builder has a position, all
/// that can fail in building these.
const BUILT: &str = "plane operands share one integer type";

impl<'ctx> PlaneOps for LlvmPlanes<'_, 'ctx> {
    type Value = IntValue<'ctx>;

    fn fit(&mut self, value: &Self::Value) -> Self::Value {
        fit(self.builder, *value, self.ty.get_bit_width()).expect(BUILT)
    }

    fn constant(&mut self, words: Vec<u64>) -> Self::Value {
        self.ty.const_int_arbitrary_precision(&words)
    }

    fn words(&self, value: &Self::Value) -> Option<Vec<u64>> {
        let ty = value.get_type();
        if value.is_null() {
            Some(vec![0])
        } else if *value == ty.const_all_ones() {
            Some(vec![u64::MAX; ty.get_bit_width().div_ceil(64) as usize])
        } else {
            // LLVM's C interface reads no wider constant.
            value.get_zero_extended_constant().map(|word| vec![word])
        }
    }

    fn and(&mut self, left: &Self::Value, right: &Self::Value) -> Self::Value {
        self.builder
            .build_and(*left, *right, "pv.plane.and")
            .expect(BUILT)
    }

    fn or(&mut self, left: &Self::Value, right: &Self::Value) -> Self::Value {
        self.builder
            .build_or(*left, *right, "pv.plane.or")
            .expect(BUILT)
    }

    fn xor(&mut self, left: &Self::Value, right: &Self::Value) -> Self::Value {
        self.builder
            .build_xor(*left, *right, "pv.plane.xor")
            .expect(BUILT)
    }

    fn shl(&mut self, value: &Self::Value, amount: u32) -> Self::Value {
        self.builder
            .build_left_shift(*value, self.amount(amount), "pv.plane.shl")
            .expect(BUILT)
    }

    fn shr(&mut self, value: &Self::Value, amount: u32) -> Self::Value {
        self.builder
            .build_right_shift(*value, self.amount(amount), false, "pv.plane.shr")
            .expect(BUILT)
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
        self.layout == other.layout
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
                operation @ (ProcessBinaryOp::And | ProcessBinaryOp::Or | ProcessBinaryOp::Xor),
            left,
            right,
        } => {
            let table = encoding.binary_ops.get(match operation {
                ProcessBinaryOp::And => "and",
                ProcessBinaryOp::Or => "or",
                _ => "xor",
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
        } => {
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

/// What `logic_planes` reads and gives for a vector: a field of [`CODE_BITS`]
/// for each element with its code, or zero for a binary one. A grouped
/// companion is taken apart into such fields and a result gathered again, an
/// element at a time, until `logic_planes` takes the groups themselves.
fn code_fields<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    plane: IntValue<'ctx>,
    companion: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    if !GROUPED {
        return Some(companion);
    }
    let elements = plane.get_type().get_bit_width();
    let field = std::num::NonZeroU32::new(CODE_BITS)?;
    let field = context.custom_width_int_type(field).ok()?;
    let mut fields = LlvmPlanes::new(context, builder, elements)?.ty.const_zero();
    for element in 0..elements {
        let rest = extract_companion(builder, companion, element, 1)?;
        let known = builder
            .build_int_compare(IntPredicate::EQ, rest, rest.get_type().const_zero(), "")
            .ok()?;
        let held = CODE_BITS - rest.get_type().get_bit_width();
        let code = insert_region(
            builder,
            fit(
                builder,
                extract_region(builder, plane, element, 1)?,
                CODE_BITS,
            )?,
            rest,
            held,
            CODE_BITS - held,
        )?;
        let code = builder.build_select(known, field.const_zero(), code, "");
        let code = code.ok()?.into_int_value();
        fields = insert_region(builder, fields, code, element * CODE_BITS, CODE_BITS)?;
    }
    Some(fields)
}

/// The companion that the fields of [`code_fields`] are, and the bits of them
/// that a grouped one leaves to the value plane.
fn code_groups<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    fields: IntValue<'ctx>,
) -> Option<(IntValue<'ctx>, IntValue<'ctx>)> {
    let elements = fields.get_type().get_bit_width() / CODE_BITS;
    let plane = std::num::NonZeroU32::new(elements)?;
    let mut plane = context.custom_width_int_type(plane).ok()?.const_zero();
    if !GROUPED {
        return Some((plane, fields));
    }
    let mut companion = companion_type(context, elements)?.const_zero();
    let held = CODE_BITS - companion_width(1)?;
    for element in 0..elements {
        let code = extract_region(builder, fields, element * CODE_BITS, CODE_BITS)?;
        let low = extract_region(builder, code, 0, held)?;
        plane = insert_region(builder, plane, low, element, held)?;
        let rest = extract_region(builder, code, held, CODE_BITS - held)?;
        companion = insert_companion(builder, companion, rest, element)?;
    }
    Some((plane, companion))
}

/// The fields of a bitwise value, each element's what std's tables give for
/// its operands'.
#[allow(clippy::too_many_arguments)]
fn elementwise_fields<'ctx>(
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
        let value = fit(builder, value, width)?;
        let meta = resize_companion(builder, meta, width)?;
        inputs.push((value, code_fields(context, builder, value, meta)?));
    }
    let mut planes = LlvmPlanes::new(context, builder, width)?;
    let inputs = inputs.iter().map(|(value, meta)| Packed { value, meta });
    let inputs = inputs.collect::<Vec<_>>();
    logic_planes::companion(&mut planes, &expression, &inputs, width, encoding)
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
    let fields = elementwise_fields(
        context,
        module,
        builder,
        design,
        id,
        layout,
        active,
        index_sites,
        cache,
    )?;
    Some(code_groups(context, builder, fields)?.1)
}

/// The value plane of a bitwise value whose `bits` are that operation on its
/// operands' planes: those where the result is binary, and elsewhere what its
/// code has for the plane.
#[allow(clippy::too_many_arguments)]
pub(super) fn elementwise_plane<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
    bits: IntValue<'ctx>,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let fields = elementwise_fields(
        context,
        module,
        builder,
        design,
        id,
        layout,
        active,
        index_sites,
        cache,
    )?;
    let (plane, companion) = code_groups(context, builder, fields)?;
    let elements = plane.get_type().get_bit_width();
    let mut binary = plane.get_type().const_all_ones();
    for part in companion_parts(elements, 0, elements) {
        let group = extract_region(builder, companion, part.whole, part.width)?;
        binary = builder
            .build_and(
                binary,
                builder.build_not(group, "").ok()?,
                "pv.plane.binary",
            )
            .ok()?;
    }
    let bits = builder.build_and(bits, binary, "pv.plane.bits").ok()?;
    builder.build_or(bits, plane, "pv.plane").ok()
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
    // An unknown code is told by the bits a companion holds.
    let plane = std::num::NonZeroU32::new(elements)?;
    let plane = context.custom_width_int_type(plane).ok()?.const_zero();
    let metadata = code_fields(context, builder, plane, metadata)?;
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

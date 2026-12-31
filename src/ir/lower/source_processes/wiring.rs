//! The processes no statement of the source is: a whole port connected to a
//! whole signal, and a signal that several items drive.

use super::*;
use crate::ir::logic_planes::{every_code, interleaved_codes, ArrayCodes, Elementwise};
use crate::ir::{ItemBody, LogicEncoding, LookupTable, LookupTableId, Resolution};

/// A value and the layout it has.
type Place = ProcessValueId;

/// The assignments that resolve one signal, as they are found.
struct Resolving<'c, 'a, 't> {
    context: &'c mut LoweringContext<'a>,
    tables: &'t mut Vec<LookupTable>,
    process: ProcessCfg,
    span: crate::diag::Span,
}

impl Procedures<'_> {
    /// Lower each connection of a whole port and each resolution among the
    /// items of `design` to a process in `ir`, but for the `absorbed` ones,
    /// and add the item each is of to `items`. The tables they look up join
    /// `tables`. Gives the signals whose `Resolve` does not fold.
    pub(crate) fn lower_wiring(
        &self,
        design: &Design,
        absorbed: &std::collections::HashSet<usize>,
        tables: &mut Vec<LookupTable>,
        ir: &mut ProcessIr,
        items: &mut Vec<usize>,
    ) -> Vec<SignalId> {
        let parameters = std::collections::HashMap::new();
        self.index_signals(design);
        let mut failed = Vec::new();
        for (index, item) in design.procedural_items.iter().enumerate() {
            let written = match &item.body {
                ItemBody::Copy { to, .. } if !absorbed.contains(&index) => *to,
                ItemBody::Resolution(resolution) => resolution.signal,
                _ => continue,
            };
            // A resolved signal is of the instance that declares it.
            let Some((path, root, owner)) = self.enclosing_instance(&item.path) else {
                continue;
            };
            let declared = &design.signals[written.0 as usize].path;
            let label =
                (item.label.clone()).unwrap_or_else(|| format!("{path}::<hardware:{declared}>"));
            let process = ProcessCfg {
                id: ProcessId(ir.processes.len() as u32),
                root,
                owner,
                label: Some(label),
                span: item.span,
                activation: ProcessActivation::Reactive {
                    sensitivity: Vec::new(),
                },
                region: ProcessRegion::Wiring,
                entry: ProcessBlockId(0),
                inline_calls: Vec::new(),
                locals: Vec::new(),
                blocks: vec![ProcessBlock::empty(ProcessBlockId(0))],
            };
            let mut resolving = Resolving {
                context: &mut self.context(design, ir, path, &parameters),
                tables,
                process,
                span: item.span,
            };
            let done = match &item.body {
                ItemBody::Copy { to, from } => resolving.copy(*to, *from),
                ItemBody::Resolution(resolution) => resolving.resolve(resolution),
                _ => unreachable!("only wiring is lowered here"),
            };
            if done.is_none() {
                failed.push(written);
                continue;
            }
            let process = resolving.process;
            ir.processes.push(process);
            items.push(index);
        }
        failed
    }

    /// The instance at `path`, or the nearest around what is there: its path,
    /// its root and itself.
    fn enclosing_instance<'p>(
        &self,
        mut path: &'p str,
    ) -> Option<(&'p str, crate::elab::InstanceId, crate::elab::InstanceId)> {
        loop {
            if let Some(&(root, owner)) = self.instances.get(path) {
                return Some((path, root, owner));
            }
            path = path.rsplit_once('.')?.0;
        }
    }
}

/// The element of `base`, an array laid out as `layout`, at `position` from
/// its right.
fn element(
    base: Place,
    layout: &SourceLayout,
    position: u32,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> Option<Place> {
    let LayoutKind::Packed {
        range: Some(range),
        element_owner: Some(element),
        ..
    } = &layout.kind
    else {
        return None;
    };
    let ty = crate::types::Ty::named(*element);
    let layout = process_layout_for_type(&ty, span, context)?;
    let label = range.label_of_bit(position) as u64;
    let number = ProcessValueKind::Number(ProcessNumber::Integer(vec![label]));
    let shape = (Some(crate::types::Ty::Integer), None, Some(64));
    let index = push_laid_out(context.process_ir, span, number, shape);
    let kind = ProcessValueKind::Index { base, index };
    // A vector keeps one bit of each element and the rest of its code apart.
    let width = layout.field_width();
    let shape = (Some(ty), Some(&layout), width);
    Some(push_laid_out(context.process_ir, span, kind, shape))
}

/// Whether two arrays hold elements of different enums, as a `[Bit; N]` and
/// the `[Logic; N]` it is connected to do, or store them differently: each
/// element is given on its own.
pub(crate) fn elements_differ(one: &SourceLayout, other: &SourceLayout) -> bool {
    let element = |layout: &SourceLayout| match layout.kind {
        LayoutKind::Packed {
            field,
            element_owner: Some(owner),
            ..
        } => Some((field, owner)),
        _ => None,
    };
    (element(one).zip(element(other))).is_some_and(|(one, other)| one != other)
}

/// `value` as `target`, connected to it, holds it: of another enum, a `Logic`
/// on a `Bit` port, by the `From` that `Bit(l)` calls. Its bits alone read a
/// `'U'` as a `'1'`.
fn converted(
    value: ProcessValueId,
    target: Place,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let ty = |id| process_value_type(id, context);
    let (Some(from @ crate::types::Ty::Named(..)), Some(to @ crate::types::Ty::Named(..))) =
        (ty(value), ty(target))
    else {
        return value;
    };
    if from == to {
        return value;
    }
    let Some(function) = context.functions.get_conversion(&to, &from) else {
        return value;
    };
    let span = context.process_ir.values[value.0 as usize].span;
    let result = Some(&to);
    inline_process_function(function, span, None, &[value], process, context, result)
        .unwrap_or(value)
}

/// The place `value` names, as it is declared. A connection is lowered with
/// the type of what it is given to, so an element of a `Logic` vector on a
/// `Bit` port is called a `Bit`.
fn as_declared(value: ProcessValueId, context: &mut LoweringContext<'_>) -> ProcessValueId {
    let node = context.process_ir.values[value.0 as usize].clone();
    let declared = match &node.kind {
        ProcessValueKind::Index { base, .. } => match process_value_type(*base, context) {
            Some(crate::types::Ty::Array { elem, .. }) => Some(*elem),
            _ => None,
        },
        ProcessValueKind::Field { base, field } => {
            let layout = process_value_source_layout(*base, context.process_ir);
            let member = layout.and_then(|layout| match &layout.kind {
                LayoutKind::Struct { fields, .. } => {
                    fields.iter().find(|member| member.name == *field)
                }
                _ => None,
            });
            member.and_then(|member| process_type_from_layout(&member.layout, context.functions))
        }
        ProcessValueKind::Signal { signals, .. } => match signals.as_slice() {
            [signal] => {
                let path = &context.design.signals[signal.0 as usize].path;
                let layout = context.design.source_layouts.get(path);
                layout.and_then(|layout| process_type_from_layout(layout, context.functions))
            }
            _ => None,
        },
        _ => None,
    };
    let Some(declared @ crate::types::Ty::Named(..)) = declared else {
        return value;
    };
    if node.ty.as_ref() == Some(&declared) {
        return value;
    }
    let Some(layout) = process_layout_for_type(&declared, node.span, context) else {
        return value;
    };
    let shape = (Some(declared), Some(&layout), layout.field_width());
    push_laid_out(context.process_ir, node.span, node.kind, shape)
}

/// Convert what the connection `process` gives a port, or an output its
/// place, where the two are of different enums or arrays of them.
pub(super) fn convert_connection(process: &mut ProcessCfg, context: &mut LoweringContext<'_>) {
    for block in 0..process.blocks.len() {
        let mut instructions = Vec::new();
        for instruction in std::mem::take(&mut process.blocks[block].instructions) {
            let ProcessInstruction::Assign {
                semantics,
                driver_context,
                target,
                value,
                span,
            } = instruction
            else {
                instructions.push(instruction);
                continue;
            };
            let value = as_declared(value, context);
            let layout = |id, context: &LoweringContext<'_>| {
                process_value_source_layout(id, context.process_ir).cloned()
            };
            let parts = match (layout(target, context), layout(value, context)) {
                (Some(written), Some(read)) if elements_differ(&written, &read) => {
                    let elements = written.length().filter(|own| read.length() == Some(*own));
                    elements.and_then(|elements| {
                        (0..elements as u32)
                            .map(|position| {
                                Some((
                                    element(target, &written, position, span, context)?,
                                    element(value, &read, position, span, context)?,
                                ))
                            })
                            .collect::<Option<Vec<_>>>()
                    })
                }
                _ => None,
            };
            for (target, value) in parts.unwrap_or_else(|| vec![(target, value)]) {
                instructions.push(ProcessInstruction::Assign {
                    semantics,
                    driver_context,
                    target,
                    value: converted(value, target, process, context),
                    span,
                });
            }
        }
        process.blocks[block].instructions = instructions;
    }
}

impl Resolving<'_, '_, '_> {
    /// `signal` as a whole, laid out as `like` is declared.
    fn whole(&mut self, signal: SignalId, like: SignalId) -> Place {
        let stored = &self.context.design.signals[like.0 as usize];
        let layout = self.context.design.source_layouts.get(&stored.path);
        let ty = layout.and_then(|layout| process_type_from_layout(layout, self.context.functions));
        let kind = ProcessValueKind::Signal {
            signals: vec![signal],
            state: ProcessSignalState::Current,
        };
        let shape = (ty, layout, Some(stored.width));
        push_laid_out(self.context.process_ir, self.span, kind, shape)
    }

    fn assign(&mut self, target: Place, value: ProcessValueId) {
        (self.process.blocks[0].instructions).push(ProcessInstruction::Assign {
            semantics: ProcessAssignment::StagedSignal,
            driver_context: None,
            target,
            value,
            span: self.span,
        });
    }

    /// Give `to` the value of `from`: a vector's element by position, and a
    /// number, also one of an array of structs, as its own range holds it,
    /// whatever that of `to` is.
    fn copy(&mut self, to: SignalId, from: SignalId) -> Option<()> {
        let signals = &self.context.design.signals;
        let (target, source) = (&signals[to.0 as usize], &signals[from.0 as usize]);
        let layout = self.context.design.source_layouts.get(&source.path);
        let numbers = layout.is_some_and(ranges::holds_numbers);
        let like = match target.width == source.width && !numbers {
            true => to,
            false => from,
        };
        let checked = (target.range).filter(|range| source.range != Some(*range));
        // The elements of a `[Bit; N]` are not as wide as those of the
        // `[Logic; N]` it is connected to: each is given on its own.
        if let (Some(written), Some(read)) = (
            (self.context.design.source_layouts.get(&target.path)).cloned(),
            layout.cloned(),
        ) {
            if elements_differ(&written, &read) {
                let (target, value) = (self.whole(to, to), self.whole(from, from));
                for position in 0..written.length()? as u32 {
                    let target = self.element(target, &written, position)?;
                    let value = self.element(value, &read, position)?;
                    let value = converted(value, target, &self.process, self.context);
                    self.assign(target, value);
                }
                return Some(());
            }
        }
        let (target, mut value) = (self.whole(to, to), self.whole(from, like));
        value = converted(value, target, &self.process, self.context);
        if let Some((low, _)) = checked {
            value = self.where_active(value, to, from, low);
        }
        // A signal of its own is checked as it commits; what an array of
        // structs has in one signal, as it is written.
        if let Some(layout) = self.layout(target).filter(SourceLayout::holds_composite) {
            value = ranges::laid_out(value, &layout, &self.process, self.context);
        }
        self.assign(target, value);
        Some(())
    }

    /// `value`, which `from` gives `to`, where each variant of a payload enum
    /// that they are in is the active one, else `inside`: what a payload that
    /// is not there holds need not be in the range of `to`.
    fn where_active(
        &mut self,
        mut value: ProcessValueId,
        to: SignalId,
        from: SignalId,
        inside: i64,
    ) -> ProcessValueId {
        for (tag, code) in self
            .variants(from)
            .or_else(|| self.variants(to))
            .unwrap_or_default()
        {
            let ty = self.context.process_ir.values[value.0 as usize].ty.clone();
            let shape = || (ty.clone(), None, Some(64));
            let number = ProcessValueKind::Number(ProcessNumber::Integer(vec![inside as u64]));
            let inside = push_laid_out(self.context.process_ir, self.span, number, shape());
            let arm = |pattern, value| ProcessValueMatchArm {
                pattern,
                value,
                span: self.span,
            };
            let code = ProcessPattern::Number(ProcessNumber::Integer(vec![code]));
            let arms = vec![arm(code, value), arm(ProcessPattern::Wildcard, inside)];
            let scrutinee = self.whole(tag, tag);
            let kind = ProcessValueKind::Match { scrutinee, arms };
            value = push_laid_out(self.context.process_ir, self.span, kind, shape());
        }
        value
    }

    /// The tag of each payload enum that `signal` is in a variant of, and the
    /// value it has where that is the active one. `None` for a net of a test
    /// beside a tag that is no signal.
    fn variants(&self, signal: SignalId) -> Option<Vec<(SignalId, u64)>> {
        let design = self.context.design;
        let path = &design.signals[signal.0 as usize].path;
        let mut found = Vec::new();
        for (at, _) in path.match_indices('.') {
            let Some(sum) = design.place_layout(&path[..at]) else {
                continue;
            };
            let LayoutKind::Struct { fields, .. } = &sum.kind else {
                continue;
            };
            let (Some(tag), true) = (fields.first(), sum.is_overlay()) else {
                continue;
            };
            let LayoutKind::Scalar {
                domain: crate::ir::ScalarDomain::Enum(key),
                ..
            } = &tag.layout.kind
            else {
                continue;
            };
            let variant = path[at + 1..].split(['.', '[']).next();
            let mut codes = design.enum_syms.get(key)?.iter();
            let code = codes.find(|(_, name)| Some(name.as_str()) == variant);
            let Some((code, _)) = code else { continue };
            let tag = format!("{}.{}", &path[..at], tag.name);
            let tag = (design.signals.iter()).position(|signal| signal.path == tag)?;
            found.push((SignalId(tag as u32), *code));
        }
        Some(found)
    }

    /// Drive a signal from what the items that write it drive. First all of it
    /// from the one that has most of it to itself, then what others write.
    fn resolve(&mut self, resolution: &Resolution) -> Option<()> {
        let Resolution { signal, runs } = resolution;
        let target = self.whole(*signal, *signal);
        if let [(_, sources)] = runs.as_slice() {
            let values = (sources.iter())
                .map(|&source| self.whole(source, *signal))
                .collect();
            return self.drive(target, values);
        }
        let mut alone: std::collections::BTreeMap<u32, u32> = Default::default();
        for ((high, low), sources) in runs {
            if let [source] = sources.as_slice() {
                *alone.entry(source.0).or_default() += high - low + 1;
            }
        }
        let base = (alone.iter().rev().max_by_key(|(_, bits)| **bits)).map(|(&at, _)| SignalId(at));
        if let Some(base) = base {
            let value = self.whole(base, *signal);
            self.assign(target, value);
        }
        for (bits, sources) in runs {
            if sources.is_empty() || sources.first() == base.as_ref() && sources.len() == 1 {
                continue;
            }
            let targets = self.places(target, *bits)?;
            let values = (sources.iter())
                .map(|&source| {
                    let whole = self.whole(source, *signal);
                    self.places(whole, *bits)
                })
                .collect::<Option<Vec<_>>>()?;
            self.drive_each(targets, values)?;
        }
        Some(())
    }

    /// The vectors and values of `place` that hold its `bits`.
    fn places(&mut self, place: Place, bits: (u32, u32)) -> Option<Vec<Place>> {
        let layout = self.layout(place)?;
        let holds = crate::ir::storage::codes_held(&self.context.design.logic_encodings);
        places_holding(place, &layout, &[bits], &holds, self.context.process_ir)
    }

    fn layout(&self, value: ProcessValueId) -> Option<SourceLayout> {
        process_value_source_layout(value, self.context.process_ir).cloned()
    }

    /// Drive each of `targets` from the value at its place in each of `values`.
    fn drive_each(&mut self, targets: Vec<Place>, values: Vec<Vec<Place>>) -> Option<()> {
        for (at, target) in targets.into_iter().enumerate() {
            let values = (values.iter()).map(|value| value[at]).collect();
            self.drive(target, values)?;
        }
        Some(())
    }

    /// [`element`] of what is connected here.
    fn element(&mut self, base: Place, layout: &SourceLayout, position: u32) -> Option<Place> {
        element(base, layout, position, self.span, self.context)
    }

    /// Drive `target` from `values`, folded through the `Resolve` of its type:
    /// at once where a table has it, and else an element at a time.
    fn drive(&mut self, target: Place, values: Vec<Place>) -> Option<()> {
        if let [value] = values[..] {
            self.assign(target, value);
            return Some(());
        }
        let layout = self.layout(target)?;
        if let Some(value) = self.tabled(&layout, &values) {
            self.assign(target, value);
            return Some(());
        }
        match &layout.kind {
            LayoutKind::Packed {
                width,
                element: Some(_),
                ..
            } => {
                let bits = (width - 1, 0);
                let targets = self.places(target, bits)?;
                let values = (values.iter())
                    .map(|&value| self.places(value, bits))
                    .collect::<Option<Vec<_>>>()?;
                self.drive_each(targets, values)
            }
            LayoutKind::Packed {
                width,
                field,
                range: Some(_),
                element_owner: Some(_),
                ..
            } => {
                for position in 0..width / field {
                    let place = self.element(target, &layout, position)?;
                    let values = (values.iter())
                        .map(|&value| self.element(value, &layout, position))
                        .collect::<Option<_>>()?;
                    self.drive(place, values)?;
                }
                Some(())
            }
            _ => {
                let mut values = values.into_iter();
                let first = values.next()?;
                let value = values.try_fold(first, |left, right| self.applied(left, right))?;
                self.assign(target, value);
                Some(())
            }
        }
    }

    /// `left` and `right` through the body of their type's `Resolve`.
    fn applied(&mut self, left: Place, right: Place) -> Option<ProcessValueId> {
        let ty = self.context.process_ir.values[left.0 as usize].ty.clone()?;
        let owner = process_impl_owner(&ty, self.context)?;
        let selected = (self.context.functions).select_binary_operator("Resolve", owner, None)?;
        inline_selected_function(
            FunctionInstance::operator(selected),
            self.span,
            Some(left),
            &[right],
            &self.process,
            self.context,
            Some(&ty),
        )
    }

    /// `values`, laid out as `layout`, folded through the table that the
    /// `Resolve` of their elements folds to: a scalar's looked up, and a
    /// vector's or an array's elements all at once.
    fn tabled(&mut self, layout: &SourceLayout, values: &[Place]) -> Option<ProcessValueId> {
        let design = self.context.design;
        let table = |name: &str| -> Option<(&LogicEncoding, &std::collections::HashMap<_, _>)> {
            let encoding = design.logic_encodings.get(name)?;
            let table = encoding.binary_ops.get("resolve")?;
            let codes = encoding.value_bits.len();
            (codes <= 16
                && table.len() == codes * codes
                && table.keys().all(|(code, _)| *code < 16))
            .then_some((encoding, table))
        };
        let (&first, rest) = values.split_first()?;
        let shape = self.context.process_ir.values[first.0 as usize].clone();
        let shape = (shape.ty, Some(layout), shape.bit_width);
        if let LayoutKind::Scalar {
            domain: crate::ir::ScalarDomain::Enum(name),
            width,
            ..
        } = &layout.kind
        {
            let (_, table) = table(name)?;
            let table = self.lookup(table, *width);
            return Some(rest.iter().fold(first, |left, &right| {
                let index = self.cell(left, right);
                let kind = ProcessValueKind::TableLookup { table, index };
                push_laid_out(self.context.process_ir, self.span, kind, shape.clone())
            }));
        }
        if let Some(codes) = ArrayCodes::of(layout, &design.logic_encodings) {
            let (encoding, table) = table(&codes.element)?;
            return rest.iter().try_fold(first, |left, &right| {
                let whole = [left, right];
                let input = |value| Elementwise::input(value, every_code(encoding));
                let operands = [&input(left), &input(right)];
                let expression = Elementwise::binary(table, operands, whole, encoding);
                let inputs: Vec<ProcessValueId> = expression.inputs().copied().collect();
                let inputs: Vec<&ProcessValueId> = inputs.iter().collect();
                let mut planes = ProcessPlanes {
                    context: &mut *self.context,
                    width: codes.width,
                    span: self.span,
                };
                let layout = codes.interleaved();
                let operand = interleaved_codes(&mut planes, &expression, &inputs, &layout)?;
                let kind = ProcessValueKind::RawResize { operand };
                let ir = &mut *self.context.process_ir;
                Some(push_laid_out(ir, self.span, kind, shape.clone()))
            });
        }
        let LayoutKind::Packed {
            field: 1,
            element_enum: Some(name),
            ..
        } = &layout.kind
        else {
            return None;
        };
        table(name)?;
        Some(rest.iter().fold(first, |left, &right| {
            let kind = ProcessValueKind::Binary {
                operation: ProcessBinaryOp::Resolve,
                left,
                right,
            };
            push_laid_out(self.context.process_ir, self.span, kind, shape.clone())
        }))
    }

    /// The table of codes `width` bits wide, one for each two a [`Self::cell`]
    /// numbers.
    fn lookup(
        &mut self,
        table: &std::collections::HashMap<(u64, u64), u64>,
        width: u32,
    ) -> LookupTableId {
        let values = (0..256)
            .map(|cell| table.get(&(cell / 16, cell % 16)).copied().unwrap_or(0))
            .collect();
        let table = LookupTable {
            element_width: width,
            values,
        };
        let known = self.tables.iter().position(|known| *known == table);
        LookupTableId(known.unwrap_or_else(|| {
            self.tables.push(table);
            self.tables.len() - 1
        }))
    }

    /// The number of two codes below 16 side by side.
    fn cell(&mut self, left: Place, right: Place) -> ProcessValueId {
        use crate::ir::logic_planes::PlaneOps;
        let mut planes = ProcessPlanes {
            context: &mut *self.context,
            width: 8,
            span: self.span,
        };
        let row = planes.shl(&left, 4);
        let column = planes.fit(&right);
        planes.or(&row, &column)
    }
}

//! Companion-plane reconstruction without canonical-to-expression round trips.

use super::*;
use crate::ir::storage::{CODE_GROUPS, GROUPS};

/// The value plane as it is stored, by the read of it as a number.
type StoredPlanes = HashMap<ProcessValueId, ProcessValueId>;

/// What no value has been rebuilt as yet.
const UNMAPPED: ProcessValueId = ProcessValueId(u32::MAX);

/// The order to rebuild `values` in: each after what it reads. That is the
/// order they are in, but for a computed operand's codes (`(a or b) != a`),
/// which propagation built after the comparison or element read that tests
/// them: those are taken up, with what they read, before it.
fn reconstruction_order(
    values: &[ProcessValue],
    computed: &HashMap<ProcessValueId, ComputedCodes>,
    explicit_meta: &HashMap<ProcessValueId, ExplicitMeta>,
) -> Vec<usize> {
    if computed.is_empty() {
        return (0..values.len()).collect();
    }
    // The root of the chain of slices `base` heads, as the rebuild finds it.
    let slice_root = |mut root: ProcessValueId| {
        while let ProcessValueKind::BitSlice { base, high, low } = &values[root.0 as usize].kind {
            if high < low {
                break;
            }
            root = *base;
        }
        root
    };
    let reads = |index: usize| {
        let kind = &values[index].kind;
        let mut reads = crate::ir::process::process_value_dependencies(kind);
        match kind {
            ProcessValueKind::MetaCompare { operands, .. } => {
                reads.extend(
                    operands
                        .iter()
                        .filter_map(|operand| Some(computed.get(operand)?.codes)),
                );
            }
            ProcessValueKind::BitSlice { base, .. } => {
                let root = slice_root(*base);
                reads.extend(computed.get(&root).map(|codes| codes.codes));
                if let Some(ExplicitMeta {
                    meta: Expr::Canonical { value, .. },
                    ..
                }) = explicit_meta.get(&root)
                {
                    reads.push(*value);
                }
            }
            _ => {}
        }
        reads
    };
    let mut done = vec![false; values.len()];
    let mut order = Vec::with_capacity(values.len());
    for start in 0..values.len() {
        if done[start] {
            continue;
        }
        done[start] = true;
        let mut stack = vec![(start, reads(start), 0)];
        while let Some((index, operands, next)) = stack.last_mut() {
            match operands.get(*next) {
                Some(operand) => {
                    *next += 1;
                    let operand = operand.0 as usize;
                    if !done[operand] {
                        done[operand] = true;
                        stack.push((operand, reads(operand), 0));
                    }
                }
                None => {
                    order.push(*index);
                    stack.pop();
                }
            }
        }
    }
    order
}

impl SourceValues {
    /// Move dependencies once, then append any new guards after their operands.
    /// Unchanged nodes retain their entire format, including non-digital forms.
    pub(in crate::ir::lower) fn reconstruct_metavalues(
        &mut self,
        meta_of: &HashMap<u32, u32>,
        elems: &HashMap<u32, u32>,
        encodings: &HashMap<u32, LogicEncoding>,
        default_encoding: Option<&LogicEncoding>,
        computed: &HashMap<ProcessValueId, ComputedCodes>,
        layouts: &HashMap<u32, SourceLayout>,
    ) -> Vec<ProcessValueId> {
        let SourceValues {
            ir: mut old,
            explicit_meta,
            raw_bits,
            holds,
            ..
        } = std::mem::take(self);
        let order = reconstruction_order(&old.values, computed, &explicit_meta);
        let mut mapped = vec![UNMAPPED; old.values.len()];
        let mut values: Vec<Option<ProcessValue>> = old.values.into_iter().map(Some).collect();
        // Element reads now carrying their whole value (discriminant).
        let mut elements = HashSet::new();
        // Pre-remap root of each non-reversed BitSlice chain, so nested slices
        // (`x[7..4][0]`) find the underlying signal, computed, or literal plane.
        let mut slice_origins: HashMap<ProcessValueId, ProcessValueId> = HashMap::new();
        // Each signal plane's unknown test, built once for every comparison
        // reading it (a 128-element operand is ~1400 nodes per test).
        let mut unknown_tests = HashMap::new();
        // The value plane as it is stored, of each one read as a number.
        let mut stored = StoredPlanes::new();
        for index in order {
            let mut value = values[index].take().expect("each value is rebuilt once");
            // An element of a value with a literal's companion (`"01--"[0]`
            // inside a function) reads it, as an element of a signal reads
            // the signal's companion.
            // A comparison's operands before remapping, to find a computed
            // operand's companion.
            let slice_root = match &value.kind {
                ProcessValueKind::BitSlice { base, high, low } => {
                    let root = slice_origins.get(base).copied().unwrap_or(*base);
                    if high >= low {
                        slice_origins.insert(ProcessValueId(index as u32), root);
                    }
                    Some(root)
                }
                _ => None,
            };
            let original_operands = match &value.kind {
                ProcessValueKind::MetaCompare { operands, .. } => operands.clone(),
                ProcessValueKind::BitSlice { .. } => slice_root.into_iter().collect(),
                _ => Vec::new(),
            };
            let explicit_base = slice_root.and_then(|root| {
                let explicit = explicit_meta.get(&root)?;
                let Expr::Canonical { value: meta, .. } = explicit.meta else {
                    return None;
                };
                Some((mapped[meta.0 as usize], explicit.elements))
            });
            crate::ir::process::remap_process_value_dependencies(&mut value.kind, |child| {
                let child = mapped[child.0 as usize];
                assert!(child != UNMAPPED, "source operands precede their users");
                child
            });
            let layout = old.value_layouts.get_mut(index).and_then(Option::take);
            crate::ir::process::remap_process_value_bindings(&mut value.kind, |child| {
                (mapped.get(child.0 as usize).copied()).filter(|child| *child != UNMAPPED)
            });
            let span = value.span;
            let raw_bit = raw_bits.contains(&ProcessValueId(index as u32));
            // What is of the stored plane reads that, not the number: an
            // element, and a slice of a signal, which is a number once cut.
            match &mut value.kind {
                ProcessValueKind::BitSlice {
                    base: operand,
                    high,
                    low,
                } => {
                    let plane = stored.get(operand).copied().filter(|plane| {
                        let signal = &self.ir.values[plane.0 as usize].kind;
                        high == low || matches!(signal, ProcessValueKind::Signal { .. })
                    });
                    *operand = plane.unwrap_or(*operand);
                }
                ProcessValueKind::RawResize { operand } if raw_bit => {
                    *operand = stored.get(operand).copied().unwrap_or(*operand);
                }
                _ => {}
            }
            if let ProcessValueKind::MetaCompare {
                not_equal,
                operands,
                inner,
            } = &value.kind
            {
                let unknown = self.comparison_unknown(
                    operands,
                    &original_operands,
                    (computed, &mapped, &stored),
                    span,
                    meta_of,
                    elems,
                    encodings,
                    &mut unknown_tests,
                );
                value.kind = match unknown {
                    Some(unknown) if *not_equal => ProcessValueKind::Binary {
                        operation: ProcessBinaryOp::Or,
                        left: *inner,
                        right: unknown,
                    },
                    Some(unknown) => {
                        let definite = self.meta_not(unknown, span);
                        ProcessValueKind::Binary {
                            operation: ProcessBinaryOp::And,
                            left: *inner,
                            right: definite,
                        }
                    }
                    None => ProcessValueKind::RawResize { operand: *inner },
                };
                mapped[index] = self.push_node(value, layout);
                continue;
            }
            // A function returning an element read (`fn top(x: unsigned) ->
            // Logic { return x[4]; }`) returns the element's whole value now,
            // not the one bit its operand's layout describes: it takes its
            // declared result's layout, and is an element read itself.
            let element_call = match &value.kind {
                ProcessValueKind::InlineCall { operand, source } if elements.contains(operand) => {
                    Some(source.result_layout.clone())
                }
                _ => None,
            };
            let layout = match &element_call {
                Some(result_layout) => result_layout.clone(),
                None => layout,
            };
            let original = self.push_node(value, layout);
            // A checked mux selects whole enum elements, not their former value bits.
            let element_selection = matches!(
                self.ir.values[original.0 as usize].kind,
                ProcessValueKind::Select { then_value, else_value, .. }
                    if elements.contains(&then_value) || elements.contains(&else_value)
            );
            if element_call.is_some() || element_selection {
                elements.insert(original);
            }
            if raw_bit {
                self.raw_bits.insert(original);
            }
            // A vector with a companion, read as a number: an element counts
            // as its value, which is not the lowest bit of every code.
            let high = match self.ir.values[original.0 as usize].kind {
                ProcessValueKind::BitSlice { high, low, .. } if high > low && !raw_bit => high,
                _ => 0,
            };
            let plane = match self.ir.values[original.0 as usize].kind {
                ProcessValueKind::BitSlice { base, low, .. } if high > low => Some((base, low)),
                ProcessValueKind::Signal { .. }
                    if !holds.contains(&ProcessValueId(index as u32)) =>
                {
                    Some((original, 0))
                }
                _ => None,
            };
            let number = plane.and_then(|(signal, low)| {
                let (companion, meta) = self.meta_companion(signal, span, meta_of)?;
                let (encoding, &elements) = (encodings.get(&companion)?, elems.get(&companion)?);
                let read = (self.reference(original), self.reference(meta));
                // A slice may reach past the elements there are, and reads
                // zeros there (`integer(v)` is `v[63..0]`).
                let (width, sliced, meta) = match signal == original {
                    true => (elements, elements, read.1),
                    false => {
                        let sliced = high.checked_sub(low)? + 1;
                        let high = high.min(elements.checked_sub(1)?);
                        let range = (high, low.min(high));
                        let meta = self.companion_slice(&read.1, GROUPS, elements, range, span);
                        (high.checked_sub(low)? + 1, sliced, meta)
                    }
                };
                let number = self.number_plane(&read.0, &meta, width, encoding, span);
                let number = match sliced > width {
                    true => self.at_width(&number, sliced, span),
                    false => number,
                };
                Some(self.append(&number, span, None))
            });
            if let Some(number) = number {
                self.ir.values[number.0 as usize].ty =
                    self.ir.values[original.0 as usize].ty.clone();
                // A read of a signal is the number its declaration says, signed
                // or not; the read itself need not carry that.
                let declared = match &self.ir.values[original.0 as usize].kind {
                    ProcessValueKind::Signal { signals, .. } => {
                        signals.first().and_then(|signal| layouts.get(&signal.0))
                    }
                    _ => None,
                };
                self.ir.value_layouts[number.0 as usize] = self.ir.value_layouts
                    [original.0 as usize]
                    .clone()
                    .or_else(|| declared.cloned());
                stored.insert(number, original);
                mapped[index] = number;
                continue;
            }
            // A one-bit resize of an element read (a function's argument or
            // return passing it through) was a no-op on the value bit; on the
            // whole value it would cut the metavalue back off.
            if let ProcessValueKind::RawResize { operand } =
                self.ir.values[original.0 as usize].kind
            {
                if elements.contains(&operand)
                    && self.ir.values[original.0 as usize].bit_width == Some(1)
                {
                    mapped[index] = operand;
                    continue;
                }
            }
            let element_read = matches!(
                self.ir.values[original.0 as usize].kind,
                ProcessValueKind::BitSlice { high, low, .. } if high == low
            );
            let replacement = match self.ir.values[original.0 as usize].kind {
                ProcessValueKind::Binary {
                    operation:
                        ProcessBinaryOp::Eq
                        | ProcessBinaryOp::Ne
                        | ProcessBinaryOp::Lt
                        | ProcessBinaryOp::Le
                        | ProcessBinaryOp::Gt
                        | ProcessBinaryOp::Ge
                        | ProcessBinaryOp::SignedLt
                        | ProcessBinaryOp::SignedLe
                        | ProcessBinaryOp::SignedGt
                        | ProcessBinaryOp::SignedGe,
                    left,
                    right,
                } => self
                    .comparison_unknown(
                        &[left, right],
                        &[],
                        (computed, &mapped, &stored),
                        span,
                        meta_of,
                        elems,
                        encodings,
                        &mut unknown_tests,
                    )
                    .map(|condition| {
                        let zero = self.meta_number(0, span);
                        ProcessValueKind::Select {
                            condition,
                            then_value: zero,
                            else_value: original,
                        }
                    }),
                ProcessValueKind::BitSlice {
                    mut base,
                    high,
                    mut low,
                } if high == low && !raw_bit => {
                    while let ProcessValueKind::BitSlice {
                        base: outer_base,
                        high: outer_high,
                        low: outer_low,
                    } = self.ir.values[base.0 as usize].kind
                    {
                        if outer_high < outer_low {
                            break;
                        }
                        base = stored.get(&outer_base).copied().unwrap_or(outer_base);
                        low += outer_low;
                    }
                    // Static and checked-shift reads share the same reconstruction.
                    // A RawResize between slice and shift remains a typed boundary.
                    let (signal, offset) = match self.ir.values[base.0 as usize].kind {
                        ProcessValueKind::Binary {
                            operation: ProcessBinaryOp::Shr,
                            left,
                            right,
                        } if low == 0 => (left, Some(right)),
                        _ => (base, None),
                    };
                    // A computed vector's element reads the companion built
                    // for it during propagation.
                    let computed_base = offset
                        .is_none()
                        .then(|| computed.get(original_operands.first()?))
                        .flatten()
                        .map(|codes| {
                            let whole = mapped[codes.codes.0 as usize];
                            (whole, codes.elements, codes.encoding.as_ref())
                        });
                    let width = |companion| elems.get(&companion).copied();
                    let signal = stored.get(&signal).copied().unwrap_or(signal);
                    // A signal's companion is as it is stored; another has
                    // the codes whole. Either is of a logic encoding.
                    self.meta_companion(signal, span, meta_of)
                        .and_then(|(companion, meta)| {
                            encodings.get(&companion)?;
                            Some((meta, width(companion)?, GROUPS))
                        })
                        .or_else(|| {
                            let explicit =
                                explicit_base.map(|(meta, elements)| (meta, elements, None));
                            let (meta, elements, encoding) = explicit.or(computed_base)?;
                            encoding.or(default_encoding)?;
                            Some((meta, elements, CODE_GROUPS))
                        })
                        .map(|(meta, elements, groups)| {
                            let mut meta = self.reference(meta);
                            if let Some(offset) = offset {
                                let offset = self.reference(offset);
                                meta = self.companion_shift(
                                    BinOp::Shr,
                                    &meta,
                                    (groups, elements),
                                    &offset,
                                    span,
                                );
                            }
                            let index = if offset.is_some() { 0 } else { low };
                            let range = (index, index);
                            let meta = self.companion_slice(&meta, groups, elements, range, span);
                            let code = if groups == CODE_GROUPS {
                                meta
                            } else {
                                // A shifted read is of the number: the
                                // stored plane is shifted as it was.
                                let bit = match offset {
                                    Some(offset) => {
                                        let plane = self.reference(signal);
                                        let offset = self.reference(offset);
                                        let shifted =
                                            self.binary(BinOp::Shr, &plane, &offset, span);
                                        self.raw_slice(&shifted, 0, 0, span)
                                    }
                                    None => self.reference(original),
                                };
                                self.element_code(&bit, &meta, span)
                            };
                            let code = self.append(&code, span, None);
                            self.ir.values[code.0 as usize].kind.clone()
                        })
                }
                _ => None,
            };
            let result = if let Some(kind) = replacement {
                let node = &self.ir.values[original.0 as usize];
                let value = ProcessValue {
                    span: node.span,
                    ty: node.ty.clone(),
                    bit_width: node.bit_width,
                    kind,
                };
                let layout = self.ir.value_layouts[original.0 as usize].clone();
                let replaced = self.push_node(value, layout);
                if element_read {
                    elements.insert(replaced);
                }
                replaced
            } else {
                original
            };
            mapped[index] = result;
        }
        self.bind_uncomputed_numbers(stored);
        for (value, mut explicit) in explicit_meta {
            self.remap_expression(&mut explicit.meta, &mapped);
            self.set_explicit_meta(mapped[value.0 as usize], explicit);
        }
        self.holds = holds.iter().map(|id| mapped[id.0 as usize]).collect();
        mapped
    }

    /// A binding of a read shows the number it is read as. Where nothing
    /// computes that number, every consumer reading the value plane as it
    /// is stored (a slice of it), the binding shows that plane instead.
    fn bind_uncomputed_numbers(&mut self, stored: StoredPlanes) {
        let mut computed = HashSet::new();
        for value in &self.ir.values {
            crate::ir::process::for_each_process_value_dependency(&value.kind, |id| {
                computed.insert(id);
            });
        }
        let planes: StoredPlanes = stored
            .into_iter()
            .filter(|(number, _)| !computed.contains(number))
            .collect();
        if planes.is_empty() {
            return;
        }
        for value in &mut self.ir.values {
            crate::ir::process::remap_process_value_bindings(&mut value.kind, |child| {
                Some(planes.get(&child).copied().unwrap_or(child))
            });
        }
    }

    fn meta_kind(&mut self, kind: ProcessValueKind, span: crate::diag::Span) -> ProcessValueId {
        self.push_node(
            ProcessValue {
                span,
                ty: None,
                bit_width: None,
                kind,
            },
            None,
        )
    }

    fn meta_number(&mut self, number: u64, span: crate::diag::Span) -> ProcessValueId {
        self.meta_kind(
            ProcessValueKind::Number(ProcessNumber::Integer(vec![number])),
            span,
        )
    }

    fn meta_binary(
        &mut self,
        operation: ProcessBinaryOp,
        left: ProcessValueId,
        right: ProcessValueId,
        span: crate::diag::Span,
    ) -> ProcessValueId {
        self.meta_kind(
            ProcessValueKind::Binary {
                operation,
                left,
                right,
            },
            span,
        )
    }

    fn meta_not(&mut self, value: ProcessValueId, span: crate::diag::Span) -> ProcessValueId {
        let zero = self.meta_number(0, span);
        self.meta_binary(ProcessBinaryOp::Eq, value, zero, span)
    }

    fn meta_companion(
        &mut self,
        value: ProcessValueId,
        span: crate::diag::Span,
        meta_of: &HashMap<u32, u32>,
    ) -> Option<(u32, ProcessValueId)> {
        let ProcessValueKind::Signal { signals, state } = &self.ir.values[value.0 as usize].kind
        else {
            return None;
        };
        if !matches!(state, ProcessSignalState::Current | ProcessSignalState::Old) {
            return None;
        }
        let [signal] = signals.as_slice() else {
            return None;
        };
        let companion = *meta_of.get(&signal.0)?;
        let kind = ProcessValueKind::Signal {
            signals: vec![SignalId(companion)],
            state: *state,
        };
        Some((companion, self.meta_kind(kind, span)))
    }

    #[allow(clippy::too_many_arguments)]
    fn comparison_unknown(
        &mut self,
        operands: &[ProcessValueId],
        original: &[ProcessValueId],
        (computed, mapped, stored): (
            &HashMap<ProcessValueId, ComputedCodes>,
            &[ProcessValueId],
            &StoredPlanes,
        ),
        span: crate::diag::Span,
        meta_of: &HashMap<u32, u32>,
        elems: &HashMap<u32, u32>,
        encodings: &HashMap<u32, LogicEncoding>,
        tests: &mut HashMap<(SignalId, ProcessSignalState), ProcessValueId>,
    ) -> Option<ProcessValueId> {
        let mut result = None;
        for (position, &operand) in operands.iter().enumerate() {
            let operand = stored.get(&operand).copied().unwrap_or(operand);
            let key = match &self.ir.values[operand.0 as usize].kind {
                ProcessValueKind::Signal { signals, state } if signals.len() == 1 => {
                    Some((signals[0], *state))
                }
                _ => None,
            };
            let unknown = match key.and_then(|key| tests.get(&key)) {
                Some(&unknown) => unknown,
                None => {
                    let companion = match self.meta_companion(operand, span, meta_of) {
                        Some((companion, meta)) => {
                            let elements = elems.get(&companion).copied().unwrap_or(0);
                            Some((meta, elements, encodings.get(&companion), false))
                        }
                        None => (original.get(position))
                            .and_then(|operand| computed.get(operand))
                            .map(|codes| {
                                let whole = mapped[codes.codes.0 as usize];
                                (whole, codes.elements, codes.encoding.as_ref(), true)
                            }),
                    };
                    let Some((meta, elements, encoding, whole)) = companion else {
                        continue;
                    };
                    let unknown = match encoding {
                        Some(encoding) => {
                            let mut meta = self.reference(meta);
                            // A computed operand has its codes whole.
                            if whole {
                                meta = self.stored_of(&meta, elements, span).1;
                            }
                            let unknown = self.unknown_elements(&meta, elements, encoding, span);
                            self.append(&unknown, span, None)
                        }
                        None => self.meta_number(0, span),
                    };
                    if let Some(key) = key {
                        tests.insert(key, unknown);
                    }
                    unknown
                }
            };
            result = Some(match result {
                Some(previous) => self.meta_binary(ProcessBinaryOp::Or, previous, unknown, span),
                None => unknown,
            });
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconstruction_moves_unprojectable_nodes_and_retains_full_formats() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 10..20);
        let mut arena = SourceValues::default();
        let base = arena.import_test_fragment(&Expr::Current(SignalId(0)), span, None);
        let index = arena.import_test_fragment(&Expr::Const(1), span, None);
        let value = ProcessValue {
            span,
            ty: Some(crate::types::Ty::Integer),
            bit_width: Some(4),
            kind: ProcessValueKind::Index { base, index },
        };
        let layout = SourceLayout {
            span,
            kind: LayoutKind::Scalar {
                width: 4,
                domain: ScalarDomain::Integer,
                nominal: Some("integer".into()),
                owner: None,
                value_range: Some((-8, 7)),
            },
        };
        let root = arena.push_node(value.clone(), Some(layout.clone()));
        let before = arena.ir.values.clone();
        let mapped = arena.reconstruct_metavalues(
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            None,
            &HashMap::new(),
            &HashMap::new(),
        );
        assert_eq!(arena.ir.values, before);
        assert_eq!(mapped[root.0 as usize], root);
        assert_eq!(arena.ir.value_layouts[root.0 as usize], Some(layout));
        assert_eq!(arena.reads[root.0 as usize].as_ref(), &[SignalId(0)]);
        assert!(arena.ir.validate(1).is_empty());
    }

    fn evaluate(expression: &Expr, frames: &[[u64; 3]; 2]) -> u64 {
        match expression {
            Expr::Const(value) => *value,
            Expr::Current(signal) => frames[0][signal.0 as usize],
            Expr::Old(signal) => frames[1][signal.0 as usize],
            Expr::Slice { base, hi, lo } => {
                (evaluate(base, frames) >> lo) & ((1 << (hi - lo + 1)) - 1)
            }
            Expr::Binary { op, lhs, rhs } => {
                let left = evaluate(lhs, frames);
                let right = evaluate(rhs, frames);
                match op {
                    BinOp::And => left & right,
                    BinOp::Or => left | right,
                    BinOp::Xor => left ^ right,
                    BinOp::Add => left.wrapping_add(right),
                    BinOp::Mul => left.wrapping_mul(right),
                    BinOp::Shl => left.checked_shl(right as u32).unwrap_or(0),
                    BinOp::Shr => left.checked_shr(right as u32).unwrap_or(0),
                    BinOp::Eq => u64::from(left == right),
                    BinOp::Ne => u64::from(left != right),
                    BinOp::SLt => u64::from((left as i64) < (right as i64)),
                    _ => panic!("unexpected test operation: {op:?}"),
                }
            }
            Expr::Select { cond, then, els } => evaluate(
                if evaluate(cond, frames) != 0 {
                    then
                } else {
                    els
                },
                frames,
            ),
            Expr::CheckedIndex { index, valid, .. } => {
                assert_ne!(evaluate(valid, frames), 0);
                evaluate(index, frames)
            }
            _ => panic!("unexpected test expression: {expression:?}"),
        }
    }

    #[test]
    fn selected_elements_keep_discriminants_but_raw_selections_keep_bits() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 10..20);
        // Codes as they are stored: `'0'` and `'1'` are 0 and 1, and the
        // lowest bit of any other is its value bit.
        let encoding = LogicEncoding {
            value_bits: [(0, false), (1, true), (10, false), (13, true)].into(),
            binary: [0, 1].into(),
            ..Default::default()
        };
        for raw in [false, true] {
            let mut arena = SourceValues::default();
            let signal = arena.signal(SignalId(0), ProcessSignalState::Current, span);
            let index =
                arena.checked_index(&Expr::Current(SignalId(2)), &Expr::Const(1), 0, 1, span);
            let mut selected = Expr::Const(0);
            for label in [1, 0] {
                let condition = arena.binary(BinOp::Eq, &index, &Expr::Const(label), span);
                let element = if raw {
                    arena.raw_slice(&signal, label as u32, label as u32, span)
                } else {
                    arena.slice(&signal, label as u32, label as u32, span)
                };
                selected = arena.select(&condition, &element, &selected, span);
            }
            let root = arena.bind_layout(
                &selected,
                SourceLayout {
                    span,
                    kind: LayoutKind::Scalar {
                        width: 1,
                        domain: ScalarDomain::Bits,
                        nominal: None,
                        owner: None,
                        value_range: None,
                    },
                },
                span,
            );
            let mapped = arena.reconstruct_metavalues(
                &[(0, 1)].into(),
                &[(1, 2)].into(),
                &[(1, encoding.clone())].into(),
                None,
                &HashMap::new(),
                &HashMap::new(),
            );
            let root = mapped[root.0 as usize];
            assert_eq!(
                matches!(
                    arena.ir.values[root.0 as usize].kind,
                    ProcessValueKind::RawResize { .. }
                ),
                raw,
                "only a reconstructed element selection outgrows its one-bit binding"
            );
            let expression =
                crate::ir::derive::materialize_digital_expression(&arena.ir, root).unwrap();
            for left in [0, 1, 10, 13] {
                for right in [0, 1, 10, 13] {
                    let (value, companion) = encoding.packed(&[left, right]);
                    for index in 0..2 {
                        let code = if index == 0 { left } else { right };
                        let expected = if raw { code & 1 } else { code };
                        let frame = [value[0], companion[0], index];
                        assert_eq!(evaluate(&expression, &[frame, frame]), expected);
                    }
                }
            }
            assert!(arena.ir.validate(3).is_empty());
        }
    }
}

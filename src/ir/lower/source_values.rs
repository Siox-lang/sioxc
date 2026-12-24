//! Shared source-value bindings and dependency-ordered representation rewrites.
//!
//! This uses the canonical Process arena during hardware normalization. A
//! shallow expression is only one node plus child handles, not a second tree.

use super::*;
use crate::ir::storage::code_words;
use std::sync::Arc;

mod build;
mod node;
#[cfg(test)]
pub(crate) use node::digital_expression;

/// The companion a value has of its own, whatever its operands' say.
#[derive(Clone)]
pub(super) struct ExplicitMeta {
    pub(super) elements: u32,
    pub(super) meta: Expr,
}

impl ExplicitMeta {
    /// That of elements with these codes, the lowest first.
    pub(super) fn of(codes: &[u64]) -> Self {
        Self {
            elements: codes.len() as u32,
            meta: words_const(code_words(codes)),
        }
    }
}

#[derive(Default)]
pub(super) struct SourceValues {
    pub(super) ir: ProcessIr,
    reads: Vec<Arc<[SignalId]>>,
    /// The one shared empty read set, so a constant costs a pointer.
    no_reads: Option<Arc<[SignalId]>>,
    pub(super) real: HashMap<ProcessValueId, bool>,
    pub(super) coerced_real: HashMap<ProcessValueId, Expr>,
    /// Explicit literal planes survive a captured argument without retaining
    /// its syntax. Computed planes still follow arena dependencies normally.
    pub(super) explicit_meta: HashMap<ProcessValueId, ExplicitMeta>,
    widths_checked: usize,
}

impl SourceValues {
    pub(super) fn set_explicit_meta(&mut self, value: ProcessValueId, mut explicit: ExplicitMeta) {
        let span = self.ir.values[value.0 as usize].span;
        let meta = self.append(&explicit.meta, span, None);
        explicit.meta = self.reference(meta);
        self.explicit_meta.insert(value, explicit);
    }
    /// `value` cut or zero-extended to `width` bits, whatever its own are.
    pub(super) fn at_width(&mut self, value: &Expr, width: u32, span: crate::diag::Span) -> Expr {
        let operand = self.append(value, span, None);
        let value = self.push_node(
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(width),
                kind: ProcessValueKind::RawResize { operand },
            },
            None,
        );
        self.reference(value)
    }

    pub(super) fn reference(&self, id: ProcessValueId) -> Expr {
        Expr::Canonical {
            value: id,
            reads: self.reads[id.0 as usize].clone(),
        }
    }

    fn child(&self, id: ProcessValueId) -> Result<Expr, String> {
        match self.ir.values[id.0 as usize].kind {
            // A literal carrying an explicit companion (`"ZZZZ"` in an `if`
            // branch) keeps its identity, which the companion is keyed by:
            // inlined as a bare constant, its metavalues read as clean.
            ProcessValueKind::Number(_) if self.explicit_meta.contains_key(&id) => {
                Ok(self.reference(id))
            }
            ProcessValueKind::Number(_)
            | ProcessValueKind::Char(_)
            | ProcessValueKind::Signal { .. }
            | ProcessValueKind::Invalid => node::digital_node(&self.ir, id, |_| unreachable!()),
            _ => Ok(self.reference(id)),
        }
    }

    pub(super) fn node(&self, id: ProcessValueId) -> Expr {
        node::digital_node(&self.ir, id, |child| self.child(child))
            .expect("source hardware values use digital arena operations")
    }

    pub(super) fn append(
        &mut self,
        expression: &Expr,
        span: crate::diag::Span,
        ty: Option<crate::types::Ty>,
    ) -> ProcessValueId {
        // Compound source values are constructed by arena operations, never
        // recursively imported here. A captured ID keeps its existing format.
        let kind = match expression {
            Expr::Canonical { value, .. } => return *value,
            Expr::Const(value) => ProcessValueKind::Number(ProcessNumber::Integer(vec![*value])),
            Expr::WideConst(words) => {
                ProcessValueKind::Number(ProcessNumber::Integer(words.clone()))
            }
            Expr::Real(value) => ProcessValueKind::Number(ProcessNumber::Real(value.to_bits())),
            Expr::Logic(character) => ProcessValueKind::Char(*character),
            Expr::Current(signal) | Expr::Old(signal) | Expr::Event(signal) => {
                ProcessValueKind::Signal {
                    signals: vec![*signal],
                    state: match expression {
                        Expr::Old(_) => ProcessSignalState::Old,
                        Expr::Event(_) => ProcessSignalState::Event,
                        _ => ProcessSignalState::Current,
                    },
                }
            }
            Expr::Unknown => ProcessValueKind::Invalid,
            _ => panic!("compound source values must be constructed in the canonical arena"),
        };
        self.push_node(
            ProcessValue {
                span,
                ty,
                bit_width: None,
                kind,
            },
            None,
        )
    }

    /// Import only handcrafted test/oracle fixtures, never a source expression.
    #[cfg(test)]
    pub(super) fn import_test_fragment(
        &mut self,
        expression: &Expr,
        span: crate::diag::Span,
        ty: Option<crate::types::Ty>,
    ) -> ProcessValueId {
        let first = self.ir.values.len();
        let id = self.ir.import_test_fragment(expression, span);
        if id.0 as usize >= first {
            self.ir.values[id.0 as usize].ty = ty;
        }
        self.record_reads(first);
        id
    }

    /// Append an already constructed canonical node with its exact format.
    pub(super) fn push_node(
        &mut self,
        value: ProcessValue,
        layout: Option<SourceLayout>,
    ) -> ProcessValueId {
        let id = ProcessValueId(self.ir.values.len() as u32);
        self.ir.values.push(value);
        self.ir.value_layouts.resize(self.ir.values.len(), None);
        self.ir.value_layouts[id.0 as usize] = layout;
        self.record_reads(id.0 as usize);
        id
    }

    fn record_reads(&mut self, first: usize) {
        for index in first..self.ir.values.len() {
            let node = &self.ir.values[index];
            let reads = if let ProcessValueKind::Signal { signals, .. } = &node.kind {
                Arc::from(signals.as_slice())
            } else {
                // A node reading through at most one distinct operand set
                // shares that set; only a real union is copied.
                let mut shared: Option<&Arc<[SignalId]>> = None;
                let mut union = false;
                super::super::process::for_each_process_value_dependency(
                    &node.kind,
                    |dependency| {
                        let operand = &self.reads[dependency.0 as usize];
                        match shared {
                            _ if operand.is_empty() => {}
                            None => shared = Some(operand),
                            Some(set) if Arc::ptr_eq(set, operand) => {}
                            Some(_) => union = true,
                        }
                    },
                );
                match (shared, union) {
                    (Some(set), false) => Arc::clone(set),
                    (None, _) => Arc::clone(self.no_reads.get_or_insert_with(|| Arc::from([]))),
                    (Some(_), true) => {
                        let mut seen = HashSet::new();
                        let mut reads = Vec::new();
                        super::super::process::for_each_process_value_dependency(
                            &node.kind,
                            |dependency| {
                                for &signal in self.reads[dependency.0 as usize].iter() {
                                    if seen.insert(signal) {
                                        reads.push(signal);
                                    }
                                }
                            },
                        );
                        reads.into()
                    }
                }
            };
            self.reads.push(reads);
        }
    }

    pub(super) fn binary(
        &mut self,
        operation: BinOp,
        lhs: &Expr,
        rhs: &Expr,
        span: crate::diag::Span,
    ) -> Expr {
        let left = self.append(lhs, span, None);
        let right = self.append(rhs, span, None);
        let id = self.push_node(
            ProcessValue {
                span,
                ty: None,
                bit_width: None,
                kind: ProcessValueKind::Binary {
                    operation: super::super::process::process_binary_from_digital(operation),
                    left,
                    right,
                },
            },
            None,
        );
        self.reference(id)
    }

    pub(super) fn unary(
        &mut self,
        operation: ProcessUnaryOp,
        rhs: &Expr,
        span: crate::diag::Span,
    ) -> Expr {
        let operand = self.append(rhs, span, None);
        let id = self.push_node(
            ProcessValue {
                span,
                ty: None,
                bit_width: None,
                kind: ProcessValueKind::Unary { operation, operand },
            },
            None,
        );
        self.reference(id)
    }

    /// A typed scalar binding evaluates at its own format before a later
    /// consumer widens it. Otherwise each signed parent adds another bit and
    /// reevaluates the entire alias chain at that changing contextual width.
    fn bind_scalar(
        &mut self,
        operand: ProcessValueId,
        ty: Option<crate::types::Ty>,
        span: crate::diag::Span,
    ) -> ProcessValueId {
        // Already of that type and evaluated at its full format: the
        // boundary would only be another link. A narrower evaluation keeps
        // it (a stride `x * 4` is a 64-bit `integer`, not a table index).
        let value = &self.ir.values[operand.0 as usize];
        if ty.is_some()
            && value.ty == ty
            && value.bit_width.is_some()
            && value.bit_width == ty.as_ref().and_then(crate::types::Ty::bit_width)
        {
            return operand;
        }
        let id = ProcessValueId(self.ir.values.len() as u32);
        self.ir.values.push(ProcessValue {
            span,
            ty,
            bit_width: None,
            kind: ProcessValueKind::RawResize { operand },
        });
        if !self.ir.value_layouts.is_empty() {
            self.ir.value_layouts.push(None);
        }
        self.reads.push(self.reads[operand.0 as usize].clone());
        id
    }

    /// The enum a value bound to a layout holds.
    pub(super) fn enum_of(&self, expression: &Expr) -> Option<String> {
        let Expr::Canonical { value, .. } = expression else {
            return None;
        };
        match &(self.ir.value_layouts.get(value.0 as usize)?.as_ref()?).kind {
            LayoutKind::Scalar {
                domain: ScalarDomain::Enum(name),
                ..
            } => Some(name.clone()),
            _ => None,
        }
    }

    /// Storage-free locals still have a declared representation. Keep that
    /// boundary in the arena, including signed ranges and nominal families.
    fn bind_layout(
        &mut self,
        expression: &Expr,
        layout: SourceLayout,
        span: crate::diag::Span,
    ) -> ProcessValueId {
        if let Expr::Canonical { value, .. } = expression {
            if matches!(
                self.ir.values[value.0 as usize].kind,
                ProcessValueKind::RawResize { .. }
            ) && self
                .ir
                .value_layouts
                .get(value.0 as usize)
                .and_then(Option::as_ref)
                .is_some_and(|bound| bound.kind == layout.kind)
            {
                return *value;
            }
        }
        let operand = self.append(expression, span, None);
        if self.represents(operand, &layout) {
            return operand;
        }
        let id = self.bind_scalar(operand, None, span);
        self.ir.values[id.0 as usize].bit_width = layout.packed_width();
        // A same-width boundary keeps a literal's companion on the node an
        // element read slices (`W[0]` of a constant `"1Z0X"`).
        if self.ir.values[operand.0 as usize].bit_width == layout.packed_width() {
            if let Some(meta) = self.explicit_meta.get(&operand).cloned() {
                self.explicit_meta.insert(id, meta);
            }
        }
        self.ir.value_layouts.resize(self.ir.values.len(), None);
        self.ir.value_layouts[id.0 as usize] = Some(layout);
        id
    }

    /// Whether `operand` already has `layout`'s width and representation, so
    /// a boundary would change nothing: untyped signed integer arithmetic
    /// bound to a plain `integer` (the backend reads such a node as a signed,
    /// checked kernel integer either way). An unsigned-looking node (`Add`, a
    /// slice) keeps its boundary: the layout is what makes it signed. So does
    /// a node with a layout of its own (an inline call's result): the
    /// debugger binds the caller's local at the boundary.
    fn represents(&self, operand: ProcessValueId, layout: &SourceLayout) -> bool {
        let value = &self.ir.values[operand.0 as usize];
        value.bit_width.is_some()
            && value.bit_width == layout.packed_width()
            && self
                .ir
                .value_layouts
                .get(operand.0 as usize)
                .is_none_or(Option::is_none)
            && matches!(value.ty, None | Some(crate::types::Ty::Integer))
            && matches!(
                layout.kind,
                LayoutKind::Scalar {
                    domain: ScalarDomain::Integer,
                    nominal: None,
                    value_range: None,
                    ..
                }
            )
            && matches!(
                value.kind,
                ProcessValueKind::Binary {
                    operation: ProcessBinaryOp::SignedAdd
                        | ProcessBinaryOp::SignedSub
                        | ProcessBinaryOp::SignedMul
                        | ProcessBinaryOp::SignedDiv
                        | ProcessBinaryOp::SignedRem
                        | ProcessBinaryOp::ArithmeticShr,
                    ..
                } | ProcessValueKind::Unary {
                    operation: ProcessUnaryOp::Neg,
                    ..
                }
            )
    }
}

/// A plain array of an enum in a layout.
struct EnumArray {
    /// Where it is, as its leaf is named.
    path: String,
    range: LayoutRange,
    /// The bits each element takes.
    field: u32,
    /// Whether its elements share a register.
    joined: bool,
    /// The vector or struct each element is, for an array of them.
    element: Option<SourceLayout>,
}

/// The value of the element `name` of an array among `fields`: itself, or
/// the leaves under it.
fn composite_element_val(fields: &[(String, Expr)], name: &str) -> Option<Val> {
    if let Some((_, value)) = fields.iter().find(|(field, _)| field == name) {
        return Some(Val::Scalar(value.clone()));
    }
    let leaves: Vec<(String, Expr)> = (fields.iter())
        .filter_map(|(field, value)| {
            let rest = field.strip_prefix(name)?.strip_prefix('.')?;
            Some((rest.to_owned(), value.clone()))
        })
        .collect();
    (!leaves.is_empty()).then_some(Val::Fields(leaves))
}

fn enum_arrays(layout: &SourceLayout, path: String, out: &mut Vec<EnumArray>) {
    match &layout.kind {
        LayoutKind::Packed {
            field,
            family,
            range: Some(range),
            element,
            ..
        } if family.is_empty() => out.push(EnumArray {
            path,
            range: *range,
            field: *field,
            joined: true,
            element: element.as_deref().cloned(),
        }),
        LayoutKind::Array {
            range: Some(range),
            element,
        } => match element.kind {
            LayoutKind::Scalar {
                width,
                domain: ScalarDomain::Enum(_),
                ..
            } => out.push(EnumArray {
                path,
                range: *range,
                field: width,
                joined: false,
                element: None,
            }),
            LayoutKind::Scalar { .. } => {}
            _ => {
                for label in loop_range(range.left, range.right) {
                    enum_arrays(element, format!("{path}[{label}]"), out);
                }
            }
        },
        LayoutKind::Struct { fields, .. } => {
            for field in fields {
                let separator = if path.is_empty() { "" } else { "." };
                let path = format!("{path}{separator}{}", field.name);
                enum_arrays(&field.layout, path, out);
            }
        }
        _ => {}
    }
}

impl Lowering<'_> {
    pub(super) fn source_evaluated_width(&self, expression: &Expr) -> Option<u32> {
        match expression {
            Expr::Current(signal) | Expr::Old(signal) => self.out.signal_width(*signal),
            Expr::Event(_) => Some(1),
            Expr::Const(_) | Expr::Real(_) => Some(64),
            Expr::WideConst(words) => u32::try_from(words.len()).ok()?.checked_mul(64),
            Expr::Slice { hi, lo, .. } => hi.checked_sub(*lo)?.checked_add(1),
            Expr::Canonical { value, .. } => {
                let mut arena = self.source_values.borrow_mut();
                // Appended values are dependency-ordered; share the canonical width rule once.
                for index in arena.widths_checked..arena.ir.values.len() {
                    let width = super::hardware::normalized_value_width(
                        &arena.ir,
                        ProcessValueId(index as u32),
                        &self.out,
                    );
                    arena.ir.values[index].bit_width = width;
                }
                arena.widths_checked = arena.ir.values.len();
                arena.ir.values.get(value.0 as usize)?.bit_width
            }
            _ => None,
        }
    }

    pub(super) fn bind_source_expression(&self, expression: Expr, span: crate::diag::Span) -> Expr {
        let Val::Scalar(expression) = self.bind_source_value(Val::Scalar(expression), span, None)
        else {
            unreachable!()
        };
        expression
    }

    pub(super) fn bind_value_layout(
        &self,
        value: Val,
        layout: SourceLayout,
        span: crate::diag::Span,
    ) -> Val {
        fn leaves(layout: &SourceLayout, prefix: String, out: &mut HashMap<String, SourceLayout>) {
            match &layout.kind {
                LayoutKind::Struct { fields, .. } => {
                    for field in fields {
                        let path = if prefix.is_empty() {
                            field.name.clone()
                        } else {
                            format!("{prefix}.{}", field.name)
                        };
                        leaves(&field.layout, path, out);
                    }
                }
                LayoutKind::Array {
                    range: Some(range),
                    element,
                } => {
                    for index in loop_range(range.left, range.right) {
                        leaves(element, format!("{prefix}[{index}]"), out);
                    }
                }
                _ => {
                    out.insert(prefix, layout.clone());
                }
            }
        }
        let bind = |expression: Expr, layout: SourceLayout| {
            let mut expression = match (&layout.kind, expression) {
                (
                    LayoutKind::Scalar {
                        domain: ScalarDomain::Character,
                        ..
                    },
                    Expr::Logic(character),
                ) => Expr::Const(u64::from(character as u32)),
                (
                    LayoutKind::Scalar {
                        domain: ScalarDomain::Enum(_),
                        owner,
                        ..
                    },
                    Expr::Logic(character),
                ) => owner
                    .and_then(|owner| self.char_disc_of(character, (owner, None)))
                    .map(Expr::Const)
                    .unwrap_or(Expr::Logic(character)),
                (
                    LayoutKind::Scalar {
                        domain: ScalarDomain::Real,
                        ..
                    },
                    expression,
                ) => self.coerce_real(expression, span),
                (_, expression) => expression,
            };
            // Evaluate narrow arithmetic at the storage format before binding
            // its bits; extending an already-wrapped `-3` cannot recover it.
            // Existing signal reads and typed boundaries need no extra mask.
            if matches!(
                layout.kind,
                LayoutKind::Packed { .. }
                    | LayoutKind::Scalar {
                        domain: ScalarDomain::Integer | ScalarDomain::Bits,
                        ..
                    }
            ) {
                if let Some(width) = layout.packed_width() {
                    if self
                        .source_evaluated_width(&expression)
                        .is_none_or(|evaluated| evaluated < width)
                    {
                        expression = self.source_slice(&expression, width - 1, 0, span);
                    }
                }
            }
            let mut arena = self.source_values.borrow_mut();
            let id = arena.bind_layout(&expression, layout, span);
            arena.reference(id)
        };
        match self.fit_packed_leaves(value, &layout, span) {
            Val::Scalar(expression) => Val::Scalar(bind(expression, layout)),
            Val::Fields(fields) => {
                let mut layouts = HashMap::new();
                leaves(&layout, String::new(), &mut layouts);
                Val::Fields(
                    fields
                        .into_iter()
                        .map(|(name, expression)| {
                            let expression = match layouts.remove(&name) {
                                Some(layout) => bind(expression, layout),
                                None => self.bind_source_expression(expression, span),
                            };
                            (name, expression)
                        })
                        .collect(),
                )
            }
        }
    }

    /// A value whose packed arrays come as their elements (`[0]`, `v[1]`), as
    /// constants keep them, with each joined; and one whose elements the layout
    /// keeps apart, split.
    pub(super) fn fit_packed_leaves(
        &self,
        value: Val,
        layout: &SourceLayout,
        span: crate::diag::Span,
    ) -> Val {
        let mut arrays = Vec::new();
        enum_arrays(layout, String::new(), &mut arrays);
        if arrays.is_empty() {
            return value;
        }
        let mut fields = match value {
            Val::Scalar(whole) => vec![(String::new(), whole)],
            Val::Fields(fields) => fields,
        };
        for array in arrays {
            let EnumArray {
                path,
                range,
                field,
                joined,
                element,
            } = array;
            let names: Vec<String> = loop_range(range.left, range.right)
                .into_iter()
                .map(|label| format!("{path}[{label}]"))
                .collect();
            let whole = fields.iter().position(|(name, _)| *name == path);
            // Elements of an array of vectors or structs, each as its field
            // stores it.
            if let (Some(element), None) = (&element, whole) {
                let values: Option<Vec<Val>> = (names.iter())
                    .map(|name| composite_element_val(&fields, name))
                    .collect();
                let Some(values) = values else {
                    continue;
                };
                let stored = (values.iter())
                    .map(|value| self.element_stored(value, element, span))
                    .collect();
                fields.retain(|(name, _)| {
                    !names.iter().any(|element| {
                        name.strip_prefix(element.as_str())
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '[']))
                    })
                });
                fields.push((path, self.join_stored(stored, field, span)));
                continue;
            }
            if let (false, Some(at)) = (joined, whole) {
                let (_, whole) = fields.remove(at);
                let positions = (0..names.len() as u32).rev();
                let words = self.constant_bits(&whole, names.len() as u32 * field);
                fields.extend(names.into_iter().zip(positions).map(|(name, position)| {
                    let part = ElementSpan::one(position, field);
                    let element = match &words {
                        Some(words) => {
                            let at = part.bits().1;
                            let word = words.get(at as usize / 64).copied().unwrap_or(0);
                            Expr::Const((word >> (at % 64)) & (u64::MAX >> (64 - field)))
                        }
                        None => self.packed_elements(&whole, part, span),
                    };
                    (name, element)
                }));
            } else if let (true, None) = (joined, whole) {
                let elements: Vec<Expr> = names
                    .iter()
                    .filter_map(|name| fields.iter().find(|(field, _)| field == name))
                    .map(|(_, element)| element.clone())
                    .collect();
                if elements.len() != names.len() {
                    continue;
                }
                let names: HashSet<String> = names.into_iter().collect();
                fields.retain(|(name, _)| !names.contains(name));
                fields.push((path, self.join_all(elements, field, span)));
            }
        }
        match fields.as_slice() {
            [(name, whole)] if name.is_empty() => Val::Scalar(whole.clone()),
            _ => Val::Fields(fields),
        }
    }

    /// The low `width` bits of a value made of constants by the operations that
    /// join, pick and replace elements, as a function that fills an array
    /// returns it. `None` for any other value.
    pub(super) fn constant_bits(&self, value: &Expr, width: u32) -> Option<Vec<u64>> {
        let count = width.div_ceil(64).max(1) as usize;
        let fit = |mut words: Vec<u64>| {
            words.resize(count, 0);
            if !width.is_multiple_of(64) {
                words[count - 1] &= (1 << (width % 64)) - 1;
            }
            words
        };
        // `words` moved up by `by` bits, or down where it is negative, a
        // word at a time.
        let moved = |words: &[u64], by: i64| {
            let (whole, part) = (by.div_euclid(64), by.rem_euclid(64) as u32);
            let word = |at: i64| (usize::try_from(at).ok()).and_then(|at| words.get(at).copied());
            let out = (0..count as i64)
                .map(|at| {
                    let low = word(at - whole).unwrap_or(0) << part;
                    let high = match part {
                        0 => 0,
                        _ => word(at - whole - 1).unwrap_or(0) >> (64 - part),
                    };
                    low | high
                })
                .collect();
            fit(out)
        };
        match value {
            Expr::Const(word) => Some(fit(vec![*word])),
            Expr::WideConst(words) => Some(fit(words.clone())),
            Expr::Canonical { value: id, .. } => {
                let known = (self.folded_bits.borrow().as_ref())
                    .and_then(|folded| folded.get(&(*id, width)).cloned());
                if let Some(known) = known {
                    return known;
                }
                let node = self.source_node(*id);
                let bits = self.constant_bits(&node, width).or_else(|| {
                    let values = &self.source_values.borrow().ir.values;
                    let number = crate::ir::arena_constant_integer(*id, values)?;
                    (width <= 64).then(|| fit(vec![number as u64]))
                });
                if let Some(folded) = self.folded_bits.borrow_mut().as_mut() {
                    folded.insert((*id, width), bits.clone());
                }
                bits
            }
            Expr::Slice { base, hi, lo } => {
                // A slice of a value of a known width folds all of it, so the
                // slices of one value fold it once where folds are kept.
                let whole = match base.as_ref() {
                    Expr::Canonical { value: id, .. } => {
                        (self.source_values.borrow().ir.values[id.0 as usize].bit_width)
                            .filter(|whole| whole > hi && self.folded_bits.borrow().is_some())
                    }
                    _ => None,
                };
                let base = (whole.and_then(|whole| self.constant_bits(base, whole)))
                    .or_else(|| self.constant_bits(base, hi.checked_add(1)?))?;
                let mut out = moved(&base, -i64::from(*lo));
                // Nothing above the slice's own bits.
                for at in hi.checked_sub(*lo).map_or(0, |bits| bits + 1)..width {
                    out[at as usize / 64] &= !(1 << (at % 64));
                }
                Some(out)
            }
            Expr::Select { cond, then, els } => {
                let taken = self.constant_condition(cond)?;
                self.constant_bits(if taken { then } else { els }, width)
            }
            Expr::Binary {
                op: BinOp::Shl,
                lhs,
                rhs,
            } => {
                let by = u32::try_from(self.constant_expr(rhs)?).ok()?;
                Some(moved(&self.constant_bits(lhs, width)?, i64::from(by)))
            }
            Expr::Binary { op, lhs, rhs } => {
                let join: fn(u64, u64) -> u64 = match op {
                    BinOp::And => |left, right| left & right,
                    BinOp::Or => |left, right| left | right,
                    BinOp::Xor => |left, right| left ^ right,
                    _ => return None,
                };
                let left = self.constant_bits(lhs, width)?;
                let right = self.constant_bits(rhs, width)?;
                Some(
                    left.into_iter()
                        .zip(right)
                        .map(|(l, r)| join(l, r))
                        .collect(),
                )
            }
            _ => None,
        }
    }

    /// Elements of `field` bits joined, the first one highest.
    /// Elements as they are stored, the first highest, each in a field.
    /// Unlike [`Self::join_all`] it keeps what their codes will be.
    pub(super) fn join_stored(
        &self,
        elements: Vec<Expr>,
        field: u32,
        span: crate::diag::Span,
    ) -> Expr {
        elements
            .into_iter()
            .reduce(|higher, next| self.join_elements(&higher, &next, field, span))
            .unwrap_or(Expr::Unknown)
    }

    pub(super) fn join_all(
        &self,
        elements: Vec<Expr>,
        field: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let constant: Option<Vec<u64>> = elements
            .iter()
            .map(|element| self.constant_expr(element).map(|code| code as u64))
            .collect();
        if let Some(codes) = constant.filter(|codes| !codes.is_empty()) {
            return words_const(crate::ir::storage::joined(&codes, field));
        }
        elements
            .into_iter()
            .reduce(|higher, next| self.join_elements(&higher, &next, field, span))
            .unwrap_or(Expr::Unknown)
    }

    pub(super) fn bind_source_value(
        &self,
        value: Val,
        span: crate::diag::Span,
        ty: Option<crate::types::Ty>,
    ) -> Val {
        let mut arena = self.source_values.borrow_mut();
        let mut bind = |expression: Expr, ty: Option<crate::types::Ty>| match expression {
            // The arena's format is authoritative. Inferred hints from generic
            // function syntax must not override an already canonical value.
            Expr::Canonical { .. }
            | Expr::Const(_)
            | Expr::WideConst(_)
            | Expr::Real(_)
            | Expr::Logic(_)
            | Expr::Current(_)
            | Expr::Old(_)
            | Expr::Event(_)
            | Expr::Unknown => expression,
            expression => {
                let mut id = arena.append(&expression, span, ty.clone());
                if matches!(ty, Some(crate::types::Ty::Integer | crate::types::Ty::Real)) {
                    id = arena.bind_scalar(id, ty, span);
                }
                arena.reference(id)
            }
        };
        match value {
            Val::Scalar(expression) => Val::Scalar(bind(expression, ty)),
            Val::Fields(fields) => Val::Fields(
                fields
                    .into_iter()
                    .map(|(name, expression)| (name, bind(expression, None)))
                    .collect(),
            ),
        }
    }

    pub(super) fn source_node(&self, id: ProcessValueId) -> Expr {
        self.source_values.borrow().node(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "compound source values must be constructed in the canonical arena")]
    fn production_binding_rejects_a_private_fragment_even_in_tests() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
        SourceValues::default().append(
            &Expr::Binary {
                op: BinOp::Add,
                lhs: Box::new(Expr::Const(1)),
                rhs: Box::new(Expr::Const(2)),
            },
            span,
            None,
        );
    }

    #[test]
    fn source_operator_nodes_reuse_operand_identities_and_spans() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 4..9);
        let mut arena = SourceValues::default();
        let input = arena.import_test_fragment(&Expr::Current(SignalId(0)), span, None);
        let input = arena.reference(input);
        let product = arena.binary(BinOp::SMul, &input, &input, span);
        let result = arena.unary(ProcessUnaryOp::Neg, &product, span);
        assert!(matches!(
            result,
            Expr::Canonical {
                value: ProcessValueId(2),
                ..
            }
        ));
        assert_eq!(arena.ir.values.len(), 3);
        assert!(matches!(
            arena.ir.values[1].kind,
            ProcessValueKind::Binary {
                operation: ProcessBinaryOp::SignedMul,
                left: ProcessValueId(0),
                right: ProcessValueId(0),
            }
        ));
        assert!(matches!(
            arena.ir.values[2].kind,
            ProcessValueKind::Unary {
                operation: ProcessUnaryOp::Neg,
                operand: ProcessValueId(1),
            }
        ));
        for index in [1, 2] {
            assert_eq!(arena.ir.values[index].span, span);
            assert_eq!(
                arena.ir.values[index].bit_width, None,
                "consumer supplies the width"
            );
            assert_eq!(arena.reads[index].as_ref(), &[SignalId(0)]);
        }
        assert!(arena.ir.validate(1).is_empty());
    }

    #[test]
    fn binding_an_already_typed_alias_does_not_resize_for_a_new_source_span() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
        let layout = SourceLayout {
            span,
            kind: LayoutKind::Packed {
                width: 81,
                field: 1,
                family: "UserWord".to_string(),
                owner: None,
                signed: false,
                range: Some(crate::ir::LayoutRange { left: 80, right: 0 }),
                element_enum: None,
                element: None,
                element_owner: None,
            },
        };
        let mut arena = SourceValues::default();
        let original = arena.bind_layout(&Expr::Const(17), layout.clone(), span);
        let expression = arena.reference(original);
        let mut alias = layout.clone();
        alias.span = crate::diag::Span::new(crate::diag::FileId(0), 10..11);
        let count = arena.ir.values.len();
        assert_eq!(
            arena.bind_layout(&expression, alias.clone(), alias.span),
            original
        );
        assert_eq!(
            arena.ir.values.len(),
            count,
            "no redundant storage boundary"
        );
        for changed in [
            LayoutKind::Packed {
                width: 80,
                field: 1,
                family: "UserWord".to_string(),
                owner: None,
                signed: false,
                range: Some(crate::ir::LayoutRange { left: 79, right: 0 }),
                element_enum: None,
                element: None,
                element_owner: None,
            },
            LayoutKind::Packed {
                width: 81,
                field: 1,
                family: "OtherWord".to_string(),
                owner: None,
                signed: false,
                range: Some(crate::ir::LayoutRange { left: 80, right: 0 }),
                element_enum: None,
                element: None,
                element_owner: None,
            },
            LayoutKind::Packed {
                width: 81,
                field: 1,
                family: "UserWord".to_string(),
                owner: None,
                signed: false,
                range: Some(crate::ir::LayoutRange { left: 0, right: 80 }),
                element_enum: None,
                element: None,
                element_owner: None,
            },
        ] {
            let changed = SourceLayout {
                span: alias.span,
                kind: changed,
            };
            assert_ne!(
                arena.bind_layout(&expression, changed, alias.span),
                original
            );
        }
    }

    #[test]
    fn integer_storage_reuses_known_arithmetic_width_but_keeps_required_widening() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
        let mut sink = DiagnosticSink::default();
        let resolved = crate::resolve::resolve(&mut [], &mut sink);
        let lowering = Lowering::new(&mut sink, &resolved);
        let layout = SourceLayout {
            span,
            kind: LayoutKind::Scalar {
                width: 64,
                domain: ScalarDomain::Integer,
                nominal: None,
                owner: None,
                value_range: None,
            },
        };
        let addition =
            lowering.source_binary(BinOp::SAdd, &Expr::Const(u64::MAX), &Expr::Const(1), span);
        let Val::Scalar(Expr::Canonical { value, .. }) =
            lowering.bind_value_layout(Val::Scalar(addition), layout.clone(), span)
        else {
            panic!("typed integer binding");
        };
        {
            // Signed arithmetic already at the storage width is its own
            // binding: no boundary node, no slice.
            let arena = lowering.source_values.borrow();
            assert!(matches!(
                arena.ir.values[value.0 as usize].kind,
                ProcessValueKind::Binary {
                    operation: ProcessBinaryOp::SignedAdd,
                    ..
                }
            ));
            assert_eq!(arena.ir.values[value.0 as usize].bit_width, Some(64));
        }
        let negative =
            lowering
                .source_values
                .borrow_mut()
                .unary(ProcessUnaryOp::Neg, &Expr::Const(3), span);
        let Val::Scalar(Expr::Canonical { value, .. }) =
            lowering.bind_value_layout(Val::Scalar(negative), layout, span)
        else {
            panic!("typed negative binding");
        };
        let arena = lowering.source_values.borrow();
        let ProcessValueKind::RawResize { operand } = arena.ir.values[value.0 as usize].kind else {
            panic!("storage boundary");
        };
        assert!(matches!(
            arena.ir.values[operand.0 as usize].kind,
            ProcessValueKind::BitSlice {
                high: 63,
                low: 0,
                ..
            }
        ));
    }
}

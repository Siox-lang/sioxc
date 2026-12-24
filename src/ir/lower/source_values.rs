//! Shared source-value bindings and dependency-ordered representation rewrites.
//!
//! This uses the canonical Process arena during hardware normalization. A
//! shallow expression is only one node plus child handles, not a second tree.

use super::*;
use crate::ir::logic_planes::Elementwise;
use crate::ir::storage::code_words;
use std::sync::Arc;

mod build;
mod metadata;
mod planes;
mod reconstruct;

pub(super) use planes::ElementInput;

/// A write of elements `lo..=hi` of a `width`-element `base` with `value`.
#[derive(Clone, Debug)]
pub(super) struct SliceMerge {
    pub(super) base: Expr,
    pub(super) value: Expr,
    pub(super) hi: u32,
    pub(super) lo: u32,
    pub(super) width: u32,
}

/// A write of `region_width` elements from a position only known at run time.
#[derive(Clone)]
pub(super) struct DynamicMerge {
    /// The vector before the write.
    pub(super) base: Expr,
    /// The elements written.
    pub(super) value: Expr,
    /// The lowest element's storage position.
    pub(super) position: Expr,
    pub(super) region_width: u32,
    /// The vector's width.
    pub(super) width: u32,
}

/// One element written into a packed vector inside a hardware function
/// (`r[k] = 'X'`). The value plane is the ordinary bit merge; the codes are
/// the base's with element `bit`'s replaced, so the element holds the written
/// value whatever it is, as an enum vector element does.
#[derive(Clone)]
pub(super) struct MetaMerge {
    /// The vector before the write.
    pub(super) base: Expr,
    /// The written element's value, whose companion a copy carries.
    pub(super) element: Expr,
    /// A literal's code, the element's whole code.
    pub(super) literal: Option<u64>,
    /// Whether that literal is a metavalue, so the result has a companion.
    pub(super) metavalue: bool,
    /// The element is a logic enum value (`v[k]` of a `[Logic]`), which is its
    /// own code, and possibly a metavalue.
    pub(super) discriminant: bool,
    /// The element's storage position.
    pub(super) bit: u32,
}

/// The codes propagation built for a computed operand that a comparison or
/// an element read tests (`(a or b) != a`, `f(l)[0]`).
#[derive(Clone)]
pub(super) struct ComputedCodes {
    /// The codes, whole: a value of the arena after the one that reads them.
    pub(super) codes: ProcessValueId,
    pub(super) elements: u32,
    pub(super) encoding: Option<LogicEncoding>,
}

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

/// The vector written into a leaf of an array of vectors, its elements and
/// their enum.
pub(super) type LeafCodes = (Expr, u32, Option<String>);

#[derive(Default)]
pub(super) struct SourceValues {
    pub(super) ir: ProcessIr,
    reads: Vec<Arc<[SignalId]>>,
    /// The one shared empty read set, so a constant costs a pointer.
    no_reads: Option<Arc<[SignalId]>>,
    pub(super) real: HashMap<ProcessValueId, bool>,
    pub(super) non_integer: HashMap<ProcessValueId, bool>,
    pub(super) meta_width: HashMap<(ProcessValueId, u32), u32>,
    pub(super) coerced_real: HashMap<ProcessValueId, Expr>,
    /// Explicit literal planes survive a captured argument without retaining
    /// its syntax. Computed planes still follow arena dependencies normally.
    pub(super) explicit_meta: HashMap<ProcessValueId, ExplicitMeta>,
    /// Element writes whose codes are the base's with one element's replaced.
    pub(super) merge_meta: HashMap<ProcessValueId, MetaMerge>,
    /// Writes of a range of elements (`v[k] = x`, `v[7..4] = y`), whose
    /// companion is the base's with those elements' replaced, not what the
    /// masking `and`/`or` would make of it.
    pub(super) slice_merges: HashMap<ProcessValueId, SliceMerge>,
    /// The same where the elements are known only at run time (`v[i] = x`).
    pub(super) dynamic_merges: HashMap<ProcessValueId, DynamicMerge>,
    /// `or`s joining a concatenation's non-overlapping parts, whose companion
    /// is the parts' together, not the logic `or` table's (`'Z' or '0'` is
    /// `'X'`). Consumed by metavalue propagation, before any remap.
    pub(super) disjoint_joins: HashSet<ProcessValueId>,
    /// `xor`s against all-ones that are a vector's `not`: each element is
    /// what its enum's `not` gives, which `xor` with `'1'` need not be.
    pub(super) complements: HashSet<ProcessValueId>,
    /// Physical bit projections used to compute companion planes, not source
    /// element reads. Keep this intent until read reconstruction has finished.
    raw_bits: HashSet<ProcessValueId>,
    /// The value plane and the companion that codes were put together from,
    /// and how many elements they are of.
    stored_codes: HashMap<ProcessValueId, (Expr, Expr, u32)>,
    /// Value planes that are a read of all the elements of a signal: a part
    /// of one is that part of the signal.
    read_planes: HashSet<ProcessValueId>,
    /// Reads of what a signal holds where a continuous write of other elements
    /// leaves it: not a dependency of the signal on itself.
    pub(super) holds: HashSet<ProcessValueId>,
    /// What a value gives per element, by its element count.
    pub(super) elementwise: HashMap<(ProcessValueId, u32), Elementwise<ElementInput>>,
    /// What an operator on arrays of codes in fields gives per element, by
    /// the value it computed: an operator on it takes it in as its own steps.
    pub(super) interleaved: HashMap<ProcessValueId, Elementwise<ElementInput>>,
    /// Leaves of arrays of vectors that hold the value plane of a vector
    /// written there, the vector, its elements and their enum: its codes go
    /// there once they are known (`Lowering::store_leaf_codes`).
    pub(super) leaf_codes: HashMap<ProcessValueId, LeafCodes>,
    /// Leaves read from arrays of vectors, with the codes they have once
    /// something can write a metavalue there (`Lowering::find_composite_codes`).
    pub(super) leaf_reads: HashMap<ProcessValueId, ExplicitMeta>,
    /// Leaves of arrays of vectors that hold the codes of a vector whose
    /// metavalues were known when it was written: a literal's.
    pub(super) leaf_known: HashSet<ProcessValueId>,
    /// Leaf reads given their codes: a read of a value rather than a signal
    /// has them once the codes stored there are put in.
    pub(super) leaf_given: Vec<ProcessValueId>,
    /// Leaves read from arrays of structs that keep no codes (a `Char`, an
    /// `integer` field): values with no companion, whatever the bits they
    /// are read from would be given as one.
    leaf_plain: HashSet<ProcessValueId>,
    /// What the elements of a signal are before its first write, by whether
    /// a clocked block writes it. See [`Self::link`].
    pub(super) seeds: HashMap<(SignalId, bool), Expr>,
    /// The nodes of write chains, by their operands.
    links: HashMap<(Vec<ProcessValueId>, crate::diag::Span), ProcessValueId>,
    meta_epoch: usize,
    meta_presence: Vec<bool>,
    widths_checked: usize,
}

impl SourceValues {
    pub(super) fn set_explicit_meta(&mut self, value: ProcessValueId, mut explicit: ExplicitMeta) {
        let span = self.ir.values[value.0 as usize].span;
        let meta = self.append(&explicit.meta, span, None);
        explicit.meta = self.reference(meta);
        self.explicit_meta.insert(value, explicit);
        self.meta_presence.clear();
    }
    /// Mark `value`, a leaf read from an array of structs that keeps no
    /// codes, as having no companion.
    pub(super) fn set_leaf_plain(&mut self, value: ProcessValueId) {
        self.leaf_plain.insert(value);
        self.meta_presence.clear();
    }
    pub(super) fn set_merge_meta(&mut self, value: ProcessValueId, merge: MetaMerge) {
        self.merge_meta.insert(value, merge);
        self.meta_presence.clear();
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

    /// Replace leaves by constants, and the signals read through them.
    pub(super) fn set_constants(&mut self, constants: Vec<(ProcessValueId, Vec<u64>)>) {
        for (id, words) in constants {
            self.ir.values[id.0 as usize].kind =
                ProcessValueKind::Number(ProcessNumber::Integer(words));
        }
        self.reads.clear();
        self.record_reads(0);
        self.clear_analysis();
    }

    /// The values `expression` reads, itself included, lowest first.
    pub(super) fn reachable(&self, expression: &Expr) -> Vec<ProcessValueId> {
        let Expr::Canonical { value, .. } = expression else {
            return Vec::new();
        };
        let mut seen = HashSet::from([*value]);
        let mut pending = vec![*value];
        while let Some(id) = pending.pop() {
            let kind = &self.ir.values[id.0 as usize].kind;
            super::super::process::for_each_process_value_dependency(kind, |child| {
                if seen.insert(child) {
                    pending.push(child);
                }
            });
        }
        let mut reachable: Vec<ProcessValueId> = seen.into_iter().collect();
        reachable.sort_unstable_by_key(|id| id.0);
        reachable
    }

    /// `expression` with each value in `replacements` replaced, and what
    /// reads one built anew.
    pub(super) fn substitute(
        &mut self,
        expression: &Expr,
        replacements: &HashMap<ProcessValueId, Expr>,
    ) -> Expr {
        let mut mapped: HashMap<ProcessValueId, ProcessValueId> = HashMap::new();
        // Operands precede what reads them, so the lowest first is in order.
        for id in self.reachable(expression) {
            if let Some(replacement) = replacements.get(&id) {
                let span = self.ir.values[id.0 as usize].span;
                let replacement = self.append(replacement, span, None);
                mapped.insert(id, replacement);
                continue;
            }
            let node = &self.ir.values[id.0 as usize];
            let changed =
                super::super::process::any_process_value_dependency(&node.kind, |child| {
                    mapped.contains_key(&child)
                });
            if !changed {
                continue;
            }
            let mut node = node.clone();
            super::super::process::remap_process_value_dependencies(&mut node.kind, |child| {
                mapped.get(&child).copied().unwrap_or(child)
            });
            super::super::process::remap_process_value_bindings(&mut node.kind, |child| {
                Some(mapped.get(&child).copied().unwrap_or(child))
            });
            let layout = self.ir.value_layouts.get(id.0 as usize).cloned().flatten();
            let rebuilt = self.push_node(node, layout);
            for marks in [
                &mut self.raw_bits,
                &mut self.disjoint_joins,
                &mut self.holds,
            ] {
                if marks.contains(&id) {
                    marks.insert(rebuilt);
                }
            }
            mapped.insert(id, rebuilt);
        }
        match expression {
            Expr::Canonical { value, .. } => match mapped.get(value) {
                Some(&rebuilt) => self.reference(rebuilt),
                None => expression.clone(),
            },
            expression => expression.clone(),
        }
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
            | ProcessValueKind::Invalid => {
                super::super::derive::digital_node(&self.ir, id, |_| unreachable!())
            }
            _ => Ok(self.reference(id)),
        }
    }

    pub(super) fn node(&self, id: ProcessValueId) -> Expr {
        super::super::derive::digital_node(&self.ir, id, |child| self.child(child))
            .expect("source hardware values use digital arena operations")
    }

    /// The operation `id` is, as its elements see it: a vector's `not` is the
    /// `not` it was written as, whatever it is computed as.
    pub(super) fn operation(&self, id: ProcessValueId) -> Expr {
        match self.node(id) {
            Expr::Binary { lhs, rhs, .. } if self.complements.contains(&id) => {
                let rhs = match *lhs {
                    Expr::Const(_) | Expr::WideConst(_) => rhs,
                    _ => lhs,
                };
                Expr::Unary { op: UnOp::Not, rhs }
            }
            node => node,
        }
    }

    pub(super) fn may_have_meta(
        &mut self,
        id: ProcessValueId,
        meta_of: &HashMap<u32, u32>,
    ) -> bool {
        if self.meta_epoch != meta_of.len() {
            self.meta_presence.clear();
            self.meta_epoch = meta_of.len();
        }
        for (index, node) in self
            .ir
            .values
            .iter()
            .enumerate()
            .skip(self.meta_presence.len())
        {
            let id = ProcessValueId(index as u32);
            let has_meta = !self.leaf_plain.contains(&id)
                && (self.explicit_meta.contains_key(&id)
                    || self
                        .merge_meta
                        .get(&id)
                        .is_some_and(|merge| merge.metavalue || merge.discriminant)
                    || match &node.kind {
                        ProcessValueKind::Signal { signals, state } => {
                            !matches!(state, ProcessSignalState::Event)
                                && signals.iter().any(|signal| meta_of.contains_key(&signal.0))
                        }
                        kind => super::super::process::any_process_value_dependency(
                            kind,
                            |dependency| self.meta_presence[dependency.0 as usize],
                        ),
                    });
            self.meta_presence.push(has_meta);
        }
        self.meta_presence[id.0 as usize]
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

    /// Resolving leaf values changes neither identities nor signal dependencies.
    pub(super) fn normalize_logic_literals(&mut self, lut: &HashMap<String, u64>) {
        for node in &mut self.ir.values {
            if let ProcessValueKind::Char(character) = node.kind {
                node.kind = ProcessValueKind::Number(ProcessNumber::Integer(vec![lut
                    .get(&format!("'{character}'"))
                    .copied()
                    .unwrap_or(0)]));
            }
        }
        self.clear_analysis();
    }

    fn clear_analysis(&mut self) {
        self.widths_checked = 0;
        self.real.clear();
        self.non_integer.clear();
        self.meta_width.clear();
        self.elementwise.clear();
        self.coerced_real.clear();
        self.meta_presence.clear();
        self.seeds.clear();
        self.links.clear();
    }

    /// A node of the chain of writes a partial write builds on. The chain of
    /// each write is that of the write before it and one node more: built
    /// again, `n` writes took `n * n` nodes.
    pub(super) fn link(&mut self, kind: ProcessValueKind, span: crate::diag::Span) -> Expr {
        let key = (
            super::super::process::process_value_dependencies(&kind),
            span,
        );
        let known =
            (self.links.get(&key).copied()).filter(|id| self.ir.values[id.0 as usize].kind == kind);
        let id = known.unwrap_or_else(|| {
            let id = self.push_node(
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: None,
                    kind,
                },
                None,
            );
            self.links.insert(key, id);
            id
        });
        self.reference(id)
    }

    /// Inspect only the fixed lookup shape, never project or expand its index.
    fn packed_lookup(
        &self,
        value: ProcessValueId,
        own_width: OwnWidth<'_>,
    ) -> Option<(LookupTable, ProcessValueId)> {
        let ProcessValueKind::BitSlice { base, high, low: 0 } =
            self.ir.values[value.0 as usize].kind
        else {
            return None;
        };
        let element_width = high.checked_add(1)?;
        let ProcessValueKind::Binary {
            operation: ProcessBinaryOp::Shr,
            left: packed,
            right: offset,
        } = self.ir.values[base.0 as usize].kind
        else {
            return None;
        };
        let ProcessValueKind::Binary {
            operation: ProcessBinaryOp::Mul,
            left: index,
            right: stride,
        } = self.ir.values[offset.0 as usize].kind
        else {
            return None;
        };
        // A concrete intermediate representation is an evaluation boundary,
        // not an identity that table recognition may silently bypass. The
        // operation's own width, once worked out, is none.
        if [base, packed, offset, stride].iter().any(|id| {
            let width = self.ir.values[id.0 as usize].bit_width;
            width.is_some() && width != own_width(&self.ir, *id)
                || self
                    .ir
                    .value_layouts
                    .get(id.0 as usize)
                    .is_some_and(Option::is_some)
        }) {
            return None;
        }
        let ProcessValueKind::Number(ProcessNumber::Integer(stride)) =
            &self.ir.values[stride.0 as usize].kind
        else {
            return None;
        };
        if stride.as_slice() != [u64::from(element_width)] {
            return None;
        }
        let ProcessValueKind::Number(ProcessNumber::Integer(words)) =
            &self.ir.values[packed.0 as usize].kind
        else {
            return None;
        };
        Some((packed_lookup_table(element_width, words)?, index))
    }

    pub(super) fn compact_lookups(
        &mut self,
        tables: &mut Vec<LookupTable>,
        intern: &mut HashMap<LookupTable, LookupTableId>,
        own_width: OwnWidth<'_>,
    ) {
        let mut changed = false;
        for index in 0..self.ir.values.len() {
            let Some((table, operand)) =
                self.packed_lookup(ProcessValueId(index as u32), own_width)
            else {
                continue;
            };
            let table = match intern.get(&table).copied() {
                Some(id) => id,
                None => {
                    let id = LookupTableId(tables.len());
                    tables.push(table.clone());
                    intern.insert(table, id);
                    id
                }
            };
            self.ir.values[index].kind = ProcessValueKind::TableLookup {
                table,
                index: operand,
            };
            // The other fixed-shape operands are constants: reads are unchanged.
            changed = true;
        }
        if changed {
            self.clear_analysis();
        }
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
                self.meta_presence.clear();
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

    pub(super) fn remap_expression(&self, expression: &mut Expr, mapped: &[ProcessValueId]) {
        visit_references(expression, &mut |id| self.reference(mapped[id.0 as usize]));
    }

    /// Drop unused source aliases and failed speculative overload values.
    /// Compaction copies live arena nodes once, retaining dependency identity.
    pub(super) fn retain_reachable(&mut self, draft: &mut HardwareDraft) {
        let mut pending = Vec::new();
        for expression in draft.expressions_mut() {
            visit_references(expression, &mut |id| {
                pending.push(id);
                self.reference(id)
            });
        }
        let mut live = HashSet::new();
        while let Some(id) = pending.pop() {
            if live.insert(id) {
                if let Some(explicit) = self.explicit_meta.get(&id) {
                    visit_references(&mut explicit.meta.clone(), &mut |id| {
                        pending.push(id);
                        self.reference(id)
                    });
                }
                if let Some(merge) = self.merge_meta.get(&id) {
                    for expression in [&merge.base, &merge.element] {
                        visit_references(&mut expression.clone(), &mut |id| {
                            pending.push(id);
                            self.reference(id)
                        });
                    }
                }
                super::super::process::for_each_process_value_dependency(
                    &self.ir.values[id.0 as usize].kind,
                    |id| pending.push(id),
                );
            }
        }
        let mut old = std::mem::take(self);
        let mut mapped = vec![ProcessValueId(0); old.ir.values.len()];
        for (index, mut value) in old.ir.values.into_iter().enumerate() {
            let id = ProcessValueId(index as u32);
            if !live.contains(&id) {
                continue;
            }
            super::super::process::remap_process_value_dependencies(&mut value.kind, |child| {
                assert!(child.0 < id.0, "source operands precede their users");
                mapped[child.0 as usize]
            });
            super::super::process::remap_process_value_bindings(&mut value.kind, |child| {
                live.contains(&child).then(|| mapped[child.0 as usize])
            });
            let layout = old.ir.value_layouts.get_mut(index).and_then(Option::take);
            mapped[index] = self.push_node(value, layout);
            if old.raw_bits.contains(&id) {
                self.raw_bits.insert(mapped[index]);
            }
        }
        for expression in draft.expressions_mut() {
            self.remap_expression(expression, &mapped);
        }
        for (value, mut explicit) in old.explicit_meta {
            if live.contains(&value) {
                self.remap_expression(&mut explicit.meta, &mapped);
                self.set_explicit_meta(mapped[value.0 as usize], explicit);
            }
        }
        for (value, mut merge) in old.merge_meta {
            if live.contains(&value) {
                self.remap_expression(&mut merge.base, &mapped);
                self.remap_expression(&mut merge.element, &mapped);
                self.set_merge_meta(mapped[value.0 as usize], merge);
            }
        }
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

fn visit_references(expression: &mut Expr, visit: &mut impl FnMut(ProcessValueId) -> Expr) {
    match expression {
        Expr::Canonical { value, .. } => *expression = visit(*value),
        Expr::Unary { rhs, .. }
        | Expr::Slice { base: rhs, .. }
        | Expr::TableLookup { index: rhs, .. } => visit_references(rhs, visit),
        Expr::Binary { lhs, rhs, .. } => {
            visit_references(lhs, visit);
            visit_references(rhs, visit);
        }
        Expr::CheckedIndex { index, valid, .. } => {
            visit_references(index, visit);
            visit_references(valid, visit);
        }
        Expr::Select { cond, then, els } => {
            visit_references(cond, visit);
            visit_references(then, visit);
            visit_references(els, visit);
        }
        Expr::MetaCmp {
            operands, inner, ..
        } => {
            for operand in operands {
                visit_references(operand, visit);
            }
            visit_references(inner, visit);
        }
        Expr::CCall { args, .. } => {
            for argument in args {
                visit_references(argument, visit);
            }
        }
        _ => {}
    }
}

/// The width an operation has of its operands' widths.
type OwnWidth<'a> = &'a dyn Fn(&ProcessIr, ProcessValueId) -> Option<u32>;

impl HardwareDraft {
    pub(super) fn expressions_mut(&mut self) -> impl Iterator<Item = &mut Expr> {
        self.drivers
            .iter_mut()
            .flat_map(|write| {
                write
                    .cond
                    .iter_mut()
                    .chain(std::iter::once(&mut write.expr))
            })
            .chain(self.event_blocks.iter_mut().flat_map(|block| {
                std::iter::once(&mut block.condition).chain(block.updates.iter_mut().flat_map(
                    |write| {
                        write
                            .cond
                            .iter_mut()
                            .chain(std::iter::once(&mut write.expr))
                    },
                ))
            }))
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

    /// Match flattened value paths against the same recursive layout used for
    /// signals. Do not infer a leaf's representation from its expression.
    pub(super) fn bind_block_value(
        &self,
        value: Val,
        ty: &ast::Type,
        span: crate::diag::Span,
    ) -> Val {
        self.bind_value_layout(value, self.source_layout(ty, &self.cur_env), span)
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

    /// An explicit scalar evaluation boundary, unlike an inferred type hint
    /// while capturing a function value. Canonical operands keep their format;
    /// later wide consumers resize the bound result, not its arithmetic.
    pub(super) fn bind_source_scalar(
        &self,
        expression: Expr,
        span: crate::diag::Span,
        ty: crate::types::Ty,
    ) -> Expr {
        let mut arena = self.source_values.borrow_mut();
        let operand = arena.append(&expression, span, Some(ty.clone()));
        let id = arena.bind_scalar(operand, Some(ty), span);
        arena.reference(id)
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

    pub(super) fn compact_source_lookups(&mut self) {
        let arena = self.source_values.get_mut();
        let mut tables = std::mem::take(&mut self.out.lookup_tables);
        let mut intern = tables
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, table)| (table, LookupTableId(index)))
            .collect();
        let out = &self.out;
        arena.compact_lookups(&mut tables, &mut intern, &|ir, id| {
            super::hardware::normalized_value_width(ir, id, out)
        });
        self.out.lookup_tables = tables;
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
    fn canonical_lookup_compaction_keeps_formats_sharing_and_failed_shapes() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 4..9);
        let mut arena = SourceValues::default();
        let call = arena.import_test_fragment(
            &Expr::CCall {
                name: "next_index".into(),
                args: vec![Expr::Current(SignalId(0))],
                f64_args: vec![false],
                integer_args: vec![true],
                f64_ret: false,
                integer_ret: true,
                c_args: Vec::new(),
                c_ret: None,
            },
            span,
            None,
        );
        let lookup = Expr::Slice {
            base: Box::new(Expr::Binary {
                op: BinOp::Shr,
                lhs: Box::new(Expr::Const(0x1234)),
                rhs: Box::new(Expr::Binary {
                    op: BinOp::Mul,
                    lhs: Box::new(arena.reference(call)),
                    rhs: Box::new(Expr::Const(4)),
                }),
            }),
            hi: 3,
            lo: 0,
        };
        let first = arena.import_test_fragment(&lookup, span, None);
        let second = arena.import_test_fragment(&lookup, span, None);
        let narrowed = arena.import_test_fragment(&lookup, span, None);
        let ProcessValueKind::BitSlice { base, .. } = arena.ir.values[narrowed.0 as usize].kind
        else {
            unreachable!()
        };
        let ProcessValueKind::Binary { right: offset, .. } = arena.ir.values[base.0 as usize].kind
        else {
            unreachable!()
        };
        arena.ir.values[offset.0 as usize].bit_width = Some(2);
        let ordinary = arena.import_test_fragment(
            &Expr::Slice {
                base: Box::new(arena.reference(call)),
                hi: 3,
                lo: 0,
            },
            span,
            None,
        );
        let layout = SourceLayout {
            span,
            kind: LayoutKind::Scalar {
                width: 4,
                domain: ScalarDomain::Integer,
                nominal: Some("integer".into()),
                owner: None,
                value_range: None,
            },
        };
        arena.ir.values[first.0 as usize].bit_width = Some(4);
        arena.ir.value_layouts.resize(arena.ir.values.len(), None);
        arena.ir.value_layouts[first.0 as usize] = Some(layout.clone());
        let before = arena.ir.values.clone();
        let mut tables = Vec::new();
        arena.compact_lookups(&mut tables, &mut HashMap::new(), &|_, _| None);
        assert_eq!(
            tables,
            vec![LookupTable {
                element_width: 4,
                values: vec![4, 3, 2, 1]
            }]
        );
        assert_eq!(arena.ir.values.len(), before.len());
        for id in [first, second] {
            assert_eq!(
                arena.ir.values[id.0 as usize].kind,
                ProcessValueKind::TableLookup {
                    table: LookupTableId(0),
                    index: call
                }
            );
            assert_eq!(arena.ir.values[id.0 as usize].span, span);
            assert_eq!(arena.reads[id.0 as usize].as_ref(), &[SignalId(0)]);
        }
        assert_eq!(arena.ir.values[first.0 as usize].bit_width, Some(4));
        assert_eq!(arena.ir.value_layouts[first.0 as usize], Some(layout));
        assert_eq!(
            arena.ir.values[ordinary.0 as usize],
            before[ordinary.0 as usize]
        );
        for (index, value) in before.iter().enumerate() {
            if index != first.0 as usize && index != second.0 as usize {
                assert_eq!(&arena.ir.values[index], value);
            }
        }
        assert_eq!(
            arena
                .ir
                .values
                .iter()
                .filter(|v| matches!(v.kind, ProcessValueKind::ForeignCall { .. }))
                .count(),
            1
        );
        assert!(arena.ir.validate(1).is_empty());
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
    fn logic_literal_normalization_preserves_canonical_nodes_and_formats() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 4..9);
        let mut arena = SourceValues::default();
        let literal = arena.import_test_fragment(&Expr::Logic('Q'), span, None);
        let layout = SourceLayout {
            span,
            kind: LayoutKind::Scalar {
                width: 5,
                domain: ScalarDomain::Enum("TestLogic".into()),
                nominal: Some("TestLogic".into()),
                owner: None,
                value_range: None,
            },
        };
        let root = arena.push_node(
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(5),
                kind: ProcessValueKind::Index {
                    base: literal,
                    index: literal,
                },
            },
            Some(layout.clone()),
        );
        arena.set_explicit_meta(
            root,
            ExplicitMeta {
                elements: 1,
                meta: Expr::Logic('Q'),
            },
        );
        arena.meta_width.insert((root, 5), 5);
        let original = arena.ir.values[root.0 as usize].clone();
        arena.normalize_logic_literals(&HashMap::from([("'Q'".into(), 23)]));
        assert_eq!(arena.ir.values.len(), 3);
        assert_eq!(arena.ir.values[root.0 as usize], original);
        assert_eq!(arena.ir.value_layouts[root.0 as usize], Some(layout));
        assert_eq!(
            arena.ir.values[literal.0 as usize].kind,
            ProcessValueKind::Number(ProcessNumber::Integer(vec![23]))
        );
        let Expr::Canonical { value: meta, .. } = arena.explicit_meta[&root].meta else {
            panic!("literal plane must be canonical before normalization");
        };
        assert_eq!(arena.ir.values[meta.0 as usize].span, span);
        assert!(matches!(arena.node(meta), Expr::Const(23)));
        assert!(arena.meta_width.is_empty());
        assert!(arena.ir.validate(0).is_empty());
    }

    #[test]
    fn canonical_projection_compacts_without_expression_roundtrips() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 4..9);
        let layout = SourceLayout {
            span,
            kind: LayoutKind::Scalar {
                width: 4,
                domain: ScalarDomain::Enum("Logic".into()),
                nominal: Some("Logic".into()),
                owner: None,
                value_range: None,
            },
        };
        let mut arena = SourceValues::default();
        arena.import_test_fragment(&Expr::Const(99), span, None);
        let base = arena.import_test_fragment(&Expr::Current(SignalId(0)), span, None);
        let index = arena.import_test_fragment(&Expr::Const(2), span, None);
        let selected = arena.push_node(
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(4),
                kind: ProcessValueKind::Index { base, index },
            },
            Some(layout.clone()),
        );
        let condition = arena.import_test_fragment(&Expr::Const(1), span, None);
        let root = arena.push_node(
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(4),
                kind: ProcessValueKind::Select {
                    condition,
                    then_value: selected,
                    else_value: selected,
                },
            },
            Some(layout.clone()),
        );
        let mut draft = HardwareDraft::default();
        draft.drivers.push(Driver {
            target: SignalId(0),
            cond: None,
            expr: arena.reference(root),
            ctx: 0,
            span: Some(span),
            part: Vec::new(),
        });
        arena.retain_reachable(&mut draft);
        assert_eq!(arena.ir.values.len(), 5);
        assert!(matches!(
            arena.ir.values[2].kind,
            ProcessValueKind::Index {
                base: ProcessValueId(0),
                index: ProcessValueId(1)
            }
        ));
        assert!(matches!(
            arena.ir.values[4].kind,
            ProcessValueKind::Select {
                condition: ProcessValueId(3),
                then_value: ProcessValueId(2),
                else_value: ProcessValueId(2)
            }
        ));
        for node in [2, 4] {
            assert_eq!(arena.ir.values[node].span, span);
            assert_eq!(arena.ir.values[node].bit_width, Some(4));
            assert_eq!(arena.ir.value_layouts[node], Some(layout.clone()));
            assert_eq!(arena.reads[node].as_ref(), &[SignalId(0)]);
        }
        assert!(
            arena.ir.validate(1).is_empty(),
            "{:?}",
            arena.ir.validate(1)
        );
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

    #[test]
    fn concrete_local_formats_survive_reconstruction_and_reachability_compaction() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
        let layout = SourceLayout {
            span,
            kind: LayoutKind::Scalar {
                width: 4,
                domain: ScalarDomain::Integer,
                nominal: Some("integer".to_owned()),
                owner: None,
                value_range: Some((-8, 7)),
            },
        };
        let mut arena = SourceValues::default();
        arena.import_test_fragment(&Expr::Const(99), span, None); // deliberately unreachable
        let local = arena.bind_layout(&Expr::Current(SignalId(0)), layout.clone(), span);
        let scalar = arena.bind_scalar(local, Some(crate::types::Ty::Integer), span);
        assert_eq!(arena.ir.value_layouts.len(), arena.ir.values.len());
        let mapped = arena.reconstruct_metavalues(
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            None,
            &HashMap::new(),
            &HashMap::new(),
        );
        let mut draft = HardwareDraft::default();
        draft.drivers.push(Driver {
            target: SignalId(1),
            cond: None,
            expr: arena.reference(mapped[scalar.0 as usize]),
            ctx: 0,
            span: Some(span),
            part: Vec::new(),
        });
        arena.retain_reachable(&mut draft);
        assert_eq!(arena.ir.values.len(), 3);
        assert_eq!(arena.ir.value_layouts.len(), 3);
        assert_eq!(arena.ir.values[1].bit_width, Some(4));
        assert_eq!(arena.ir.value_layouts[1], Some(layout));
        assert_eq!(arena.reads[2].as_ref(), &[SignalId(0)]);
        assert!(matches!(
            arena.ir.values[2].kind,
            ProcessValueKind::RawResize {
                operand: ProcessValueId(1)
            }
        ));
    }

    #[test]
    fn table_recognition_preserves_a_typed_stride_boundary() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
        let mut arena = SourceValues::default();
        let stride = arena.import_test_fragment(
            &Expr::Binary {
                op: BinOp::Mul,
                lhs: Box::new(Expr::Current(SignalId(0))),
                rhs: Box::new(Expr::Const(4)),
            },
            span,
            Some(crate::types::Ty::Integer),
        );
        let bound = arena.bind_scalar(stride, Some(crate::types::Ty::Integer), span);
        let lookup = |index| Expr::Slice {
            base: Box::new(Expr::Binary {
                op: BinOp::Shr,
                lhs: Box::new(Expr::Const(0x1234)),
                rhs: Box::new(arena.reference(index)),
            }),
            hi: 3,
            lo: 0,
        };
        let unbound = lookup(stride);
        let bound = lookup(bound);
        let unbound_id = arena.import_test_fragment(&unbound, span, None);
        let bound_id = arena.import_test_fragment(&bound, span, None);
        let bound_node = arena.ir.values[bound_id.0 as usize].clone();
        let mut tables = Vec::new();
        arena.compact_lookups(&mut tables, &mut HashMap::new(), &|_, _| None);
        assert_eq!(tables.len(), 1);
        assert!(matches!(
            arena.ir.values[unbound_id.0 as usize].kind,
            ProcessValueKind::TableLookup { .. }
        ));
        assert_eq!(arena.ir.values[bound_id.0 as usize], bound_node);
    }

    #[test]
    fn inline_source_bindings_remap_without_retaining_discarded_effects() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 0..10);
        let mut arena = SourceValues::default();
        let unused = arena.push_node(
            ProcessValue {
                span,
                ty: Some(crate::types::Ty::Integer),
                bit_width: Some(64),
                kind: ProcessValueKind::ForeignCall {
                    name: "must_not_run".into(),
                    arguments: Vec::new(),
                    float_arguments: Vec::new(),
                    integer_arguments: Vec::new(),
                    float_result: false,
                    integer_result: true,
                    void_result: false,
                    c_arguments: Vec::new(),
                    c_result: None,
                    pointer_arguments: Vec::new(),
                    aggregate_result: false,
                },
            },
            None,
        );
        let input = arena.import_test_fragment(&Expr::Current(SignalId(0)), span, None);
        let unused_selection = arena.push_node(
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(1),
                kind: ProcessValueKind::Select {
                    condition: input,
                    then_value: unused,
                    else_value: input,
                },
            },
            None,
        );
        let root = arena.push_node(
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(1),
                kind: ProcessValueKind::InlineCall {
                    operand: input,
                    source: Box::new(crate::ir::ProcessValueInline {
                        name: "identity".into(),
                        function: span,
                        call: span,
                        result_span: span,
                        result_layout: None,
                        aggregate: Some((1234, "payload.tag".into())),
                        branches: vec![(unused_selection, [span; 2])],
                        parameters: vec![
                            crate::ir::ProcessValueBinding {
                                name: "unused".into(),
                                span,
                                scope: None,
                                layout: None,
                                value: Some(unused),
                                fields: Vec::new(),
                            },
                            crate::ir::ProcessValueBinding {
                                name: "used".into(),
                                span,
                                scope: None,
                                layout: None,
                                value: Some(input),
                                fields: Vec::new(),
                            },
                            crate::ir::ProcessValueBinding {
                                name: "aggregate".into(),
                                span,
                                scope: None,
                                layout: None,
                                value: None,
                                fields: vec![
                                    ("discarded".into(), Some(unused)),
                                    ("retained".into(), Some(input)),
                                ],
                            },
                        ],
                        locals: Vec::new(),
                    }),
                },
            },
            None,
        );
        assert_eq!(
            crate::ir::process_value_dependencies(&arena.ir.values[root.0 as usize].kind),
            vec![input]
        );
        let mapped = arena.reconstruct_metavalues(
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            None,
            &HashMap::new(),
            &HashMap::new(),
        );
        let mut draft = HardwareDraft::default();
        draft.drivers.push(Driver {
            target: SignalId(0),
            cond: None,
            expr: arena.reference(mapped[root.0 as usize]),
            ctx: 0,
            span: Some(span),
            part: Vec::new(),
        });
        arena.retain_reachable(&mut draft);
        assert_eq!(
            arena.ir.values.len(),
            2,
            "debug bindings are not executable roots"
        );
        let ProcessValueKind::InlineCall { operand, source } = &mut arena.ir.values[1].kind else {
            panic!("inline boundary lost")
        };
        assert_eq!(*operand, ProcessValueId(0));
        assert_eq!(
            source
                .aggregate
                .as_ref()
                .map(|(identity, path)| (*identity, path.as_str())),
            Some((1234, "payload.tag")),
            "aggregate identity/path survive arena reconstruction and pruning"
        );
        assert_eq!(source.parameters[0].value, None);
        assert_eq!(source.parameters[1].value, Some(ProcessValueId(0)));
        assert_eq!(
            source.parameters[2].fields,
            vec![
                ("discarded".into(), None),
                ("retained".into(), Some(ProcessValueId(0))),
            ],
            "pruned debug leaves retain their source path but never retain effects"
        );
        assert!(
            source.branches.is_empty(),
            "discarded source selections are not roots"
        );
        assert!(arena.ir.validate(1).is_empty());
        let ProcessValueKind::InlineCall { source, .. } = &mut arena.ir.values[1].kind else {
            unreachable!()
        };
        source.parameters[2].fields[1].1 = Some(ProcessValueId(99));
        assert!(arena
            .ir
            .validate(1)
            .iter()
            .any(|issue| issue.contains("invalid source binding aggregate")));
    }

    #[test]
    fn captured_literal_planes_survive_reconstruction_and_compaction() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
        let mut arena = SourceValues::default();
        arena.import_test_fragment(&Expr::Const(99), span, None);
        let value = arena.import_test_fragment(&Expr::Const(8), span, None);
        let metadata = arena.import_test_fragment(&Expr::Const(0x120), span, None);
        arena.set_explicit_meta(
            value,
            ExplicitMeta {
                elements: 1,
                meta: arena.reference(metadata),
            },
        );
        assert!(arena.may_have_meta(value, &HashMap::new()));
        let mapped = arena.reconstruct_metavalues(
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            None,
            &HashMap::new(),
            &HashMap::new(),
        );
        let value = mapped[value.0 as usize];
        assert!(arena.may_have_meta(value, &HashMap::new()));
        let mut draft = HardwareDraft::default();
        draft.drivers.push(Driver {
            span: Some(span),
            target: SignalId(0),
            cond: None,
            expr: arena.reference(value),
            ctx: 0,
            part: Vec::new(),
        });
        arena.retain_reachable(&mut draft);
        assert_eq!(arena.ir.values.len(), 2);
        let Expr::Canonical { value, .. } = draft.drivers[0].expr else {
            panic!("canonical value expected");
        };
        assert!(arena.may_have_meta(value, &HashMap::new()));
        let Expr::Canonical {
            value: metadata, ..
        } = arena.explicit_meta[&value].meta
        else {
            panic!("canonical plane expected");
        };
        assert!(matches!(arena.node(metadata), Expr::Const(0x120)));
    }
}

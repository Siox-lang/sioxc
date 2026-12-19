//! Representation-neutral IR normalization passes.
//!
//! Metavalue reconstruction and lookup compaction operate only on finished IR
//! data. Keeping them outside frontend lowering makes that boundary explicit.

use super::*;

/// The source spelling of a free or associated function path: a bare name
/// (`clog2`), a fully qualified module function (`math::bits::clog2`), or
/// `Type::name` for a static associated function (`Unicode::code`). Semantic
/// lookup of free functions uses [`FunctionIndex`] and never this string.
/// `None` only for an empty or non-path callee.
pub fn call_fn_key(callee: &ast::Expr) -> Option<String> {
    let ast::Expr::Path(p) = callee else {
        return None;
    };
    (!p.segments.is_empty()).then(|| {
        p.segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect::<Vec<_>>()
            .join("::")
    })
}

/// The enum-variant names a pattern tree names directly (`State::Idle`, `'0'`),
/// flattening or-patterns. A wildcard names none — the caller treats it
/// separately.
pub(super) fn collect_named_variants(
    p: &ast::Pattern,
    out: &mut std::collections::HashSet<String>,
) {
    match p {
        ast::Pattern::Path(path) if path.segments.len() >= 2 => {
            out.insert(path.segments.last().expect("variant path").text.clone());
        }
        ast::Pattern::CharLit { ch, .. } => {
            out.insert(format!("'{ch}'"));
        }
        ast::Pattern::Or { alts, .. } => {
            for a in alts {
                collect_named_variants(a, out);
            }
        }
        _ => {}
    }
}

/// Whether a pattern matches every value: `_`, a tuple of them, or an
/// or-pattern with one among its alternatives.
pub(super) fn catches_all(p: &ast::Pattern) -> bool {
    match p {
        ast::Pattern::Wildcard => true,
        ast::Pattern::Tuple { elems, .. } => elems.iter().all(catches_all),
        ast::Pattern::Or { alts, .. } => alts.iter().any(catches_all),
        _ => false,
    }
}

/// Pack std's binary table without constructing an expression representation.
pub(super) fn packed_logic_binary_table(table: &HashMap<(u64, u64), u64>) -> (Vec<u64>, u64) {
    let side = table
        .keys()
        .map(|(left, right)| left.max(right))
        .copied()
        .max()
        .unwrap_or(0)
        + 1;
    let cells = side.saturating_mul(side);
    let bits = u64::from(crate::ir::storage::CODE_BITS);
    let mut words =
        vec![0u64; usize::try_from(cells.saturating_mul(bits).div_ceil(64)).unwrap_or(0)];
    for (&(left, right), &result) in table {
        let bit = (left.saturating_mul(side).saturating_add(right)).saturating_mul(bits);
        if let Some(word) = words.get_mut(usize::try_from(bit / 64).unwrap_or(usize::MAX)) {
            *word |= (result & ((1 << bits) - 1)) << (bit % 64);
        }
    }
    (words, side)
}

/// Fragment oracle for the source table constructor's regression tests.
#[cfg(test)]
pub(super) fn logic_binary_table_result(
    left: Expr,
    right: Expr,
    table: &HashMap<(u64, u64), u64>,
) -> Expr {
    let (words, side) = packed_logic_binary_table(table);
    let cell = Expr::Binary {
        op: BinOp::Add,
        lhs: Box::new(Expr::Binary {
            op: BinOp::Mul,
            lhs: Box::new(left),
            rhs: Box::new(Expr::Const(side)),
        }),
        rhs: Box::new(right),
    };
    Expr::Slice {
        base: Box::new(Expr::Binary {
            op: BinOp::Shr,
            lhs: Box::new(words_const(words)),
            rhs: Box::new(Expr::Binary {
                op: BinOp::Mul,
                lhs: Box::new(cell),
                rhs: Box::new(Expr::Const(4)),
            }),
        }),
        hi: 3,
        lo: 0,
    }
}

/// Replace packed-constant dynamic shifts with shared constant lookup tables.
///
/// Std operator bodies deliberately lower through ordinary expressions. That
/// keeps their semantics visible to the frontend, but a logic truth table used
/// to become a 300+-bit integer shifted at runtime at every call site. LLVM can
/// eventually rediscover that this is a lookup, but only after constructing
/// and optimizing a very large amount of wide-integer IR. This final lowering
/// pass recognizes the representation-independent expression shape and gives
/// every backend the compact operation directly.
#[cfg(test)]
pub(super) fn compact_lookup_writes(
    drivers: &mut [Driver],
    event_blocks: &mut [EventBlock],
    lookup_tables: &mut Vec<LookupTable>,
) {
    let mut tables = std::mem::take(lookup_tables);
    let mut intern: HashMap<LookupTable, LookupTableId> = tables
        .iter()
        .cloned()
        .enumerate()
        .map(|(id, table)| (table, LookupTableId(id)))
        .collect();

    {
        let mut compact = |expr: &mut Expr| {
            let owned = std::mem::replace(expr, Expr::Unknown);
            *expr = compact_lookup_expr(owned, &mut tables, &mut intern);
        };
        for driver in drivers {
            if let Some(cond) = &mut driver.cond {
                compact(cond);
            }
            compact(&mut driver.expr);
        }
        for block in event_blocks {
            compact(&mut block.condition);
            for update in &mut block.updates {
                if let Some(cond) = &mut update.cond {
                    compact(cond);
                }
                compact(&mut update.expr);
            }
        }
    }
    *lookup_tables = tables;
}

/// Replace an unrolled table expression with a shared [`LookupTable`],
/// interning identical tables so one is emitted per distinct table.
#[cfg(test)]
pub(super) fn compact_lookup_expr(
    expr: Expr,
    tables: &mut Vec<LookupTable>,
    intern: &mut HashMap<LookupTable, LookupTableId>,
) -> Expr {
    let recurse = |expr, tables: &mut Vec<_>, intern: &mut HashMap<_, _>| {
        Box::new(compact_lookup_expr(expr, tables, intern))
    };
    let expr = match expr {
        Expr::MetaCmp {
            ne,
            operands,
            inner,
        } => Expr::MetaCmp {
            ne,
            operands: operands
                .into_iter()
                .map(|operand| compact_lookup_expr(operand, tables, intern))
                .collect(),
            inner: recurse(*inner, tables, intern),
        },
        Expr::Unary { op, rhs } => Expr::Unary {
            op,
            rhs: recurse(*rhs, tables, intern),
        },
        Expr::Binary { op, lhs, rhs } => Expr::Binary {
            op,
            lhs: recurse(*lhs, tables, intern),
            rhs: recurse(*rhs, tables, intern),
        },
        Expr::Slice { base, hi, lo } => Expr::Slice {
            base: recurse(*base, tables, intern),
            hi,
            lo,
        },
        Expr::TableLookup { table, index } => Expr::TableLookup {
            table,
            index: recurse(*index, tables, intern),
        },
        Expr::CheckedIndex {
            index,
            valid,
            left,
            right,
            span,
        } => Expr::CheckedIndex {
            index: recurse(*index, tables, intern),
            valid: recurse(*valid, tables, intern),
            left,
            right,
            span,
        },
        Expr::Select { cond, then, els } => Expr::Select {
            cond: recurse(*cond, tables, intern),
            then: recurse(*then, tables, intern),
            els: recurse(*els, tables, intern),
        },
        Expr::CCall {
            name,
            args,
            f64_args,
            integer_args,
            f64_ret,
            integer_ret,
            c_args,
            c_ret,
        } => Expr::CCall {
            name,
            args: args
                .into_iter()
                .map(|argument| compact_lookup_expr(argument, tables, intern))
                .collect(),
            f64_args,
            integer_args,
            f64_ret,
            integer_ret,
            c_args,
            c_ret,
        },
        leaf => leaf,
    };

    let Some((table, index)) = packed_lookup(&expr) else {
        return expr;
    };
    let id = match intern.get(&table).copied() {
        Some(id) => id,
        None => {
            let id = LookupTableId(tables.len());
            tables.push(table.clone());
            intern.insert(table, id);
            id
        }
    };
    Expr::TableLookup {
        table: id,
        index: Box::new(index.clone()),
    }
}

/// Recognize `(packed >> (index * element_width))[element_width-1..0]`.
#[cfg(test)]
pub(super) fn packed_lookup(expr: &Expr) -> Option<(LookupTable, &Expr)> {
    let Expr::Slice { base, hi, lo: 0 } = expr else {
        return None;
    };
    let element_width = hi.checked_add(1)?;
    if element_width > 64 {
        return None;
    }
    let Expr::Binary {
        op: BinOp::Shr,
        lhs: packed,
        rhs,
    } = base.as_ref()
    else {
        return None;
    };
    let Expr::Binary {
        op: BinOp::Mul,
        lhs: index,
        rhs: stride,
    } = rhs.as_ref()
    else {
        return None;
    };
    if !matches!(stride.as_ref(), Expr::Const(width) if *width == u64::from(element_width)) {
        return None;
    }
    let words: &[u64] = match packed.as_ref() {
        Expr::Const(word) => std::slice::from_ref(word),
        Expr::WideConst(words) => words,
        _ => return None,
    };
    Some((packed_lookup_table(element_width, words)?, index))
}

/// Decode the same logical cells for canonical and temporary fragment ingress.
pub(super) fn packed_lookup_table(element_width: u32, words: &[u64]) -> Option<LookupTable> {
    if element_width == 0 || element_width > 64 || words.is_empty() {
        return None;
    }
    let cells = words
        .len()
        .saturating_mul(64)
        .div_ceil(element_width as usize);
    let mask = if element_width == 64 {
        u64::MAX
    } else {
        (1u64 << element_width) - 1
    };
    let mut values = (0..cells)
        .map(|cell| {
            let bit = cell * element_width as usize;
            let word = bit / 64;
            let offset = bit % 64;
            let mut value = words[word] >> offset;
            if offset + element_width as usize > 64 {
                value |= words.get(word + 1).copied().unwrap_or(0) << (64 - offset);
            }
            value & mask
        })
        .collect::<Vec<_>>();
    while values.len() > 1 && values.last() == Some(&0) {
        values.pop();
    }
    Some(LookupTable {
        element_width,
        values,
    })
}

/// One operand metavalue lowering wants to hoist into its own signal.
pub(super) struct MetaTemp {
    /// Id the hoisted signal will be given.
    pub(super) id: u32,
    /// Width of the hoisted signal, in bits.
    pub(super) width: u32,
    /// The operand expression being hoisted.
    pub(super) expr: Expr,
    /// Activity inherited from the value write or enclosing select branch.
    pub(super) cond: Option<Expr>,
    /// Driver context the hoist belongs to.
    pub(super) ctx: u32,
    /// Declaration anchor of the write being lowered.
    pub(super) anchor: crate::diag::Span,
}

/// Signals metavalue lowering wants to create, collected while it holds only
/// `&self`. Ids are handed out from `next_id`, which starts at the current
/// signal count, so a caller that appends `made` in order gets exactly the ids
/// the returned expressions already reference. `ctx`/`anchor` are the driver
/// being lowered, so a hoisted operand keeps its originating context and
/// declaration anchor.
pub(super) struct MetaTemps {
    /// Whether this sink may hoist at all. `false` for a caller that cannot
    /// append signals to the design; lowering then keeps the fully inlined form
    /// those paths have always produced.
    pub(super) hoist: bool,
    /// Id the next hoisted signal takes.
    pub(super) next_id: u32,
    /// Driver context stamped onto each hoist.
    pub(super) ctx: u32,
    /// Declaration anchor stamped onto each hoist.
    pub(super) anchor: crate::diag::Span,
    /// Hoists made so far, in id order.
    pub(super) made: Vec<MetaTemp>,
    /// Current activity, captured by every materialized operand.
    pub(super) cond: Option<Expr>,
    /// Canonical identity of that activity for safe companion memoization.
    pub(super) guard: Option<ProcessValueId>,
    /// Companion values are memoized per source node, width and context.
    /// A shared arithmetic body must not be recursively re-expanded here.
    pub(super) source_meta:
        HashMap<(ProcessValueId, u32, u32, Option<ProcessValueId>), Option<Expr>>,
    /// The memoized companions that read no temporary of an activity. They are
    /// the same under any, so every write of a signal shares them: a write's
    /// companion contains those of the writes before it.
    pub(super) free_meta: HashMap<(ProcessValueId, u32), Option<Expr>>,
    /// Whether the companion being built reads a temporary of an activity.
    pub(super) bound: bool,
    /// Per enclosing selection, innermost last: the values both its arms
    /// read, with the activity it was entered under. Such a value's companion
    /// is built once under that activity rather than once per arm.
    pub(super) shared: Vec<SharedArms>,
    /// The unknown test of a signal's companion read as an arithmetic
    /// operand, by (old state, companion, element count): built once per
    /// driver instead of once per operation reading it.
    pub(super) unknown_tests: HashMap<(bool, u32, u32), Expr>,
    /// The enum of the elements of the vector whose codes are being built:
    /// its tables decide what an operator gives for each element.
    pub(super) element: Option<String>,
    /// Whether the value plane of the codes being built is the value that is
    /// stored, so that a call computing it is the one the program makes.
    pub(super) stores_value: bool,
}

/// The values both arms of a selection read, with its entry activity.
pub(super) struct SharedArms {
    pub(super) values: std::collections::HashSet<ProcessValueId>,
    pub(super) cond: Option<Expr>,
    pub(super) guard: Option<ProcessValueId>,
}

impl MetaTemps {
    /// A hoisting sink whose first temporary takes `next_id`, carrying the
    /// context and anchor of the write being lowered.
    pub(super) fn new(next_id: u32, ctx: u32, anchor: crate::diag::Span) -> Self {
        Self {
            hoist: true,
            next_id,
            ctx,
            anchor,
            made: Vec::new(),
            cond: None,
            guard: None,
            source_meta: HashMap::new(),
            free_meta: HashMap::new(),
            bound: false,
            shared: Vec::new(),
            unknown_tests: HashMap::new(),
            element: None,
            stores_value: true,
        }
    }

    /// A sink for a caller that cannot append signals -- resolution folding and
    /// the partial-write helpers, which build a companion expression while
    /// holding only `&self`. Nothing is ever recorded, so the placeholder
    /// anchor is never read.
    pub(super) fn inline_only() -> Self {
        Self {
            hoist: false,
            next_id: 0,
            ctx: 0,
            anchor: crate::diag::Span::new(crate::diag::FileId(0), 0..0),
            made: Vec::new(),
            cond: None,
            guard: None,
            source_meta: HashMap::new(),
            free_meta: HashMap::new(),
            bound: false,
            shared: Vec::new(),
            unknown_tests: HashMap::new(),
            element: None,
            stores_value: true,
        }
    }
}

/// Bind `expr` to a fresh signal and return a read of it, so an enclosing
/// per-element unroll references a leaf instead of deep-copying the whole
/// subtree once per element. A leaf comes back unchanged: binding it would add
/// a signal without removing a copy.
pub(super) fn materialize(expr: Expr, width: u32, temps: &mut MetaTemps) -> Expr {
    if !temps.hoist
        || width == 0
        || matches!(
            expr,
            Expr::Const(_) | Expr::WideConst(_) | Expr::Current(_) | Expr::Old(_)
        )
    {
        return expr;
    }
    let id = temps.next_id;
    temps.next_id += 1;
    temps.bound = true;
    temps.made.push(MetaTemp {
        id,
        width,
        expr,
        cond: temps.cond.clone(),
        ctx: temps.ctx,
        anchor: temps.anchor,
    });
    Expr::Current(SignalId(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_table_cells_cross_word_boundaries_without_losing_bits() {
        let words = [0x1234_5678_9abc_def0u64, 0x0fed_cba9_8765_4321];
        for width in [1u32, 3, 4, 5, 7, 16, 31, 63, 64] {
            let cells = (words.len() * 64).div_ceil(width as usize);
            let mut expected = (0..cells)
                .map(|cell| {
                    (0..width).fold(0u64, |value, bit| {
                        let position = cell * width as usize + bit as usize;
                        let source = words.get(position / 64).copied().unwrap_or(0);
                        value | (((source >> (position % 64)) & 1) << bit)
                    })
                })
                .collect::<Vec<_>>();
            while expected.len() > 1 && expected.last() == Some(&0) {
                expected.pop();
            }
            let table = packed_lookup_table(width, &words).unwrap();
            assert_eq!(table.element_width, width);
            assert_eq!(table.values, expected, "element width {width}");
        }
    }

    #[test]
    fn metadata_hoists_capture_their_own_activity() {
        let anchor = crate::diag::Span::new(crate::diag::FileId(0), 10..20);
        let mut temps = MetaTemps::new(30, 7, anchor);
        let expression = || Expr::Binary {
            op: BinOp::And,
            lhs: Box::new(Expr::Current(SignalId(1))),
            rhs: Box::new(Expr::Current(SignalId(2))),
        };
        temps.cond = Some(Expr::Current(SignalId(3)));
        assert!(matches!(
            materialize(expression(), 8, &mut temps),
            Expr::Current(SignalId(30))
        ));
        temps.cond = Some(Expr::Current(SignalId(4)));
        materialize(expression(), 8, &mut temps);
        temps.cond = None;
        materialize(expression(), 8, &mut temps);
        assert_eq!(temps.made.len(), 3);
        assert!(matches!(
            temps.made[0].cond,
            Some(Expr::Current(SignalId(3)))
        ));
        assert!(matches!(
            temps.made[1].cond,
            Some(Expr::Current(SignalId(4)))
        ));
        assert!(temps.made[2].cond.is_none());
        assert_eq!(temps.made[0].ctx, 7);
        assert_eq!(temps.made[0].anchor, anchor);
        assert_eq!(temps.made[0].width, 8);
    }

    #[test]
    fn companion_memoization_distinguishes_activity_domains() {
        let mut temps = MetaTemps::new(0, 0, crate::diag::Span::new(crate::diag::FileId(0), 0..0));
        let value = ProcessValueId(9);
        let first = (value, 8, 0, Some(ProcessValueId(10)));
        let second = (value, 8, 0, Some(ProcessValueId(11)));
        temps.source_meta.insert(first, Some(Expr::Const(42)));
        assert!(temps.source_meta.contains_key(&first));
        assert!(!temps.source_meta.contains_key(&second));
        assert!(!temps.source_meta.contains_key(&(value, 8, 0, None)));
    }
}

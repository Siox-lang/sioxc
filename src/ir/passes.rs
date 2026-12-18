//! Representation-neutral IR normalization passes.
//!
//! Metavalue reconstruction and lookup compaction operate only on finished IR
//! data. Keeping them outside frontend lowering makes that boundary explicit.

use super::*;

/// Rewrite `Slice(Current(v), i, i)` — one element of a metavalue vector — into
/// its 9-value reconstruction: the companion nibble when it is a metavalue
/// according to the elaborated encoding, else the source-defined low/high
/// discriminant selected by the value bit. Recurses; does not descend into the
/// node it creates (the companion has no companion).
#[cfg(test)]
pub(super) fn reconstruct_expr(
    e: &mut Expr,
    meta_of: &HashMap<u32, u32>,
    elems: &HashMap<u32, u32>,
    encodings: &HashMap<u32, LogicEncoding>,
) {
    // A marked comparison: apply the `numeric_std` rule now that every
    // companion exists. Done before the generic walk so the operands, which are
    // also present inside `inner`, are not rewritten twice.
    if let Expr::MetaCmp {
        ne,
        operands,
        inner,
    } = e
    {
        let ne = *ne;
        let mut resolved = inner.as_ref().clone();
        reconstruct_expr(&mut resolved, meta_of, elems, encodings);
        let unknown = operands
            .iter()
            .filter_map(|operand| companion_read(operand, meta_of))
            .map(|(companion, read)| {
                let n = elems.get(&companion).copied().unwrap_or(0);
                encodings
                    .get(&companion)
                    .map(|encoding| any_unknown(&read, n, encoding))
                    .unwrap_or(Expr::Const(0))
            })
            .reduce(or_expr);
        *e = match unknown {
            // `/=` is the one that goes the other way: unknown operands are
            // definitely not equal.
            Some(unknown) if ne => or_expr(resolved, unknown),
            Some(unknown) => and_expr(resolved, not1(unknown)),
            None => resolved,
        };
        return;
    }
    // A whole-vector comparison with a metavalue operand is false (numeric_std).
    if let Expr::Binary { op, lhs, rhs } = e {
        if matches!(
            op,
            BinOp::Eq
                | BinOp::Ne
                | BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
                | BinOp::SLt
                | BinOp::SLe
                | BinOp::SGt
                | BinOp::SGe
        ) {
            // Per element, not `companion != 0`: a nibble is non-zero for
            // `'L'` and `'H'` too, and those are a weak 0 and a weak 1 that
            // `numeric_std` compares like any other value. The coarse test made
            // a vector holding a pull-up's `'H'` compare false against
            // everything.
            let cond = [companion_read(lhs, meta_of), companion_read(rhs, meta_of)]
                .into_iter()
                .flatten()
                .map(|(companion, read)| {
                    let elems = elems.get(&companion).copied().unwrap_or(0);
                    encodings
                        .get(&companion)
                        .map(|encoding| any_unknown(&read, elems, encoding))
                        .unwrap_or(Expr::Const(0))
                })
                .reduce(|a, b| Expr::Binary {
                    op: BinOp::Or,
                    lhs: Box::new(a),
                    rhs: Box::new(b),
                });
            if let Some(cond) = cond {
                let orig = e.clone();
                *e = Expr::Select {
                    cond: Box::new(cond),
                    then: Box::new(Expr::Const(0)),
                    els: Box::new(orig),
                };
                return;
            }
        }
    }
    // A runtime packed read extracts one bit after a checked shift. Select
    // the corresponding companion nibble with the same offset, not a mux arm
    // per label. Keep the shift's checked operand shared and preserve Old.
    if let Expr::Slice { base, hi: 0, lo: 0 } = e {
        if let Expr::Binary {
            op: BinOp::Shr,
            lhs,
            rhs,
        } = base.as_ref()
        {
            if let Some((companion, read)) = companion_read(lhs, meta_of) {
                if let Some(encoding) = encodings.get(&companion) {
                    let meta = Expr::Binary {
                        op: BinOp::Shr,
                        lhs: Box::new(read),
                        rhs: Box::new(Expr::Binary {
                            op: BinOp::Mul,
                            lhs: rhs.clone(),
                            rhs: Box::new(Expr::Const(4)),
                        }),
                    };
                    *e = logic_element_disc(base, &meta, 0, encoding);
                    return;
                }
            }
        }
    }
    if let Expr::Slice { base, hi, lo } = e {
        if hi == lo {
            if let Expr::Current(vid) | Expr::Old(vid) = base.as_ref() {
                if let Some(&cid) = meta_of.get(&vid.0) {
                    let Some(encoding) = encodings.get(&cid) else {
                        return;
                    };
                    let companion = match base.as_ref() {
                        Expr::Current(_) => Expr::Current(SignalId(cid)),
                        Expr::Old(_) => Expr::Old(SignalId(cid)),
                        _ => unreachable!(),
                    };
                    let elem = *lo;
                    let nibble = Expr::Slice {
                        base: Box::new(companion),
                        hi: 4 * elem + 3,
                        lo: 4 * elem,
                    };
                    let valbit = (**base).clone();
                    let valbit = Expr::Slice {
                        base: Box::new(valbit),
                        hi: *hi,
                        lo: *lo,
                    };
                    *e = Expr::Select {
                        cond: Box::new(not1(logic_disc_in(nibble.clone(), &encoding.binary))),
                        then: Box::new(nibble),
                        els: Box::new(Expr::Select {
                            cond: Box::new(valbit),
                            then: Box::new(Expr::Const(encoding.binary_value(true).unwrap_or(0))),
                            els: Box::new(Expr::Const(encoding.binary_value(false).unwrap_or(0))),
                        }),
                    };
                    return;
                }
            }
        }
    }
    match e {
        Expr::Unary { rhs, .. } => reconstruct_expr(rhs, meta_of, elems, encodings),
        Expr::Binary { lhs, rhs, .. } => {
            reconstruct_expr(lhs, meta_of, elems, encodings);
            reconstruct_expr(rhs, meta_of, elems, encodings);
        }
        Expr::Slice { base, .. } => reconstruct_expr(base, meta_of, elems, encodings),
        Expr::TableLookup { index, .. } => reconstruct_expr(index, meta_of, elems, encodings),
        Expr::Select { cond, then, els } => {
            reconstruct_expr(cond, meta_of, elems, encodings);
            reconstruct_expr(then, meta_of, elems, encodings);
            reconstruct_expr(els, meta_of, elems, encodings);
        }
        Expr::CCall { args, .. } => {
            for a in args {
                reconstruct_expr(a, meta_of, elems, encodings);
            }
        }
        _ => {}
    }
}

/// Preserve the temporal plane of a value read when looking up its metavalue
/// companion. `old(v)` must inspect `old(v$meta)`, not the current companion.
#[cfg(test)]
pub(super) fn companion_read(expr: &Expr, meta_of: &HashMap<u32, u32>) -> Option<(u32, Expr)> {
    match expr {
        Expr::Current(id) => meta_of
            .get(&id.0)
            .copied()
            .map(|companion| (companion, Expr::Current(SignalId(companion)))),
        Expr::Old(id) => meta_of
            .get(&id.0)
            .copied()
            .map(|companion| (companion, Expr::Old(SignalId(companion)))),
        _ => None,
    }
}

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

// --- per-element logical metavalue builders (0/1-valued Exprs) --------------

/// `a & b` (bitwise; on 0/1 operands this is logical and).
#[cfg(test)]
pub(super) fn and_expr(a: Expr, b: Expr) -> Expr {
    Expr::Binary {
        op: BinOp::And,
        lhs: Box::new(a),
        rhs: Box::new(b),
    }
}
/// `a | b`.
#[cfg(test)]
pub(super) fn or_expr(a: Expr, b: Expr) -> Expr {
    Expr::Binary {
        op: BinOp::Or,
        lhs: Box::new(a),
        rhs: Box::new(b),
    }
}
/// Logical `not` of a 0/1 value: `x == 0`.
#[cfg(test)]
pub(super) fn not1(x: Expr) -> Expr {
    Expr::Binary {
        op: BinOp::Eq,
        lhs: Box::new(x),
        rhs: Box::new(Expr::Const(0)),
    }
}
/// Bit `i` of a value expression.
#[cfg(test)]
pub(super) fn bit(e: &Expr, i: u32) -> Expr {
    Expr::Slice {
        base: Box::new(e.clone()),
        hi: i,
        lo: i,
    }
}

/// A test for membership in a discriminant set, emitted as a comparison
/// chain rather than a table read.
#[cfg(test)]
pub(super) fn logic_disc_in(discriminant: Expr, members: &std::collections::HashSet<u64>) -> Expr {
    // In discriminant order: iterating the set directly followed its per-map
    // hash seed, so the same design compiled to `m == 0 or m == 1` in one build
    // and `m == 1 or m == 0` in the next, renumbering everything after it.
    let mut members: Vec<u64> = members.iter().copied().collect();
    members.sort_unstable();
    members
        .into_iter()
        .map(|member| Expr::Binary {
            op: BinOp::Eq,
            lhs: Box::new(discriminant.clone()),
            rhs: Box::new(Expr::Const(member)),
        })
        .reduce(or_expr)
        .unwrap_or(Expr::Const(0))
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

/// The discriminant of element `index`: its companion nibble when the
/// element is a metavalue, otherwise the value plane's bit widened to a
/// discriminant.
#[cfg(test)]
pub(super) fn logic_element_disc(
    value: &Expr,
    meta: &Expr,
    index: u32,
    encoding: &LogicEncoding,
) -> Expr {
    let nibble = Expr::Slice {
        base: Box::new(meta.clone()),
        hi: 4 * index + 3,
        lo: 4 * index,
    };
    let low = encoding.binary_value(false).unwrap_or(0);
    let high = encoding.binary_value(true).unwrap_or(low);
    Expr::Select {
        cond: Box::new(not1(logic_disc_in(nibble.clone(), &encoding.binary))),
        then: Box::new(nibble),
        els: Box::new(Expr::Select {
            cond: Box::new(bit(value, index)),
            then: Box::new(Expr::Const(high)),
            els: Box::new(Expr::Const(low)),
        }),
    }
}

/// Is element `i` of the companion an *unknown*?
///
/// `'L'` and `'H'` are not: `std_logic_1164` defines them as a weak 0 and a
/// weak 1, and both its tables and `numeric_std` treat them as such -- `H and 0`
/// is `'0'`, and `"0000H100" + b` is ordinary arithmetic. Testing the whole
/// discriminant range at or above `'Z'` swept them in, so a vector holding a
/// pull-up's `'H'` poisoned every operation applied to it.
///
/// The exact set comes from `LogicEncoding::to_x01`; no discriminant interval
/// or symbol spelling is known here.
#[cfg(test)]
pub(super) fn meta_bit(m: &Option<Expr>, i: u32, encoding: &LogicEncoding) -> Expr {
    let Some(m) = m else { return Expr::Const(0) };
    let nibble = Expr::Slice {
        base: Box::new(m.clone()),
        hi: 4 * i + 3,
        lo: 4 * i,
    };
    logic_disc_in(nibble, &encoding.unknown)
}

/// Does any element of `m` hold an unknown? The arithmetic rule is all-or-
/// nothing per vector, but it must ask the same question per element as the
/// logical rule -- a bare `companion != 0` also fires on `'L'`/`'H'`, whose
/// discriminants are non-zero but whose values are perfectly definite.
#[cfg(test)]
pub(super) fn any_unknown(m: &Expr, width: u32, encoding: &LogicEncoding) -> Expr {
    let mut acc = Expr::Const(0);
    for i in 0..width {
        acc = or_expr(acc, meta_bit(&Some(m.clone()), i, encoding));
    }
    acc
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

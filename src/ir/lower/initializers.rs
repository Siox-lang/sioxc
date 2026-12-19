//! File-backed, aggregate, and default initializer lowering.

use super::*;

impl<'a> Lowering<'a> {
    /// A ranged signal nothing initializes starts in its range
    /// ([`crate::ir::range_start`]): an `integer<2..5> in` port started at
    /// zero and failed its own range check at time 0, before anything drove
    /// it. An initializer of zero is out of range where this applies, so an
    /// all-zero start is always the absent one.
    pub(super) fn start_ranges_in_range(&mut self) {
        for signal in &mut self.out.signals {
            let start = signal
                .range
                .filter(|_| signal.width <= 64 && signal.init.iter().all(|&word| word == 0))
                .and_then(|range| crate::ir::range_start(range, signal.width));
            if let Some(start) = start {
                signal.init = vec![start];
            }
        }
    }

    /// A `read<T>("path")` initializer's requested type and literal path.
    pub(super) fn fs_read_call(e: &ast::Expr) -> Option<(&ast::Type, &str)> {
        let ast::Expr::Call {
            callee,
            type_args,
            args,
            ..
        } = e
        else {
            return None;
        };
        let ast::Expr::Path(p) = callee.as_ref() else {
            return None;
        };
        if !crate::syntax::is_fs_read_path(p) {
            return None;
        }
        match (type_args.as_slice(), args.as_slice()) {
            ([ast::GenericArg::PositionalType(requested)], [ast::Expr::StrLit { text, .. }]) => {
                Some((requested, text))
            }
            _ => None,
        }
    }

    /// Seed a struct literal's leaves, recursing into a nested literal.
    ///
    /// `{ .p = { .x = 7 } }` names no leaf at `p` — the leaves are `p.x` and
    /// `p.y` — so the field loop used to `continue` past it and the inner
    /// values were dropped without a word, while a sibling scalar field on the
    /// same literal seeded correctly.
    /// Whether `value` is a call at all — `Pair::default()` or `Pair()`, once it is
    /// known to name no declared function, is a default construction rather
    /// than an initializer that failed to fold.
    pub(super) fn is_default_construction(value: &ast::Expr) -> bool {
        matches!(value, ast::Expr::Call { .. })
    }

    /// Whether `value` is a call to a function this compilation declares —
    /// which separates "a body too complex to fold" from a default
    /// construction like `Pair::default()`, whose name resolves to no function at
    /// all and whose structural zeros are the right answer.
    pub(super) fn resolves_to_declared_fn(&self, value: &ast::Expr) -> bool {
        let ast::Expr::Call { callee, .. } = value else {
            return false;
        };
        self.free_fns.get(callee).is_some()
    }

    /// The struct literal a call returns, with the arguments written at the
    /// call substituted for the parameters — so a struct-typed `let` can seed
    /// its fields from `let p: Pair = make(6)` the way it already does from
    /// `let p: Pair = { .a = 6, .b = 7 }`.
    ///
    /// An initializer is a power-on value folded at elaboration, and the scalar
    /// path folds a call: `let a: unsigned<8> = double(6)` is 12. The struct
    /// path folded nothing, because the block that does the folding is reached
    /// only through `locals[name]` and a struct local has no signal under its
    /// bare name — only `p.a`, `p.b`. So every field powered on at zero with no
    /// diagnostic, while the same call written as a separate assignment was
    /// right.
    ///
    /// `None` when the callee is not a known function (`Pair::default()` and
    /// `Pair()` are the structural default, not a call to fold) or its body is
    /// anything but a single returned literal — the caller reports those.
    pub(super) fn struct_literal_from_call(
        &self,
        value: &ast::Expr,
    ) -> Option<(Vec<ast::ConnectArg>, Option<ast::Expr>)> {
        let ast::Expr::Call { callee, args, .. } = value else {
            return None;
        };
        let f = self.free_fns.get(callee)?;
        let body = f.body.as_ref()?;
        let [ast::Stmt::Return {
            value: Some(returned),
            ..
        }] = body.stmts.as_slice()
        else {
            return None;
        };
        let ast::Expr::Construct {
            args: fields,
            spread,
            ..
        } = returned
        else {
            return None;
        };
        // Bind each declared parameter to its argument. `self` takes no
        // argument, so it is skipped rather than consuming one.
        let mut bound: HashMap<String, ast::Expr> = HashMap::new();
        for (param, arg) in f.params.iter().filter(|p| !p.is_self).zip(args) {
            if let Some(name) = param.name.as_ref() {
                bound.insert(name.text.clone(), arg.clone());
            }
        }
        let fields = fields
            .iter()
            .map(|field| ast::ConnectArg {
                field: field.field.clone(),
                value: field.value.as_ref().map(|v| subst_expr_paths(v, &bound)),
                span: field.span,
            })
            .collect();
        Some((
            fields,
            spread.as_deref().map(|s| subst_expr_paths(s, &bound)),
        ))
    }

    /// A call whose body returns one struct literal, as that literal.
    pub(super) fn call_as_struct_literal(&self, value: &ast::Expr) -> Option<ast::Expr> {
        let (args, spread) = self.struct_literal_from_call(value)?;
        Some(ast::Expr::Construct {
            ty: None,
            args,
            spread: spread.map(Box::new),
            span: ast::expr_span(value),
        })
    }

    /// An array-typed initializer other than a literal: a module constant
    /// (`let w: [T; 3] = K`) seeds from its folded elements, and a function
    /// whose body returns one array literal (`= table()`) seeds from that
    /// literal, as a struct initializer does. Anything else, a read of a
    /// signal among them, is E-P021. All of these powered on at zero.
    pub(super) fn seed_array_from(
        &mut self,
        prefix: &str,
        value: &ast::Expr,
        span: crate::diag::Span,
    ) {
        // ...or part of one (`= TABLE[1..2]`, `= TABLE[2..]`), as a `const`
        // already folds it (#357).
        if let Some(&id) = self.locals.get(prefix) {
            let part = match self.const_table_index(value, &self.cur_env) {
                Some(Ok(values)) => Some(values),
                _ => None,
            };
            if self.seed_composite_constant(id, value, part) {
                return;
            }
        }
        let slice = || match self.const_table_index(value, &self.cur_env) {
            Some(Ok(values)) => Some(values),
            _ => None,
        };
        if let Some(values) = self
            .free_fns
            .constant_expr_key(value)
            .and_then(|key| self.const_arrays.get(&key))
            .cloned()
            .or_else(slice)
        {
            if let Some(&id) = self.locals.get(prefix) {
                let words: Option<Vec<u64>> = values
                    .iter()
                    .map(|value| self.constant_expr(value).map(|value| value as u64))
                    .collect();
                match words {
                    Some(words) => self.seed_element_words(id, &words),
                    None => self.report_non_constant_init(prefix, span),
                }
                return;
            }
            let indices = self.local_array.get(prefix).cloned().unwrap_or_default();
            for (folded, index) in values.into_iter().zip(indices) {
                // A row that is an array of vectors in one signal.
                let row = self.locals.get(&format!("{prefix}[{index}]")).copied();
                if let Some(row) = row.filter(|&row| self.signal_composite(row).is_some()) {
                    let width = self.out.signals[row.0 as usize].width;
                    match self.constant_bits(&folded, width) {
                        Some(words) => self.seed_composite_stored(row, words),
                        None => self.report_non_constant_init(prefix, span),
                    }
                    continue;
                }
                // ponytail: scalar elements only; a constant of nested
                // arrays or structs still seeds nothing below the top.
                // A canonical element (`ARR_FN = make_arr()`) is a constant
                // too, and was skipped, powering on at 0 (#701).
                let (Some(word), Some(&id)) = (
                    self.constant_expr(&folded).map(|value| value as u64),
                    self.locals.get(&format!("{prefix}[{index}]")),
                ) else {
                    continue;
                };
                let width = self.out.signals[id.0 as usize].width;
                let masked = if width > 0 && width < 64 {
                    word & ((1u64 << width) - 1)
                } else {
                    word
                };
                self.out.signals[id.0 as usize].init = vec![masked];
            }
            return;
        }
        if let ast::Expr::Call { callee, args, .. } = value {
            if let Some(f) = self.free_fns.get(callee) {
                if let Some(
                    [ast::Stmt::Return {
                        value: Some(ast::Expr::Array { elems, .. }),
                        ..
                    }],
                ) = f.body.as_ref().map(|body| body.stmts.as_slice())
                {
                    let bound: HashMap<String, ast::Expr> = f
                        .params
                        .iter()
                        .filter(|p| !p.is_self)
                        .zip(args)
                        .filter_map(|(param, arg)| {
                            param
                                .name
                                .as_ref()
                                .map(|name| (name.text.clone(), arg.clone()))
                        })
                        .collect();
                    let elems: Vec<ast::Expr> =
                        elems.iter().map(|e| subst_expr_paths(e, &bound)).collect();
                    self.seed_elements(prefix, elems.iter().collect(), span);
                    return;
                }
            }
        }
        // A table of rows or of structs (`MATRIX: [[unsigned<8>; 2]; 2]`,
        // `TABLE: [Entry; 2]`) is folded leaf by leaf (`MATRIX[0][1]`,
        // `TABLE[0].a`), not as one row, and seeded nothing (#618): each
        // leaf seeds the signal's leaf of the same path.
        if let Some(key) = self.free_fns.constant_expr_key(value) {
            // An array of structs in one signal: each element's leaves in
            // its field.
            if let Some(&id) = self.locals.get(prefix) {
                if self.seed_composite_leaves(prefix, id, &key) {
                    return;
                }
            }
            let mut leaves: Vec<(String, u64)> = self
                .const_values
                .iter()
                .filter_map(|(name, value)| {
                    let rest = name
                        .strip_prefix(&key)
                        .filter(|rest| rest.starts_with('['))?;
                    let word = match value {
                        Expr::Const(word) => *word,
                        other => self.constant_expr(other)? as u64,
                    };
                    Some((rest.to_string(), word))
                })
                .collect();
            // A leaf's code, where it has one: `consts` holds the number the
            // source gives an enum's value.
            let numbers = self.consts.iter();
            let numbers = numbers.filter(|(name, _)| !self.const_values.contains_key(*name));
            leaves.extend(numbers.filter_map(|(name, value)| {
                let rest = name
                    .strip_prefix(&key)
                    .filter(|rest| rest.starts_with('['))?;
                Some((rest.to_string(), *value as u64))
            }));
            let mut seeded = false;
            let mut rows: HashMap<SignalId, Vec<(u32, u64)>> = HashMap::new();
            for (rest, word) in leaves {
                let path = format!("{prefix}{rest}");
                let Some(&id) = self.locals.get(&path) else {
                    // An element of a row that is one packed signal.
                    if let Some((row, position)) = self.packed_element(&path) {
                        rows.entry(row).or_default().push((position, word));
                    }
                    continue;
                };
                let width = self.out.signals[id.0 as usize].width;
                let masked = if width > 0 && width < 64 {
                    word & ((1u64 << width) - 1)
                } else {
                    word
                };
                self.out.signals[id.0 as usize].init = vec![masked];
                seeded = true;
            }
            for (id, codes) in rows {
                self.seed_packed_codes(id, &codes);
                seeded = true;
            }
            if seeded {
                return;
            }
        }
        if !Self::is_default_construction(value) {
            self.report_non_constant_init(prefix, span);
        }
    }

    /// Seed a struct-typed signal's leaves from a literal, so unnamed fields
    /// take their declared defaults.
    pub(super) fn seed_struct_literal(
        &mut self,
        prefix: &str,
        struct_name: Option<&str>,
        args: &[ast::ConnectArg],
        spread: Option<&ast::Expr>,
        span: crate::diag::Span,
    ) {
        // `{ ..base, .x = v }` takes every leaf from `base` first, so the
        // explicit fields below overwrite what they name. Without this the
        // fields the literal did not mention powered on at 0 rather than at
        // the base's value, while the ones it did name seeded correctly.
        // A struct constant base (`{ ..BASE, .a = 99 }`) seeds from its
        // folded fields, as `let p: Pair = BASE;` does (#699).
        let from_constant = spread.is_some_and(|base| self.seed_from_struct_const(prefix, base));
        if let Some(base) = spread.and_then(expr_path).filter(|_| !from_constant) {
            let from = format!("{base}.");
            let leaves: Vec<(String, SignalId)> = self
                .locals
                .iter()
                .filter(|(name, _)| name.starts_with(&from))
                .map(|(name, id)| (name.clone(), *id))
                .collect();
            for (name, src) in leaves {
                let target = format!("{prefix}.{}", &name[from.len()..]);
                if let Some(&dst) = self.locals.get(&target) {
                    let init = self.out.signals[src.0 as usize].init.clone();
                    self.out.signals[dst.0 as usize].init = init;
                }
            }
        }
        let fields: Vec<(String, ast::Type)> = struct_name
            .and_then(|h| self.structs.get(h))
            .map(|sd| {
                sd.fields
                    .iter()
                    .map(|f| (f.name.text.clone(), f.ty.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for (i, arg) in args.iter().enumerate() {
            // Named (`.a = 1`) or positional (bound by declaration order).
            let field = match &arg.field {
                Some(f) => Some(f.text.clone()),
                None => fields.get(i).map(|(n, _)| n.clone()),
            };
            let (Some(field), Some(value)) = (field, arg.value.as_ref()) else {
                continue;
            };
            let path = format!("{prefix}.{field}");
            // A struct-typed field's value is read against *that field's*
            // type, so a positional literal nested inside a named one
            // (`{ .inner = { 1, 2 }, .tag = 9 }`) is a struct literal too. It
            // stayed a concat and seeded nothing.
            let field_ty = fields.iter().find(|(n, _)| *n == field).map(|(_, t)| t);
            let value = &self.as_struct_literal(field_ty, value);
            // `.p = Pt::default()`: a call returning one literal is that
            // literal, as a struct local's initializer folds it (#708).
            let folded = self.call_as_struct_literal(value);
            let value = folded.as_ref().unwrap_or(value);
            // A field whose value is itself an aggregate names no leaf of its
            // own, so each of these used to fall through the lookup below and
            // seed nothing — silently, and without even reaching the
            // non-constant check.
            match value {
                ast::Expr::Construct {
                    args: inner,
                    spread: inner_spread,
                    ..
                } => {
                    let inner_ty = fields
                        .iter()
                        .find(|(n, _)| *n == field)
                        .and_then(|(_, ty)| self.free_fns.type_head_key(ty));
                    self.seed_struct_literal(
                        &path,
                        inner_ty.as_deref(),
                        inner,
                        inner_spread.as_deref(),
                        span,
                    );
                    continue;
                }
                // `{ .arr = [4, 5, 6] }` seeds `arr[0..2]`.
                ast::Expr::Array { elems, .. } => {
                    self.seed_elements(&path, elems.iter().collect::<Vec<_>>(), span);
                    continue;
                }
                // `{ .name = "abc" }` seeds one element per character.
                ast::Expr::StrLit { text, .. } if self.local_array.contains_key(&path) => {
                    let indices = self.local_array.get(&path).cloned().unwrap_or_default();
                    for (c, i) in text.chars().zip(&indices) {
                        if let Some(&id) = self.locals.get(&format!("{path}[{i}]")) {
                            let en = self.out.signals[id.0 as usize].enum_type.clone();
                            let v = en
                                .and_then(|e| self.char_disc(c, &e))
                                .unwrap_or(c as u32 as u64);
                            self.out.signals[id.0 as usize].init = vec![v];
                        }
                    }
                    continue;
                }
                _ => {}
            }
            // Only constants seed an init. A non-constant is *not* lowered as
            // a driver here, whatever the comment used to claim: `{ .y = src +
            // 1 }` left `p.y` at 0 for every value of `src`, and the undriven
            // lint does not reach a struct leaf, so nothing said anything.
            let Some(&id) = self.locals.get(&path) else {
                continue;
            };
            // The field's own enum type resolves a character literal
            // (`.state = 'Z'`) to its variant.
            if !self.seed_constant_leaf(id, value) {
                self.report_non_constant_init(&path, span);
            }
        }
    }

    /// Seed each element of an array-valued field or local from a literal.
    pub(super) fn seed_elements(
        &mut self,
        prefix: &str,
        elems: Vec<&ast::Expr>,
        span: crate::diag::Span,
    ) {
        if let Some(&id) = self.locals.get(prefix) {
            // From the highest position down, so from the first label.
            let count = self.out.signals[id.0 as usize].width / self.signal_field(id);
            let positions = (0..count).rev().zip(elems);
            let elements: Vec<(u32, &ast::Expr)> = positions.collect();
            if !self.seed_packed(id, &elements) {
                self.report_non_constant_init(prefix, span);
            }
            return;
        }
        let indices = self.local_array.get(prefix).cloned().unwrap_or_default();
        for (elem, i) in elems.into_iter().zip(indices) {
            let path = format!("{prefix}[{i}]");
            if let (true, ast::Expr::Array { elems, .. }) = (self.locals.contains_key(&path), elem)
            {
                self.seed_elements(&path, elems.iter().collect(), span);
                continue;
            }
            let Some(&id) = self.locals.get(&path) else {
                if self.local_array.contains_key(&path) {
                    if let ast::Expr::Array { elems, .. } = elem {
                        self.seed_elements(&path, elems.iter().collect(), span);
                    }
                    continue;
                }
                // An element that is itself a struct has no scalar leaf of its
                // own — its fields are `ps[0].a` — so the lookup above found
                // nothing and the element was skipped in silence, leaving every
                // field of every element at zero. It is a struct literal in
                // element position, read against the element's type like any
                // other.
                if let Some(struct_name) = self.local_struct.get(&path).cloned() {
                    // `[Pt::default(), ..]`: a call returning one literal is
                    // that literal; it was skipped and zeroed (#708).
                    let folded = self.call_as_struct_literal(elem);
                    let elem = folded.as_ref().unwrap_or(elem);
                    match elem {
                        ast::Expr::Construct { args, spread, .. } => self.seed_struct_literal(
                            &path,
                            Some(&struct_name),
                            args,
                            spread.as_deref(),
                            span,
                        ),
                        _ => {
                            if let Some(args) = self.positional_struct_args(&struct_name, elem) {
                                self.seed_struct_literal(
                                    &path,
                                    Some(&struct_name),
                                    &args,
                                    None,
                                    span,
                                );
                            }
                        }
                    }
                }
                continue;
            };
            if !self.seed_constant_leaf(id, elem) {
                self.report_non_constant_init(&path, span);
            }
        }
    }

    /// The elements of a family literal: a constructor of a newtype over an
    /// array given an array literal, `States([a, b, c])` or an indexed
    /// unsized family's `[States; 3]([..])`. It is that array, element `k` at
    /// the vector's lowest label plus `k` (#774).
    pub(super) fn family_literal<'e>(&self, e: &'e ast::Expr) -> Option<&'e [ast::Expr]> {
        let ast::Expr::Call { callee, args, .. } = e else {
            return None;
        };
        let [ast::Expr::Array { elems, .. }] = args.as_slice() else {
            return None;
        };
        let path = match callee.as_ref() {
            ast::Expr::Path(path) => path,
            ast::Expr::Index { base, .. } => match base.as_ref() {
                ast::Expr::Path(path) => path,
                _ => return None,
            },
            _ => return None,
        };
        let family = self.structs.get(&self.free_fns.struct_path_key(path)?)?;
        (family.fields.is_empty() && matches!(family.base, Some(ast::Type::Indexed { .. })))
            .then_some(elems.as_slice())
    }

    /// Seed a packed vector's power-on value from a family literal: each
    /// element's value bit at its position, and its discriminant in the
    /// companion where its encoding is not binary (`State::Done`). `false`
    /// when an element is not constant.
    pub(super) fn seed_family_literal(
        &mut self,
        id: SignalId,
        name: &str,
        elements: &[ast::Expr],
    ) -> bool {
        let Some(positions) = self.packed_positions(name) else {
            return false;
        };
        let Some(low) = positions.iter().map(|(label, _)| *label).min() else {
            return false;
        };
        let mut placed = Vec::new();
        for (k, value) in elements.iter().enumerate() {
            let label = low + k as i64;
            let Some(&(_, position)) = positions.iter().find(|(at, _)| *at == label) else {
                return false;
            };
            placed.push((position, value));
        }
        self.seed_packed(id, &placed)
    }

    /// Seed elements of a packed signal, each at its position. `false` when
    /// one is not constant.
    fn seed_packed(&mut self, id: SignalId, elements: &[(u32, &ast::Expr)]) -> bool {
        if self.signal_composite(id).is_some() {
            return self.seed_composite(id, elements);
        }
        let element = self.signal_element(id).cloned();
        let mut codes = Vec::new();
        for &(position, value) in elements {
            let Some(code) = self.const_init_value(value, element.as_deref(), false) else {
                return false;
            };
            codes.push((position, code));
        }
        self.seed_packed_codes(id, &codes);
        true
    }

    /// The packed signal and the position in it of an element's path, `m[0][3]`.
    fn packed_element(&self, path: &str) -> Option<(SignalId, u32)> {
        let (row, label) = path.strip_suffix(']')?.rsplit_once('[')?;
        let label: i64 = label.parse().ok()?;
        let positions = self.packed_positions(row)?;
        let (_, position) = positions.into_iter().find(|(at, _)| *at == label)?;
        Some((*self.locals.get(row)?, position))
    }

    /// Seed the elements of a packed signal from the first one on.
    pub(super) fn seed_element_words(&mut self, id: SignalId, codes: &[u64]) {
        let count = self.out.signals[id.0 as usize].width / self.signal_field(id);
        let positions = (0..count).rev().zip(codes.iter().copied());
        let codes: Vec<(u32, u64)> = positions.collect();
        self.seed_packed_codes(id, &codes);
    }

    /// Each element's code, or its value bit and its discriminant in the
    /// companion where that bit does not tell it.
    fn seed_packed_codes(&mut self, id: SignalId, elements: &[(u32, u64)]) {
        if self.signal_composite(id).is_some() {
            self.seed_composite_numbers(id, elements);
            return;
        }
        if self.code_elements.contains_key(&id.0) {
            let field = self.signal_field(id);
            let signal = &mut self.out.signals[id.0 as usize];
            signal.init.resize(signal.width.div_ceil(64) as usize, 0);
            for &(position, code) in elements {
                let at = ElementSpan::one(position, field).bits().1;
                let mask = u64::MAX >> (64 - field);
                let word = &mut signal.init[at as usize / 64];
                *word = *word & !(mask << (at % 64)) | (code & mask) << (at % 64);
            }
            return;
        }
        let element = self.out.array_element_enums.get(&id.0).cloned();
        let encoding = element
            .as_deref()
            .and_then(|element| self.logic_encoding(element))
            .cloned();
        let signal = &mut self.out.signals[id.0 as usize];
        let Some(encoding) = encoding else {
            signal.init = vec![0u64; signal.width.div_ceil(64).max(1) as usize];
            for &(position, bit) in elements {
                signal.init[position as usize / 64] |= (bit & 1) << (position % 64);
            }
            return;
        };
        let zero = encoding.binary_value(false).unwrap_or(0);
        let mut codes = vec![zero; signal.width as usize];
        for &(position, code) in elements {
            codes[position as usize] = code;
        }
        let (value, meta) = encoding.packed(&codes);
        signal.init = value;
        if meta.iter().any(|&word| word != 0) {
            self.ensure_meta_companion(id, meta);
        }
    }

    /// Every constant storage leaf owns both its value bits and literal
    /// metadata. Array elements and struct fields must not silently use a
    /// value-only initializer while an equivalent scalar retains X/Z.
    pub(super) fn seed_constant_leaf(&mut self, id: SignalId, expression: &ast::Expr) -> bool {
        if self.code_elements.contains_key(&id.0) {
            let value = self.lower_for_signal(expression, id);
            let width = self.out.signals[id.0 as usize].width;
            let words = self.constant_bits(&value, width);
            let constant = words.is_some();
            if let Some(words) = words {
                self.out.signals[id.0 as usize].init = words;
            }
            return constant;
        }
        let signal = &self.out.signals[id.0 as usize];
        let Some(mut words) =
            self.const_init_words(expression, signal.enum_type.as_deref(), signal.char)
        else {
            return false;
        };
        let width = signal.width;
        if width > 0 {
            words.truncate(width.div_ceil(64) as usize);
            if !width.is_multiple_of(64) && words.len() == width.div_ceil(64) as usize {
                if let Some(last) = words.last_mut() {
                    *last &= (1u64 << (width % 64)) - 1;
                }
            }
        }
        self.out.signals[id.0 as usize].init = words;
        if let Some((_, Some(codes))) = self.bit_string_words(expression) {
            let codes = (0..width).zip(codes).collect::<Vec<_>>();
            self.seed_packed_codes(id, &codes);
        }
        true
    }

    /// An initializer is a power-on value, folded at elaboration (spec 3.29).
    /// One that reads another signal cannot fold, and every site that seeds an
    /// init — scalar, struct field, array element — used to drop it in
    /// silence, leaving the signal at its type's default. A driver is the
    /// spelling that computes from other signals, and is a different thing:
    /// continuous rather than once.
    /// Seed a struct local's leaves from a whole struct constant
    /// (`let p: Pair = K`). `false` when `value` names no struct constant, so
    /// the caller can fall through to its diagnostic.
    pub(super) fn seed_from_struct_const(&mut self, prefix: &str, value: &ast::Expr) -> bool {
        let Some(fields) = self
            .free_fns
            .constant_expr_key(value)
            .and_then(|key| self.const_struct_value(&key))
            .or_else(|| expr_path(value).and_then(|name| self.const_struct_value(&name)))
        else {
            return false;
        };
        // A power-on value is words. A leaf read through another constant
        // (`.inner = K_INNER`) is a source value, folded to its word here
        // (#627); a constant computed by a call is folded only as a value
        // (ponytail: no Expr evaluator yet).
        let mut words = Vec::new();
        // A vector with metavalues (`.a = "X1"`) is no number: it seeds its
        // codes, element by element, and an array of vectors its stored bits.
        let mut coded = Vec::new();
        let mut stored = Vec::new();
        for (field, value) in fields {
            let word = match &value {
                Expr::Const(word) => Some(*word),
                other => self.constant_expr(other).map(|word| word as u64),
            };
            if let Some(word) = word {
                words.push((field, word));
                continue;
            }
            let path = format!("{prefix}.{field}");
            let Some(&id) = self.locals.get(&path) else {
                // An element of an array of vectors seeded whole below.
                let whole = (path.rsplit_once('['))
                    .and_then(|(array, _)| self.locals.get(array))
                    .is_some_and(|&array| self.signal_composite(array).is_some());
                if whole {
                    continue;
                }
                return false;
            };
            let width = self.out.signals[id.0 as usize].width;
            if self.signal_composite(id).is_some() {
                let Some(bits) = self.constant_bits(&value, width) else {
                    return false;
                };
                stored.push((id, bits));
                continue;
            }
            let Some(codes) = self.constant_codes(&value, width) else {
                return false;
            };
            coded.push((id, codes));
        }
        for (id, bits) in stored {
            self.seed_composite_stored(id, bits);
        }
        for (id, codes) in coded {
            self.seed_packed_codes(id, &codes);
        }
        let mut parts: HashMap<SignalId, Vec<(u32, u64)>> = HashMap::new();
        for (field, word) in words {
            let path = format!("{prefix}.{field}");
            let Some(&id) = self.locals.get(&path) else {
                // An element of a field that is one packed signal.
                if let Some((signal, position)) = self.packed_element(&path) {
                    parts.entry(signal).or_default().push((position, word));
                }
                continue;
            };
            let width = self.out.signals[id.0 as usize].width;
            let masked = if width > 0 && width < 64 {
                word & ((1u64 << width) - 1)
            } else {
                word
            };
            self.out.signals[id.0 as usize].init = vec![masked];
        }
        for (id, codes) in parts {
            self.seed_packed_codes(id, &codes);
        }
        true
    }

    /// The code of each of the `elements` of a constant vector `value` that
    /// holds metavalues, by position from the lowest: what its read recorded.
    fn constant_codes(&self, value: &Expr, elements: u32) -> Option<Vec<(u32, u64)>> {
        let Expr::Canonical { value: id, .. } = value else {
            return None;
        };
        let codes = self.leaf_codes_of(*id, elements)?;
        let groups = crate::ir::storage::CODE_GROUPS;
        let words = self.constant_bits(&codes, elements.checked_mul(groups)?)?;
        let bit = |at: u32| {
            words
                .get(at as usize / 64)
                .map_or(0, |word| word >> (at % 64) & 1)
        };
        Some(
            (0..elements)
                .map(|element| {
                    let parts = crate::ir::storage::group_parts(groups, elements, element, 1);
                    let code = (0..)
                        .zip(parts)
                        .fold(0, |code, (group, part)| code | bit(part.whole) << group);
                    (element, code)
                })
                .collect(),
        )
    }

    /// A *positional* struct literal, as the named form's arguments.
    ///
    /// `{ 6, 7 }` carries no field names, so it lexes as a bit concatenation
    /// and every struct-typed use of it saw a concat where `{ .a = 6, .b = 7 }`
    /// gives a construction. Nothing bound the parts to fields, so a `let`
    /// initialized this way seeded nothing and an assignment written this way
    /// was dropped entirely — its leaves then reported as never driven.
    /// Binding part *i* to declared field *i* is what the named form means.
    ///
    /// Which reading applies is decided by the *assigned type*, not by the
    /// shape of the braces: against a struct these braces are a struct
    /// literal, against an array or packed vector they stay a concatenation.
    /// So this is keyed on the target's struct name, and a part count that
    /// does not match the field count binds what it can — the fields left
    /// unbound are then reported by the checks that already look for them.
    pub(super) fn positional_struct_args(
        &self,
        struct_name: &str,
        value: &ast::Expr,
    ) -> Option<Vec<ast::ConnectArg>> {
        let ast::Expr::Concat { parts, span } = value else {
            return None;
        };
        let declared = self.structs.get(struct_name)?;
        Some(
            parts
                .iter()
                .zip(&declared.fields)
                .map(|(part, field)| ast::ConnectArg {
                    field: Some(field.name.clone()),
                    value: Some(part.clone()),
                    span: *span,
                })
                .collect(),
        )
    }

    /// The one argument of a newtype over an array (`struct Vector<T, N:
    /// integer>([T; N])`, a struct of the position `.0`) given an array literal,
    /// as it is written (`= [1, 2]`) or converted (`= Vector<..>([1, 2])`).
    pub(super) fn newtype_array_args(
        &self,
        struct_name: &str,
        value: &ast::Expr,
    ) -> Option<Vec<ast::ConnectArg>> {
        let declared = self.structs.get(struct_name)?;
        let [field] = declared.fields.as_slice() else {
            return None;
        };
        if field.name.text != "0" {
            return None;
        }
        let array = match value {
            ast::Expr::Array { .. } => value,
            ast::Expr::Call { callee, args, .. }
                if matches!(callee.as_ref(), ast::Expr::Path(path)
                    if path.segments.last().map(|s| s.text.as_str())
                        == struct_name.rsplit("::").next()) =>
            {
                match args.as_slice() {
                    [array @ ast::Expr::Array { .. }] => array,
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some(vec![ast::ConnectArg {
            field: Some(field.name.clone()),
            value: Some(array.clone()),
            span: ast::expr_span(value),
        }])
    }

    /// `value` as a struct literal when the type it is being assigned to is a
    /// struct: a positional `{ 6, 7 }` becomes the named form, and anything
    /// else is returned unchanged.
    ///
    /// Every position that knows its destination's type goes through here — a
    /// field of an enclosing literal, an instance's port connection, a
    /// function's parameter and its return — so the one rule ("the assigned
    /// type decides how to read the braces") is applied in one way rather than
    /// re-derived per site.
    pub(super) fn as_struct_literal(&self, ty: Option<&ast::Type>, value: &ast::Expr) -> ast::Expr {
        let Some(args) = ty
            .and_then(|ty| self.free_fns.type_head_key(ty))
            .and_then(|head| self.positional_struct_args(&head, value))
        else {
            return value.clone();
        };
        ast::Expr::Construct {
            ty: None,
            args,
            spread: None,
            span: ast::expr_span(value),
        }
    }

    /// A struct constant's folded fields, keyed off the dotted entries
    /// `fold_const` left in the constant table. `None` when `name` names no
    /// struct constant.
    pub(super) fn const_struct_value(&self, name: &str) -> Option<Vec<(String, Expr)>> {
        // `K.a` is field `a`; `[T; 0].x` is leaf `[0].x` of `T`.
        let mut fields: Vec<(String, Expr)> = self
            .const_values
            .iter()
            .filter_map(|(key, value)| {
                let rest = key.strip_prefix(name)?;
                let leaf = match rest.strip_prefix('.') {
                    Some(field) => field,
                    None if rest.starts_with('[') => rest,
                    None => return None,
                };
                Some((leaf.to_string(), value.clone()))
            })
            .collect();
        if fields.is_empty() {
            return None;
        }
        // Leaves are matched by name downstream; a stable order only keeps the
        // emitted IR reproducible.
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        Some(fields)
    }

    /// A struct constant's `(field, value)` pairs. A named argument binds by
    /// name; a positional one binds to the declared field at that position, so
    /// both spellings of a literal fold the same way. `None` when the type is
    /// not a known struct or an argument carries no value.
    pub(super) fn const_struct_fields(
        &self,
        ty: &ast::Type,
        args: &[ast::ConnectArg],
    ) -> Option<Vec<(String, ast::Expr)>> {
        let declared = self.structs.get(&self.free_fns.type_head_key(ty)?)?;
        let mut out = Vec::new();
        for (position, arg) in args.iter().enumerate() {
            let field = match &arg.field {
                Some(name) => name.text.clone(),
                None => declared.fields.get(position)?.name.text.clone(),
            };
            out.push((field, arg.value.clone()?));
        }
        Some(out)
    }

    /// Report a `let` initializer that is not constant (E-P021). An initializer
    /// is a power-on value folded at elaboration, so one reading another signal
    /// cannot be honoured.
    pub(super) fn report_non_constant_init(&mut self, name: &str, span: crate::diag::Span) {
        self.sink.emit(
            crate::diag::Diagnostic::error(format!(
                "the initializer for `{name}` is not a constant"
            ))
            .with_code(crate::diag::codes::NON_CONSTANT_INITIALIZER)
            .at(span)
            .help(format!(
                "an initializer is the signal's power-on value and is folded at \
                 elaboration. To compute it from other signals, drive it instead: \
                 declare `{name}` without a value, then assign it"
            )),
        );
    }

    /// Constants use the source arena too, including their evaluation spans.
    /// This is deliberately independent of hardware signal lookup: an unknown
    /// constant must defer to the next fixed-point round, not read storage.
    pub(super) fn lower_const_value(
        &self,
        expression: &ast::Expr,
        scope: &HashMap<String, i64>,
    ) -> Option<Expr> {
        let span = ast::expr_span(expression);
        match expression {
            ast::Expr::Int { text, .. } if text.contains('.') => {
                text.replace('_', "").parse().ok().map(Expr::Real)
            }
            ast::Expr::Int { text, .. } => integer_const(text),
            ast::Expr::Path(path) => self.free_fns.constant_path_key(path).and_then(|key| {
                self.const_values
                    .get(&key)
                    .cloned()
                    .or_else(|| scope.get(&key).map(|value| Expr::Const(*value as u64)))
            }),
            ast::Expr::Unary { op, rhs, .. } => {
                let rhs = self.lower_const_value(rhs, scope)?;
                let operation = match op {
                    ast::UnOp::Neg => ProcessUnaryOp::Neg,
                    ast::UnOp::Not => ProcessUnaryOp::Not,
                    // A user operator runs its impl: not a constant here.
                    ast::UnOp::Custom { .. } => return None,
                };
                Some(self.source_values.borrow_mut().unary(operation, &rhs, span))
            }
            ast::Expr::Binary { op, lhs, rhs, .. } => {
                let operation = lower_binop(op.clone())?;
                let lhs = self.lower_const_value(lhs, scope)?;
                let rhs = self.lower_const_value(rhs, scope)?;
                Some(self.source_binary(operation, &lhs, &rhs, span))
            }
            ast::Expr::IfExpr {
                cond, then, els, ..
            } => {
                let cond = self.lower_const_value(cond, scope)?;
                let then = self.lower_const_value(then, scope)?;
                let els = self.lower_const_value(els, scope)?;
                Some(self.source_select(&cond, &then, &els, span))
            }
            // A user `impl Suffix` (`4kB`) is its function's value, and a
            // fractional number scales exactly (`1.5ns` is 1_500_000 fs).
            // Only an integer one with a fixed scale folded, so `const MEM:
            // Bytes = 4kB` read 4 and `1.5ns` did not fold at all (#247).
            ast::Expr::SuffixLit { text, suffix, .. } => {
                let builtin = ast::suffix_scale(&suffix.text);
                // A user `impl Suffix` scales by its own body: `1.5scale10`
                // read as unscaled 1.5 and did not fold, and `2.0scale10` as
                // 2 (#716). The fixed-scale units keep the exact path below.
                if builtin.is_none() {
                    if let Some(value) =
                        self.suffix_impls
                            .get(&suffix.text)
                            .and_then(|(_, function)| {
                                super::source_processes::fold_real_suffix(function, text)
                            })
                    {
                        return Some(Expr::Real(value));
                    }
                    if let Some(Val::Scalar(value)) = self.inline_suffix(expression) {
                        return Some(value);
                    }
                }
                let scale = builtin.unwrap_or(1);
                if text.contains('.') {
                    let scaled = text.replace('_', "").parse::<f64>().ok()? * scale as f64;
                    return (scaled.fract() == 0.0 && scaled >= 0.0 && scaled < u64::MAX as f64)
                        .then_some(Expr::Const(scaled as u64));
                }
                if let Some(Val::Scalar(value)) = self.inline_suffix(expression) {
                    return Some(value);
                }
                Some(self.source_binary(
                    BinOp::Mul,
                    &integer_const(text)?,
                    &Expr::Const(scale as u64),
                    span,
                ))
            }
            _ => None,
        }
    }

    /// Literal/constant initializers retain every low-word-first ABI word.
    pub(super) fn const_init_words(
        &self,
        expression: &ast::Expr,
        target: Option<&str>,
        is_char: bool,
    ) -> Option<Vec<u64>> {
        if let Some((value, _)) = self.bit_string_words(expression) {
            return Some(value);
        }
        // Arithmetic on literals alone is exact, as in a testbench local:
        // `0 - 17262465143367426459` wrapped in the 64-bit kernel. A negative
        // value is sign-extended; the caller truncates to the signal's width.
        if !matches!(expression, ast::Expr::Int { .. }) {
            if let Some(value) = super::source_processes::literal_arithmetic(expression) {
                let pattern = value as u128;
                let fill = if value < 0 { u64::MAX } else { 0 };
                let mut words = vec![pattern as u64, (pattern >> 64) as u64];
                words.resize(64, fill);
                return Some(words);
            }
        }
        // An element of a constant table (`= TABLE[1]`, #357).
        if let Some(Err(element)) = self.const_table_index(expression, &self.cur_env) {
            match element {
                Expr::Const(value) => return Some(vec![value]),
                Expr::WideConst(words) => return Some(words),
                _ => {}
            }
        }
        match self.lower_const_value(expression, &self.cur_env) {
            Some(Expr::WideConst(words)) => Some(words),
            Some(Expr::Const(value)) => Some(vec![value]),
            // A `real` constant initializes with its IEEE bits (#716).
            Some(Expr::Real(value)) => Some(vec![value.to_bits()]),
            _ => self
                .const_init_value(expression, target, is_char)
                .map(|value| vec![value]),
        }
    }

    /// The initial value of a constant `let` initializer, folded at compile
    /// time into a signal's power-on `init`. Two shapes reach here:
    /// **literals** — a real's f64 bits, or a character's position in its enum
    /// (a `'g'` has no intrinsic value; its type gives it one) — and **enum
    /// variants** — `Color::Red`, or `Bool`'s `true`/`false`, resolved to their
    /// discriminant. An integer or const-fn expression folds through
    /// `eval_const_fns`. A string initializer is a `Char` array, not a scalar,
    /// so it is written element-wise elsewhere, not here.
    pub(super) fn const_init_value(
        &self,
        e: &ast::Expr,
        target: Option<&str>,
        is_char: bool,
    ) -> Option<u64> {
        match e {
            // `exists("cfg.bin")`: compile-time I/O like a `read` initializer,
            // relative to the source. The checker allowed it here and lowering
            // reported it as not a constant (#585). `Bool` is `false`, `true`.
            ast::Expr::Call { callee, args, .. }
                if matches!(callee.as_ref(), ast::Expr::Path(path)
                if matches!(
                    path.segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().as_slice(),
                    ["exists"] | ["fs", "exists"] | ["std", "fs", "exists"]
                )) =>
            {
                let [ast::Expr::StrLit { text, .. }] = args.as_slice() else {
                    return None;
                };
                Some(u64::from(self.base_dir.join(text).exists()))
            }
            // `let s: Mode = Mode();`: a scalar's default construction is a
            // constant, as a struct's and an array's already were (#703).
            ast::Expr::Call { callee, args, .. }
                if args.is_empty() && !self.resolves_to_declared_fn(e) =>
            {
                match self.lower_new(callee, args)? {
                    Val::Scalar(Expr::Const(value)) => Some(value),
                    _ => None,
                }
            }
            // --- literals: a value read as bits ---
            ast::Expr::Int { text, .. } if text.contains('.') => {
                text.replace('_', "").parse::<f64>().ok().map(f64::to_bits)
            }
            // A character reads by its position in the target enum (VHDL
            // `T'pos`), else std's default logic type. No value table here.
            // A `Char` target reads it through the Unicode table (its code
            // point), as `typed_char_literal` does for an operand. Only the
            // enum paths were tried here, and `Char` is a kernel type with no
            // variants, so `let c: Char = 'A';` folded to nothing — and once
            // a non-constant initializer became an error, that turned into
            // "the initializer for `c` is not a constant" on an obviously
            // constant character.
            ast::Expr::CharLit { ch, .. } if is_char => Some(*ch as u32 as u64),
            ast::Expr::CharLit { ch, .. } => target
                .and_then(|en| self.char_disc(*ch, en))
                .or_else(|| self.char_disc(*ch, DEFAULT_LOGIC_TYPE)),
            // --- enum variants: a name resolved to its discriminant ---
            // Includes `Bool`'s `true`/`false` (desugared to `Bool::true` etc.).
            ast::Expr::Path(p) if p.segments.len() >= 2 => self.enum_variant_path(p),
            // A bit string's value bits (`let v: unsigned<8> = x"AB"`, `"1X10"`);
            // its metavalues are carried separately. Only a packed vector's
            // reaches here: a `[Char]` flattens.
            ast::Expr::BitStrLit { .. } | ast::Expr::StrLit { .. } => {
                self.bit_string_words(e)?.0.first().copied()
            }
            // --- integer / const-fn arithmetic ---
            // A newtype constructor is value-transparent, so `let b: Byte =
            // Byte(200);` seeds 200. `eval_const_fns` has no rule for a call,
            // so the signal kept its default and read 0.
            ast::Expr::Call { callee, args, .. }
                if (match callee.as_ref() {
                    ast::Expr::Path(path) => self.free_fns.struct_path_key(path),
                    _ => None,
                })
                .and_then(|name| self.structs.get(&name).cloned())
                .is_some_and(|s| s.fields.is_empty() && s.base.is_some()) =>
            {
                self.const_init_value(args.first()?, target, is_char)
            }
            _ => eval_const_fns(e, &self.cur_env, &self.free_fns, 0).map(|v| v as u64),
        }
    }

    /// Fold each `impl Default for T { fn default() -> T { return <const>; } }` to the
    /// type's uninitialized default value. Runs after `impls`/`enum_variants`
    /// are collected.
    pub(super) fn compute_new_defaults(&self) -> HashMap<String, u64> {
        let mut out = HashMap::new();
        // Trait impls land in `op_impls` keyed by (trait, type); `impl Default for T`
        // has a `default()` whose constant body is `T`'s uninitialized default.
        for (tr, ty, fns) in self.op_impls.iter() {
            if tr != "Default" {
                continue;
            }
            for (f, _) in fns {
                if f.name.text != "default" {
                    continue;
                }
                if let Some(body) = &f.body {
                    for st in &body.stmts {
                        if let ast::Stmt::Return { value: Some(e), .. } = st {
                            let is_char = ty == "Char"
                                || struct_derives_kernel(ty, "Char", &self.structs, &self.free_fns);
                            if let Some(v) = self.const_init_value(e, Some(ty), is_char) {
                                out.insert(ty.to_owned(), v);
                            }
                        }
                    }
                }
            }
        }
        out
    }
}

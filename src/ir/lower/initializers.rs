//! File-backed, aggregate, and default initializer lowering.

use super::composites::place_bits;
use super::*;
use std::collections::BTreeMap;

/// A power-on value's planes: value words and element discriminants, low
/// word first (the second empty when no element is a metavalue).
type Planes = (Vec<u64>, Vec<u64>);

/// Bits stored in a signal: the lowest one, the words and how many.
type InitialField = (u32, Vec<u64>, u32);

/// A leaf of an initial value, where it is stored.
enum InitialLeaf {
    /// All of a signal: its value plane and its elements' codes.
    Signal(SignalId, Planes),
    /// The code of an element of a packed signal, at its position.
    Element(SignalId, u32, u64),
    /// A part of an array of vectors or structs in one signal.
    Field(SignalId, InitialField),
}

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

    /// Whether `value` is `Pair::default()` or `Pair()` for a type that
    /// declares no such function: its signals start so already.
    fn is_default_construction(&self, value: &ast::Expr) -> bool {
        match value {
            ast::Expr::Call { callee, args, .. } => {
                args.is_empty() && self.free_fns.get(callee).is_none()
            }
            _ => false,
        }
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

    /// Give the signals of `name`, declared as `ty`, the value `expression` has
    /// when it is evaluated at elaboration. `false` when it is no constant.
    pub(super) fn seed_initializer(
        &mut self,
        name: &str,
        expression: &ast::Expr,
        ty: &ast::Type,
    ) -> bool {
        let Some(leaves) = self.initial_leaves(name, expression, ty) else {
            return self.is_default_construction(expression);
        };
        let mut codes: BTreeMap<u32, Vec<(u32, u64)>> = BTreeMap::new();
        let mut fields: BTreeMap<u32, Vec<InitialField>> = BTreeMap::new();
        for leaf in leaves {
            match leaf {
                InitialLeaf::Signal(id, (words, metavalues)) => {
                    self.seed_planes(id, words, metavalues)
                }
                InitialLeaf::Element(id, position, code) => {
                    codes.entry(id.0).or_default().push((position, code));
                }
                InitialLeaf::Field(id, field) => fields.entry(id.0).or_default().push(field),
            }
        }
        for (id, codes) in codes {
            self.seed_packed_codes(SignalId(id), &codes);
        }
        for (id, fields) in fields {
            let id = SignalId(id);
            let width = self.out.signals[id.0 as usize].width;
            let mut words = vec![0; width.div_ceil(64).max(1) as usize];
            for (at, value, bits) in fields {
                place_bits(&mut words, at, &value, bits);
            }
            self.seed_composite_stored(id, words);
        }
        true
    }

    /// Where each leaf of the value of `expression`, of type `ty`, is stored
    /// among the signals of `name`, and what is stored there.
    fn initial_leaves(
        &self,
        name: &str,
        expression: &ast::Expr,
        ty: &ast::Type,
    ) -> Option<Vec<InitialLeaf>> {
        let values = match self.evaluated_initializer(expression, ty) {
            Some(Val::Scalar(value)) => vec![(String::new(), value)],
            Some(Val::Fields(values)) => values,
            // A number for a vector whose family gives none its meaning
            // (`let x: sfixed<7..-8> = 0`): its bits.
            None => {
                let id = *self.locals.get(name)?;
                let planes = match self.file_exists(expression) {
                    Some(exists) => (vec![u64::from(exists)], Vec::new()),
                    None => self.evaluated_init_words(expression, None)?,
                };
                return Some(vec![InitialLeaf::Signal(id, planes)]);
            }
        };
        (values.into_iter())
            .map(|(path, value)| {
                let dot = !path.is_empty() && !path.starts_with('[');
                let separator = if dot { "." } else { "" };
                self.initial_leaf(&format!("{name}{separator}{path}"), &value)
            })
            .collect()
    }

    /// Whether the file `exists("cfg.bin")` names is there, relative to the
    /// source, read when compiling as `read` is (#585): `None` for any other
    /// expression.
    fn file_exists(&self, expression: &ast::Expr) -> Option<bool> {
        let ast::Expr::Call { callee, args, .. } = expression else {
            return None;
        };
        let name = expr_path(callee)?;
        if !["exists", "fs.exists", "std.fs.exists"].contains(&name.as_str()) {
            return None;
        }
        match args.as_slice() {
            [ast::Expr::StrLit { text, .. }] => Some(self.base_dir.join(text).exists()),
            _ => None,
        }
    }

    /// Where the leaf `path` is stored: a signal, an element of one, or a part
    /// of an element.
    fn initial_leaf(&self, path: &str, value: &Expr) -> Option<InitialLeaf> {
        if let Some(&id) = self.locals.get(path) {
            return Some(InitialLeaf::Signal(id, self.leaf_planes(value)?));
        }
        // An element, or a part of one, of an array in one signal.
        let (array, id) = (path.rmatch_indices('['))
            .find_map(|(at, _)| Some((&path[..at], *self.locals.get(&path[..at])?)))?;
        let (label, rest) = path[array.len() + 1..].split_once(']')?;
        let label: i64 = label.parse().ok()?;
        let positions = self.packed_positions(array)?;
        let (_, position) = positions.into_iter().find(|(at, _)| *at == label)?;
        let code = || self.leaf_planes(value)?.0.first().copied();
        let Some(element) = self.signal_composite(id) else {
            return Some(InitialLeaf::Element(id, position, code()?));
        };
        let field = self.stored_part(element, position * self.signal_field(id), rest, value)?;
        Some(InitialLeaf::Field(id, field))
    }

    /// The bits `value` takes as the part `path` (`.xs[2].x`) of an element of
    /// `layout` that is stored from the bit `at` on.
    fn stored_part(
        &self,
        layout: &SourceLayout,
        at: u32,
        path: &str,
        value: &Expr,
    ) -> Option<InitialField> {
        self.element_leaves(layout).iter().find_map(|leaf| {
            let part = path.strip_prefix(leaf.path.as_str())?;
            let at = at + leaf.offset;
            if part.is_empty() {
                let (words, bits) = self.folded_leaf(value, leaf)?;
                return Some((at, words, bits));
            }
            // An element of a field that is itself an array in one signal.
            let LayoutKind::Packed {
                field,
                range: Some(range),
                element,
                ..
            } = &leaf.layout.kind
            else {
                return None;
            };
            let (label, rest) = part.strip_prefix('[')?.split_once(']')?;
            let at = at + range.bit_position(label.parse().ok()?)? * field;
            match element {
                Some(element) => self.stored_part(element, at, rest, value),
                None => Some((at, vec![*self.leaf_planes(value)?.0.first()?], *field)),
            }
        })
    }

    /// Seed a leaf's power-on value: the value plane cut to its width, and
    /// its elements' `codes`, the lowest first, where any is a metavalue, so it
    /// reads `"10XZ"` before anything drives it.
    pub(super) fn seed_planes(&mut self, id: SignalId, mut words: Vec<u64>, codes: Vec<u64>) {
        fn cut(words: &mut Vec<u64>, width: u32) {
            if width > 0 {
                words.truncate(width.div_ceil(64) as usize);
                if !width.is_multiple_of(64) && words.len() == width.div_ceil(64) as usize {
                    if let Some(last) = words.last_mut() {
                        *last &= (1u64 << (width % 64)) - 1;
                    }
                }
            }
        }
        let width = self.out.signals[id.0 as usize].width;
        cut(&mut words, width);
        if self.signal_composite(id).is_some() {
            self.seed_composite_stored(id, words);
            return;
        }
        self.out.signals[id.0 as usize].init = words;
        if !codes.is_empty() {
            let codes = (0..width).zip(codes).collect::<Vec<_>>();
            self.seed_packed_codes(id, &codes);
        }
    }

    /// A folded constant leaf's power-on planes: a bit pattern's with its
    /// discriminants, else its one word.
    fn leaf_planes(&self, value: &Expr) -> Option<Planes> {
        self.pattern_planes(value).or_else(|| {
            let words = match value {
                Expr::Const(word) => vec![*word],
                Expr::WideConst(words) => words.clone(),
                Expr::Real(value) => vec![value.to_bits()],
                other => match (self.constant_expr(other), other) {
                    (Some(word), _) => vec![word as u64],
                    (None, Expr::Canonical { value: id, .. }) => {
                        let width = self.source_values.borrow().ir.values[id.0 as usize].bit_width;
                        self.constant_bits(other, width?)?
                    }
                    _ => return None,
                },
            };
            Some((words, Vec::new()))
        })
    }

    /// The code of each of the `elements` whose grouped `codes` are constant,
    /// the lowest first.
    pub(super) fn element_codes(&self, codes: &Expr, elements: u32) -> Option<Vec<u64>> {
        let groups = crate::ir::storage::CODE_GROUPS;
        let words = self.constant_bits(codes, elements.checked_mul(groups)?)?;
        let bit = |at: u32| {
            words
                .get(at as usize / 64)
                .map_or(0, |word| word >> (at % 64) & 1)
        };
        Some(
            (0..elements)
                .map(|element| {
                    let parts = crate::ir::storage::group_parts(groups, elements, element, 1);
                    (0..)
                        .zip(parts)
                        .fold(0, |code, (group, part)| code | bit(part.whole) << group)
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
        struct_ty: ImplOwner,
        value: &ast::Expr,
    ) -> Option<Vec<ast::ConnectArg>> {
        let ast::Expr::Concat { parts, span } = value else {
            return None;
        };
        let declared = self.structure_of(struct_ty)?;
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
            .and_then(|ty| self.free_fns.impl_owner(ty))
            .and_then(|head| self.positional_struct_args(head, value))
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
    pub(super) fn const_struct_value(
        &self,
        (owner, member): &ConstMember,
    ) -> Option<Vec<(String, Expr)>> {
        // `K.a` is field `a`; `[T; 0].x` is leaf `[0].x` of `T`.
        let mut fields: Vec<(String, Expr)> = self
            .const_values
            .iter()
            .filter(|((key, _), _)| key == owner)
            .filter_map(|((_, key), value)| {
                let rest = key.strip_prefix(member.as_str())?;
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
        // An array kept whole (`arr`) has its elements (`arr[0].a`) in it.
        let known: std::collections::HashSet<String> =
            fields.iter().map(|(leaf, _)| leaf.clone()).collect();
        fields.retain(|(leaf, _)| {
            !leaf
                .match_indices(['.', '['])
                .any(|(at, _)| known.contains(&leaf[..at]))
        });
        // Leaves are matched by name downstream; a stable order only keeps the
        // emitted IR reproducible.
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        Some(fields)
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

    /// The value a type's `impl Default` returns, `e` of the enum `target` or a
    /// `Char`: a literal, an enum variant or integer arithmetic.
    fn const_init_value(&self, e: &ast::Expr, target: Option<DefId>, is_char: bool) -> Option<u64> {
        match e {
            ast::Expr::Call { .. } if self.file_exists(e).is_some() => {
                self.file_exists(e).map(u64::from)
            }
            // `let s: Mode = Mode();`: a scalar's default construction is a
            // constant, as a struct's and an array's already were (#703).
            ast::Expr::Call { callee, args, .. } if self.is_default_construction(e) => {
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
                .and_then(|en| self.char_disc_of(*ch, (en, None)))
                .or_else(|| self.default_logic_disc(*ch)),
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
                    ast::Expr::Path(path) => self.free_fns.struct_path_id(path),
                    _ => None,
                })
                .and_then(|owner| self.free_fns.declarations().structure(owner))
                .is_some_and(|s| s.fields.is_empty() && s.base.is_some()) =>
            {
                self.const_init_value(args.first()?, target, is_char)
            }
            _ => {
                let number = eval_const_fns(e, &self.cur_env, &self.free_fns, 0)? as u64;
                match target.filter(|owner| self.free_fns.enum_members(*owner).is_some()) {
                    Some(owner) => self.code_of(owner, number),
                    None => Some(number),
                }
            }
        }
    }

    /// Fold each `impl Default for T { fn default() -> T { return <const>; } }` to the
    /// type's uninitialized default value. Runs after impls and shared enum facts
    /// are collected.
    pub(super) fn compute_explicit_defaults(&self) -> HashMap<DefId, u64> {
        let mut out = HashMap::new();
        // Trait impls land in `op_impls` keyed by (trait, type); `impl Default for T`
        // has a `default()` whose constant body is `T`'s uninitialized default.
        for (tr, owner_ty, fns) in self.op_impls.iter() {
            if tr != "Default" {
                continue;
            }
            for (f, _, implementation) in fns {
                if f.name.text != "default" {
                    continue;
                }
                let Some(owner) = self.source_default_owner(&implementation.target) else {
                    continue;
                };
                if let Some(body) = &f.body {
                    for st in &body.stmts {
                        if let ast::Stmt::Return { value: Some(e), .. } = st {
                            let is_char = self.resolved.builtin("Char") == Some(owner)
                                || struct_derives_kernel(owner_ty.0, "Char", &self.free_fns);
                            // A character literal reads against the type's own variants.
                            if let Some(v) = self.const_init_value(e, Some(owner_ty.0), is_char) {
                                out.insert(owner, v);
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// Find a default's nominal owner without treating a plain array as its
    /// element type or turning a transparent alias into a second owner.
    pub(super) fn source_default_owner(&self, ty: &ast::Type) -> Option<DefId> {
        let normalized = self.free_fns.normalize_type(ty)?;
        let mut head = normalized.as_ref();
        while let ast::Type::Generic { base, .. }
        | ast::Type::Indexed {
            base, vector: true, ..
        } = head
        {
            head = base;
        }
        self.free_fns.declarations().scalar_type_id(head)
    }

    pub(super) fn source_type_default(&self, owner: DefId) -> Option<u64> {
        self.explicit_defaults
            .get(&owner)
            .copied()
            .or_else(|| self.code_of(owner, self.free_fns.first_enum_value(owner)?))
    }
}

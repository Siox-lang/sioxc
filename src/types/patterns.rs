//! `match` checking: exhaustiveness, pattern domains and forms, and
//! unreachable arms. Also holds the signal reset-value rule.

use super::*;

impl<'a> Checker<'a> {
    /// Warn (spec Stage 10) when a `match` on an enum omits variants and has no
    /// `_` wildcard.
    pub(super) fn check_match_exhaustive(&mut self, m: &MatchStmt, sym: &HashMap<String, Ty>) {
        self.check_arms_exhaustive(&m.scrutinee, &m.arms, m.span, sym, false);
    }

    /// A gap in a match: the W-P007 lint for a statement, which may take no
    /// arm, and an error for an expression, which then has no value to
    /// produce. Lowered anyway, it returned the last arm's value (#153).
    fn non_exhaustive(&self, value: bool, message: String) -> Diagnostic {
        // A sum type is matched by its tag, whose name no source has.
        let message = message.replace("__Tag", "");
        if value {
            Diagnostic::error(format!(
                "{message}; a `match` expression needs a value for every case"
            ))
            .with_code(codes::NON_EXHAUSTIVE_MATCH_VALUE)
        } else {
            Diagnostic::warning(message).with_code(codes::NON_EXHAUSTIVE_MATCH)
        }
    }

    /// Shared by the statement and expression forms. A match *expression* was
    /// not checked at all, so a missing variant drew no diagnostic and only
    /// surfaced much later as a design no engine would run.
    /// The inclusive value range a numeric scrutinee can hold, or `None` when
    /// it is unbounded (`integer`) or not numeric at all.
    pub(super) fn numeric_domain(&self, ty: &Ty) -> Option<(i128, i128)> {
        let Ty::Array { len, family, .. } = ty else {
            return None;
        };
        let width = *len;
        // Beyond 127 bits the domain no longer fits the arithmetic here, and a
        // match over it could not be spelled out arm by arm anyway.
        if width == 0 || width > 127 {
            return None;
        }
        match numeric_rung(self.resolved, (*family)?)? {
            (1, true) => {
                let half = 1i128 << (width - 1);
                Some((-half, half - 1))
            }
            // `2^width - 1` without the shift into the sign bit, which
            // overflowed at 127 bits (#409).
            (1, false) => Some((0, i128::MAX >> (127 - width))),
            _ => None,
        }
    }

    /// Warn when a match on a numeric value leaves part of its domain
    /// uncovered. The enum form of this has always been checked; the numeric
    /// form was not, so a missing case was silent — and lowering then had no
    /// base arm for it.
    pub(super) fn check_numeric_arms_exhaustive(
        &mut self,
        ty: &Ty,
        arms: &[MatchArm],
        span: Span,
        value: bool,
    ) {
        let domain = self.numeric_domain(ty);
        let (lo, hi) = if let Some(domain) = domain {
            domain
        } else {
            // An unbounded scalar (`integer`, `real`, `Char`) has values no
            // list of closed arms covers: it needs a catch-all, or arms open
            // at both ends (`..-1`, `0..9`, `10..`). Without either, an
            // unmatched value took the last arm (#478).
            fn open_end(p: &Pattern, low: bool) -> bool {
                match p {
                    Pattern::Bounds { lo, hi, .. } => {
                        if low {
                            lo.is_none()
                        } else {
                            hi.is_none()
                        }
                    }
                    Pattern::Or { alts, .. } => alts.iter().any(|alt| open_end(alt, low)),
                    _ => false,
                }
            }
            let open = |low: bool| arms.iter().any(|arm| open_end(&arm.pattern, low));
            if matches!(ty, Ty::Integer | Ty::Natural | Ty::Real | Ty::Char)
                && !arms.iter().any(|arm| pattern_covers(&arm.pattern).1)
                && !(open(true) && open(false))
            {
                self.sink.emit(
                    self.non_exhaustive(
                        value,
                        format!(
                            "non-exhaustive match: a `{}` has values no arm covers",
                            self.ty_display(ty)
                        ),
                    )
                    .at(span)
                    .help("add a `_` arm for the remaining values"),
                );
                return;
            }
            // Open at both ends, an integer's arms still leave the values
            // between them (`..0`, `100..` miss `1..99`): walk them as a
            // bounded domain's are (#623).
            if !matches!(ty, Ty::Integer | Ty::Natural)
                || arms.iter().any(|arm| pattern_covers(&arm.pattern).1)
            {
                return;
            }
            (i128::MIN, i128::MAX)
        };
        // Collect covered intervals. A bit pattern carries don't-cares, whose
        // coverage is not an interval, so its presence makes the answer
        // unknown and the check steps aside rather than guessing.
        let mut covered: Vec<(i128, i128)> = Vec::new();
        for arm in arms {
            if !self.pattern_intervals(&arm.pattern, &mut covered) {
                self.check_bit_arms_exhaustive(ty, arms, span, value);
                return;
            }
        }
        covered.sort_unstable();
        // Walk the domain, consuming intervals that touch or overlap the
        // frontier. The first interval starting beyond it opens the gap; if
        // none does, the gap runs to the top of the domain.
        let mut frontier = lo;
        let mut gap_end = hi;
        // Reaching `hi` covers the rest: one past it does not exist at the
        // top of a 127-bit domain, where `hi` is `i128::MAX` (#409).
        let mut complete = false;
        for (start, end) in covered {
            if start > frontier {
                gap_end = (start - 1).min(hi);
                break;
            }
            if end >= hi {
                complete = true;
                break;
            }
            frontier = frontier.max(end + 1);
        }
        // Every value is named: a target every arm assigns is no latch, and
        // a function's arms all return (#347).
        if complete {
            self.covered_tuple_matches.insert(span, ());
            return;
        }
        let missing = if frontier == gap_end {
            format!("`{frontier}`")
        } else {
            format!("`{frontier}..{gap_end}`")
        };
        self.sink.emit(
            self.non_exhaustive(
                value,
                format!("non-exhaustive match: {missing} is not covered"),
            )
            .at(span)
            .help("add the missing arms, or a `_` wildcard"),
        );
    }

    /// Bit patterns alone: a value none of them matches took the last arm.
    fn check_bit_arms_exhaustive(&mut self, ty: &Ty, arms: &[MatchArm], span: Span, value: bool) {
        fn collect(pattern: &Pattern, out: &mut Vec<(Vec<u64>, Vec<u64>)>) -> bool {
            match pattern {
                Pattern::Or { alts, .. } => alts.iter().all(|alt| collect(alt, out)),
                Pattern::BitPattern { text, .. } => {
                    out.extend(crate::syntax::bit_pattern_mask(text));
                    true
                }
                _ => false,
            }
        }
        let Ty::Array { len, .. } = ty else { return };
        let mut patterns = Vec::new();
        if *len == 0 || !arms.iter().all(|arm| collect(&arm.pattern, &mut patterns)) {
            return;
        }
        let mut steps = 0;
        let patterns: Vec<_> = patterns.iter().collect();
        let Some(missing) = unmatched_bits(&patterns, *len, &mut steps) else {
            return;
        };
        self.sink.emit(
            self.non_exhaustive(
                value,
                format!("non-exhaustive match: `\"{missing}\"` is not covered"),
            )
            .at(span)
            .help("add the missing arms, or a `_` wildcard"),
        );
    }

    /// A signal's initializer is its **reset value** (spec 3.4), so it has to
    /// be a constant. A runtime expression there was silently dropped — the
    /// signal simply kept its default, and `let v: unsigned<8> = if c { 7 }
    /// else { 9 };` read 0 with nothing said. A testbench `let` is sequential
    /// storage, where a computed initial value is meaningful and is evaluated.
    pub(super) fn check_signal_reset_value(&mut self, l: &LetDecl) {
        if self.in_testbench.get() {
            return;
        }
        let Some(value) = &l.value else { return };
        let number = (l.ty.as_ref()).is_some_and(|ty| self.ast_ty(ty) == Ty::Integer);
        self.check_folds(
            value,
            match number {
                true => constants::Use::Initial,
                false => constants::Use::InitialWord,
            },
        );
        // An instance's connection block, a struct/array literal and a
        // constant expression are all fine; anything that reads a signal is
        // not, because there is no time at which a reset value could sample it.
        if !matches!(value, Expr::IfExpr { .. } | Expr::Match { .. }) || self.is_constant(value) {
            return;
        }
        self.error_with_help(
            codes::TYPE_MISMATCH,
            expr_span(value),
            format!("`{}`'s initial value is not constant", l.name.text),
            "a signal's initializer is its reset value, so it must be constant; \
             drive it instead (`let x: T; x = <expr>;`)"
                .to_string(),
        );
    }

    /// A range pattern's bounds are values of the matched type: `10ns` for a
    /// `time`, a constant for an `unsigned`.
    fn check_pattern_bounds(&mut self, ty: &Ty, pattern: &Pattern, sym: &HashMap<String, Ty>) {
        match pattern {
            Pattern::Bounds { lo, hi, .. } => {
                for bound in [lo, hi].into_iter().flatten() {
                    self.check_expr(bound, sym);
                    self.type_literals(ty, bound, LiteralSite::Typed, sym);
                    if *ty == Ty::Integer {
                        self.check_folds(bound, constants::Use::Pattern);
                    }
                    if !matches!(ty, Ty::Error) && !self.assignable(ty, bound, sym) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            expr_span(bound),
                            format!(
                                "range bound `{}` is not a {} value",
                                crate::syntax::pretty::expr_string(bound),
                                self.ty_display(ty)
                            ),
                        );
                    }
                }
            }
            Pattern::Or { alts, .. } => {
                for alternative in alts {
                    self.check_pattern_bounds(ty, alternative, sym);
                }
            }
            _ => {}
        }
    }

    /// Check every arm's pattern against the scrutinee's type.
    pub(super) fn check_pattern_domains(&mut self, ty: &Ty, arms: &[MatchArm]) {
        for arm in arms {
            self.check_pattern_domain(ty, &arm.pattern);
        }
    }

    /// Check one pattern against a type: that it is a form the type admits, and
    /// that any literal lies inside its domain.
    pub(super) fn check_pattern_domain(&mut self, ty: &Ty, pattern: &Pattern) {
        if matches!(ty, Ty::Error) {
            return;
        }
        // A newtype compares with a pattern by the comparison it has.
        let comparison = match pattern {
            Pattern::Range { lo, hi, span } => Some((lo == hi, *span)),
            // `(N - 1)` is its own two bounds.
            Pattern::Bounds { lo, hi, span } => Some((
                (lo.as_ref().zip(hi.as_ref()))
                    .is_some_and(|(lo, hi)| expr_span(lo) == expr_span(hi)),
                *span,
            )),
            _ => None,
        };
        if let Some((equality, span)) = comparison {
            let (role, symbol) = if equality { ("eq", "==") } else { ("ord", "<") };
            if self.newtype_of(ty).is_some()
                && !self.implements_role(ty, role)
                && self.report_missing_operator(symbol, symbol, ty, span)
            {
                return;
            }
        }
        match pattern {
            Pattern::Variant { .. } => {}
            Pattern::Wildcard | Pattern::CharLit { .. } => {}
            Pattern::Or { alts, .. } => {
                for alternative in alts {
                    self.check_pattern_domain(ty, alternative);
                }
            }
            Pattern::Tuple { span, .. } => self.error(
                codes::TYPE_MISMATCH,
                *span,
                format!(
                    "a tuple pattern cannot match a {} value",
                    self.ty_display(ty)
                ),
            ),
            Pattern::Path(path)
                if path.segments.len() >= 2
                    && (path.segments.len() == 2
                        || self.declarations.enum_owner(path).is_some()) =>
            {
                let qualifier = &path.segments[path.segments.len() - 2];
                let variant = path.segments.last().unwrap();
                let qualifier_key = self
                    .declarations
                    .enum_owner(path)
                    .and_then(|id| self.definition_key(id))
                    .or_else(|| self.ident_key(qualifier))
                    .unwrap_or_else(|| qualifier.text.clone());
                if path.is_boolean_literal() && self.resolved.enum_owner(path).is_none() {
                    return; // Resolution already diagnosed the missing provider/variant.
                }
                match self.enum_operand_name(ty) {
                    Some(expected) if qualifier_key == expected => {}
                    Some(expected) => self.error_with_help(
                        codes::TYPE_MISMATCH,
                        path.span,
                        format!(
                            "pattern `{}` belongs to enum `{}`, but the matched value is `{expected}`",
                            variant.text, qualifier_key
                        ),
                        format!(
                            "use a `{}::…` variant in this match",
                            self.key_leaf(&expected)
                        ),
                    ),
                    None => self.error(
                        codes::TYPE_MISMATCH,
                        path.span,
                        format!(
                            "enum pattern `{}::{}` cannot match a {} value",
                            qualifier_key,
                            variant.text,
                            self.ty_display(ty)
                        ),
                    ),
                }
            }
            // Bare/unresolved deeper paths receive their spelling diagnostic from
            // `check_pattern_form`; avoid adding a dependent type error.
            Pattern::Path(_) => {}
            Pattern::Range { span, .. } => {
                let numeric = matches!(ty, Ty::Integer | Ty::Real)
                    || matches!(
                        ty,
                        Ty::Array {
                            family: Some(_),
                            ..
                        }
                    );
                if !numeric {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!(
                            "an integer pattern cannot match a {} value",
                            self.ty_display(ty)
                        ),
                    );
                }
            }
            // Expression bounds compare through the type's order: a number,
            // or a type with an `Ord` impl (`time`, the fixed formats).
            Pattern::Bounds { span, .. } => {
                let ordered = matches!(ty, Ty::Integer | Ty::Real)
                    || matches!(
                        ty,
                        Ty::Array {
                            family: Some(_),
                            ..
                        }
                    )
                    || self.implements_role(ty, "ord");
                // One value of an enum is compared as its variant is.
                let same = pattern.constant().is_some()
                    && (*ty == Ty::Char || self.enum_operand_name(ty).is_some());
                if !ordered && !same {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!(
                            "a {} pattern needs an ordered value; {} has no `Ord`",
                            match pattern.constant() {
                                Some(_) => "constant",
                                None => "range",
                            },
                            self.ty_display(ty)
                        ),
                    );
                }
            }
            Pattern::BitPattern { text, span } => {
                // An array of bits is matched element by element, as a vector is.
                let bits = |family: &Option<DefId>, elem: &Ty| {
                    family.is_some() || self.implements_role(elem, "logic_encoding")
                };
                let Some(len) = (match ty {
                    Ty::Array {
                        family, len, elem, ..
                    } if bits(family, elem) => Some(len),
                    _ => None,
                }) else {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!(
                            "a bit pattern needs a packed vector, found {}",
                            self.ty_display(ty)
                        ),
                    );
                    return;
                };
                // A pattern spells every bit it matches: one of another width
                // was cut or padded and matched the wrong values (#494). A
                // radix digit may overhang the top by less than a digit, as
                // `x"3F"` on six bits does, when the overhang is zero.
                if let (Some(width), true) = (bit_pattern_width(text), *len > 0) {
                    let per = text
                        .split_once('"')
                        .and_then(|(base, _)| base.chars().next())
                        .map_or(1, crate::syntax::bits_per_digit);
                    let overhang_zero = || {
                        crate::syntax::bit_pattern_mask(text).is_some_and(|(_, value)| {
                            (*len..width).all(|bit| {
                                value
                                    .get(bit as usize / 64)
                                    .is_none_or(|word| word >> (bit % 64) & 1 == 0)
                            })
                        })
                    };
                    let fits =
                        width == *len || (width > *len && width - *len < per && overhang_zero());
                    if !fits {
                        self.error(
                            codes::TYPE_MISMATCH,
                            *span,
                            format!("this pattern spells {width} bits, but the vector has {len}"),
                        );
                    }
                }
            }
        }
    }

    /// A character pattern names a variant of a character-valued enum, so it
    /// is only meaningful against one. Expression position has always rejected
    /// the rest — `s == '0'` on a numeric or a `State` is "a character literal
    /// has no numeric identity" — but pattern position was checked by nobody
    /// when char patterns landed, and a character has no intrinsic value, so
    /// the arm compared two unrelated discriminants and *matched*:
    /// `match s { '0' => .. }` on `enum State { Idle, Run }` selected the arm,
    /// because `State::Idle` and `'0'` are both 0.
    pub(super) fn check_char_patterns(&mut self, ty: &Ty, arms: &[MatchArm]) {
        for arm in arms {
            self.check_char_pattern(ty, &arm.pattern);
        }
    }

    /// [`Self::check_char_patterns`] for one pattern.
    fn check_char_pattern(&mut self, ty: &Ty, pattern: &Pattern) {
        // A `Char` is a character: `match ch { 'a' => .. }` compares code
        // points, and was rejected as if it were numeric (#257).
        if matches!(ty, Ty::Char) {
            return;
        }
        let enum_name = match ty {
            Ty::Named(id, _) if self.is_enum_ty(ty) => self.definition_key(*id),
            _ => None,
        };
        let mut bad: Vec<(char, Span)> = Vec::new();
        collect_char_patterns(pattern, &mut bad);
        for (ch, span) in bad {
            match &enum_name {
                None => self.error(
                    codes::TYPE_MISMATCH,
                    span,
                    "a character literal has no numeric identity; convert it \
                     through an encoding table (std::text)"
                        .to_string(),
                ),
                Some(name) if !matches!(ty, Ty::Named(id, _) if self.enum_has_char_variant(*id, ch)) => {
                    self.error_with_help(
                        codes::INVALID_PATTERN,
                        span,
                        format!("`'{ch}'` is not a variant of enum `{name}`"),
                        format!(
                            "`{name}` names its variants without quotes; a character pattern \
                             only matches an enum declared with character literals, like `Logic`"
                        ),
                    )
                }
                Some(_) => {}
            }
        }
    }

    /// Report a match that does not cover its scrutinee (W-P007), after checking
    /// the individual patterns.
    pub(super) fn check_arms_exhaustive(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        span: Span,
        sym: &HashMap<String, Ty>,
        value: bool,
    ) {
        let ty = self.type_of(scrutinee, sym);
        if let Ty::Tuple(elems) = &ty {
            for arm in arms {
                self.check_tuple_pattern(elems, &arm.pattern, sym);
            }
            let missing = self.tuple_arms_missing(elems, arms);
            if missing.is_none() && !arms.iter().any(|arm| pattern_covers(&arm.pattern).1) {
                self.covered_tuple_matches.insert(span, ());
            }
            if let Some(missing) = missing {
                self.sink.emit(
                    self.non_exhaustive(
                        value,
                        format!("non-exhaustive match: `{missing}` is not covered"),
                    )
                    .at(span)
                    .help("add the missing arms, or a `_` wildcard"),
                );
            }
            return;
        }
        self.check_pattern_domains(&ty, arms);
        for arm in arms {
            self.check_pattern_bounds(&ty, &arm.pattern, sym);
        }
        self.check_char_patterns(&ty, arms);
        let Ty::Named(id, _) = ty else {
            // A numeric scrutinee has a domain rather than a variant list.
            // Only enums were ever checked, so `match s { 0 => .. }` on an
            // `unsigned<2>` passed silently while the same hole over an enum
            // was reported.
            self.check_numeric_arms_exhaustive(&ty, arms, span, value);
            return;
        };
        let Some(enum_name) = self.definition_key(id) else {
            return;
        };
        let Some(variants) = self.enum_member_names(id) else {
            return;
        };

        // Collect the covered variant names, flattening or-patterns; a wildcard
        // (bare or inside an `|`) makes the match exhaustive.
        let mut covered: HashSet<String> = HashSet::new();
        for a in arms {
            let (vars, wild) = pattern_covers(&a.pattern);
            if wild {
                return;
            }
            covered.extend(vars);
        }
        let missing: Vec<String> = variants
            .filter(|v| !covered.contains(*v))
            .map(str::to_owned)
            .collect();
        // Every variant is named: a target every arm assigns is no latch.
        if missing.is_empty() {
            self.covered_tuple_matches.insert(span, ());
        }
        if !missing.is_empty() {
            let names = missing
                .iter()
                .map(|v| format!("`{v}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let message = format!(
                "non-exhaustive match on `{}`: missing {names}",
                self.key_leaf(&enum_name)
            );
            self.sink.emit(
                self.non_exhaustive(value, message)
                    .at(span)
                    .help("add the missing arms, or a `_` wildcard"),
            );
        }
    }

    /// Reject a pattern shape the lowering cannot honour (spec Stage 10,
    /// "invalid pattern"). Variants are `::`-qualified (`Color::Red`), so a
    /// bare name matches nothing the compiler knows — and `arm_match_cond`
    /// treats every pattern it cannot lower as a wildcard, which would make
    /// such an arm silently swallow the whole match, `_` arms included.
    pub(super) fn check_pattern_form(&mut self, p: &Pattern) {
        match p {
            Pattern::Path(path) if path.segments.len() == 1 => {
                let name = &path.segments[0].text;
                self.sink.emit(
                    Diagnostic::error(format!("`{name}` is not a valid pattern"))
                        .with_code(codes::INVALID_PATTERN)
                        .at(path.segments[0].span)
                        .help(
                            "enum patterns name their type (`Color::Red`); a bare name is not \
                             a binding — use `_` to match anything",
                        ),
                );
            }
            Pattern::Path(path)
                if path.segments.len() != 2 && self.declarations.enum_owner(path).is_none() =>
            {
                self.sink.emit(
                    Diagnostic::error("an enum pattern must be written as `Type::Variant`")
                        .with_code(codes::INVALID_PATTERN)
                        .at(path.span)
                        .help("import the enum type, then use exactly its type and variant names"),
                );
            }
            // A pattern whose text is not a well-formed mask (a digit outside
            // the radix) is just as invisible: IR
            // lowering wildcards it while the runner never matches it, so the
            // engines disagree on top of it silently swallowing the arm.
            Pattern::BitPattern { text, span }
                if crate::syntax::bit_pattern_mask(text).is_none() =>
            {
                self.sink.emit(
                    Diagnostic::error(format!("`{text}` is not a valid bit pattern"))
                        .with_code(codes::INVALID_PATTERN)
                        .at(*span)
                        .help(
                            "a bare string is per-bit with `-` as the don't-care (`\"01--\"`); \
                             an `x`/`o` prefix takes hex/octal digits with `?` masking a group",
                        ),
                );
            }
            Pattern::Or { alts, .. } | Pattern::Tuple { elems: alts, .. } => {
                for a in alts {
                    self.check_pattern_form(a);
                }
            }
            _ => {}
        }
    }

    /// Check a pattern against a tuple's element types: a tuple pattern of
    /// the same size, each position checked as a pattern over its element.
    fn check_tuple_pattern(&mut self, elems: &[Ty], pattern: &Pattern, sym: &HashMap<String, Ty>) {
        match pattern {
            Pattern::Wildcard => {}
            Pattern::Or { alts, .. } => {
                for alternative in alts {
                    self.check_tuple_pattern(elems, alternative, sym);
                }
            }
            Pattern::Tuple {
                elems: positions,
                span,
            } if positions.len() != elems.len() => self.error(
                codes::TYPE_MISMATCH,
                *span,
                format!(
                    "this pattern has {} positions, but the matched tuple has {}",
                    positions.len(),
                    elems.len()
                ),
            ),
            Pattern::Tuple {
                elems: positions, ..
            } => {
                for (ty, position) in elems.iter().zip(positions) {
                    match ty {
                        Ty::Tuple(inner) => self.check_tuple_pattern(inner, position, sym),
                        _ => {
                            self.check_pattern_domain(ty, position);
                            self.check_pattern_bounds(ty, position, sym);
                            self.check_char_pattern(ty, position);
                        }
                    }
                }
            }
            _ => {
                let Some(span) = pattern_span(pattern) else {
                    return;
                };
                let ty = Ty::Tuple(elems.to_vec());
                self.error_with_help(
                    codes::TYPE_MISMATCH,
                    span,
                    format!("a {} value needs a tuple pattern", self.ty_display(&ty)),
                    "write one pattern per position, `(p1, p2, ..)`".to_string(),
                );
            }
        }
    }

    /// The first combination of a tuple's values that no arm matches, when
    /// one exists. Enum positions (`Bool`, `Logic`, a `State`) are spelled
    /// out variant by variant; any other position is covered only by `_`.
    /// A domain too large to spell out needs an arm that matches anything.
    pub(super) fn tuple_arms_missing(&self, elems: &[Ty], arms: &[MatchArm]) -> Option<String> {
        // A nested tuple (`(a, (b, c))`) is its leaves: as one position it
        // was a value only `_` covered, and every exhaustive match of one was
        // rejected (#609). An arm that does not flatten keeps that reading.
        if elems.iter().any(|ty| matches!(ty, Ty::Tuple(_))) {
            let mut leaves = Vec::new();
            flatten_tuple_ty(elems, &mut leaves);
            let flat: Option<Vec<MatchArm>> = arms
                .iter()
                .map(|arm| {
                    let mut patterns = Vec::new();
                    flatten_tuple_pattern(&arm.pattern, elems, &mut patterns)?;
                    Some(MatchArm {
                        pattern: Pattern::Tuple {
                            elems: patterns,
                            span: arm.span,
                        },
                        ..arm.clone()
                    })
                })
                .collect();
            if let Some(flat) = flat {
                return self.tuple_arms_missing(&leaves, &flat);
            }
        }
        const LIMIT: usize = 4096;
        // Each position's values; `None` stands for "a value only `_` covers".
        let domains: Vec<Vec<Option<String>>> = elems
            .iter()
            .map(|ty| match self.enum_variant_names(ty) {
                Some(variants) => variants.into_iter().map(Some).collect(),
                None => vec![None],
            })
            .collect();
        let total = domains
            .iter()
            .try_fold(1usize, |total, domain| total.checked_mul(domain.len()))
            .filter(|total| *total <= LIMIT);
        let Some(total) = total else {
            let anything = vec![None; elems.len()];
            let shown = vec!["_"; elems.len()].join(", ");
            return (!arms
                .iter()
                .any(|arm| tuple_pattern_covers(&arm.pattern, &anything)))
            .then(|| format!("({shown})"));
        };
        let mut combination = vec![0usize; domains.len()];
        for _ in 0..total {
            let values: Vec<Option<&str>> = combination
                .iter()
                .zip(&domains)
                .map(|(index, domain)| domain[*index].as_deref())
                .collect();
            if !arms
                .iter()
                .any(|arm| tuple_pattern_covers(&arm.pattern, &values))
            {
                let shown = values
                    .iter()
                    .zip(elems)
                    .map(|(value, ty)| match (value, ty) {
                        (Some(variant), _) if variant.starts_with('\'') => (*variant).to_string(),
                        (Some(variant), ty) => match self.type_kind_name(ty) {
                            Some(name) => format!("{}::{variant}", self.key_leaf(&name)),
                            None => (*variant).to_string(),
                        },
                        (None, _) => "_".to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                return Some(format!("({shown})"));
            }
            for (index, domain) in combination.iter_mut().zip(&domains).rev() {
                *index += 1;
                if *index < domain.len() {
                    break;
                }
                *index = 0;
            }
        }
        None
    }

    /// The variant names of an enum type, `'0'`-quoted for a character enum.
    fn enum_variant_names(&self, ty: &Ty) -> Option<Vec<String>> {
        let Ty::Named(id, _) = ty else { return None };
        Some(self.enum_member_names(*id)?.map(str::to_owned).collect())
    }

    /// An integer constant expression's value: literals, named constants and
    /// integer arithmetic over them. Anything else (a signal, a typed
    /// literal, an overflow) is unknown.
    pub(super) fn const_int(&self, e: &Expr) -> Option<i128> {
        consteval::evaluate(e, &self.constant_environment(), 0).ok()
    }

    /// Append the value ranges a numeric pattern covers, folding constant
    /// bounds; an open end runs to the edge of `i128`. Returns false when
    /// the coverage is not a set of intervals — a bit pattern's don't-cares
    /// scatter across the domain, a typed bound (`10ns`) is not an integer —
    /// so the caller can step aside instead of reporting what it cannot see.
    pub(super) fn pattern_intervals(&self, p: &Pattern, out: &mut Vec<(i128, i128)>) -> bool {
        match p {
            Pattern::Variant { .. } => false,
            Pattern::Wildcard => {
                out.push((i128::MIN, i128::MAX));
                true
            }
            Pattern::Range { lo, hi, .. } => {
                let (lo, hi) = (i128::from(*lo), i128::from(*hi));
                // A range covers the same values written either way.
                out.push((lo.min(hi), lo.max(hi)));
                true
            }
            Pattern::Bounds { lo, hi, .. } => {
                let bound = |b: &Option<Box<Expr>>, open: i128| match b {
                    Some(e) => self.const_int(e),
                    None => Some(open),
                };
                let (Some(lo), Some(hi)) = (bound(lo, i128::MIN), bound(hi, i128::MAX)) else {
                    return false;
                };
                out.push((lo.min(hi), lo.max(hi)));
                true
            }
            Pattern::Or { alts, .. } => alts.iter().all(|a| self.pattern_intervals(a, out)),
            Pattern::Path(_)
            | Pattern::BitPattern { .. }
            | Pattern::CharLit { .. }
            | Pattern::Tuple { .. } => false,
        }
    }

    /// Warn (spec Stage 10) on arms that can never match: anything after a `_`
    /// wildcard, a variant already covered by an earlier arm, or a range the
    /// earlier ranges cover between them. Also warn on two ranges that share
    /// only an endpoint, which is usually an off-by-one.
    pub(super) fn check_unreachable_arms(&mut self, arms: &[MatchArm]) {
        let mut after_wildcard = false;
        let mut seen: HashSet<String> = HashSet::new();
        // Inclusive integer intervals already matched (a bare literal is
        // lo==hi), each with whether it was written as a range.
        let mut ranges: Vec<(i128, i128)> = Vec::new();
        for arm in arms {
            let reason = if after_wildcard {
                Some("a previous `_` already matches everything".to_string())
            } else {
                match &arm.pattern {
                    Pattern::Wildcard => {
                        after_wildcard = true;
                        None
                    }
                    Pattern::Path(p) if p.segments.len() >= 2 => {
                        let var = p.segments.last().unwrap().text.clone();
                        (!seen.insert(var.clone()))
                            .then(|| format!("`{var}` is already matched by an earlier arm"))
                    }
                    Pattern::CharLit { ch, .. } => {
                        let var = format!("'{ch}'");
                        (!seen.insert(var.clone()))
                            .then(|| format!("`{var}` is already matched by an earlier arm"))
                    }
                    // A range (or literal) the earlier ones cover can never
                    // be reached — first match wins.
                    p => {
                        let mut own = Vec::new();
                        if self.pattern_intervals(p, &mut own) {
                            let reason = self.interval_reason(&own, &ranges);
                            if reason.is_none() {
                                self.check_range_endpoints(p, &own, &ranges);
                            }
                            ranges.extend(own);
                            reason
                        } else {
                            None
                        }
                    }
                }
            };
            if let Some(reason) = reason {
                self.sink.emit(
                    Diagnostic::warning(format!("unreachable match arm: {reason}"))
                        .with_code(codes::UNREACHABLE_MATCH_ARM)
                        .at(arm.span),
                );
            }
        }
    }

    /// Why intervals `own` are unreachable after `earlier`, if every one of
    /// them is covered: by a single earlier arm (named), or by several.
    fn interval_reason(&self, own: &[(i128, i128)], earlier: &[(i128, i128)]) -> Option<String> {
        if own.is_empty() || !own.iter().all(|&(lo, hi)| covered_by(lo, hi, earlier)) {
            return None;
        }
        let this = own
            .iter()
            .map(|&(lo, hi)| show_interval(lo, hi))
            .collect::<Vec<_>>()
            .join(" | ");
        let single = own
            .iter()
            .find_map(|&(lo, hi)| earlier.iter().find(|(a, b)| lo >= *a && hi <= *b).copied());
        Some(match single {
            Some((a, b)) if own.len() == 1 => format!(
                "{this} is already covered by the earlier arm {}",
                show_interval(a, b)
            ),
            _ => format!("{this} is already covered by the earlier arms"),
        })
    }

    /// Warn when a range starts exactly where an earlier one ends, or ends
    /// where one starts (`0..10` then `10..20`): both include the shared
    /// value, so the second never sees it, which is rarely intended.
    fn check_range_endpoints(
        &mut self,
        p: &Pattern,
        own: &[(i128, i128)],
        earlier: &[(i128, i128)],
    ) {
        if !matches!(p, Pattern::Range { .. } | Pattern::Bounds { .. }) {
            return;
        }
        let Some(&(lo, hi)) = own.first().filter(|(lo, hi)| lo < hi) else {
            return;
        };
        let Some(&(a, b)) = earlier
            .iter()
            .find(|&&(a, b)| a < b && ((lo == b && hi > b) || (hi == a && lo < a)))
        else {
            return;
        };
        let shared = if lo == b { b } else { a };
        let (span, fix) = match p {
            Pattern::Range { span, .. } | Pattern::Bounds { span, .. } => (
                *span,
                if lo == b {
                    show_interval(b + 1, hi)
                } else {
                    show_interval(lo, a - 1)
                },
            ),
            _ => return,
        };
        self.sink.emit(
            Diagnostic::warning(format!(
                "{} and the earlier arm {} share only `{shared}`",
                show_interval(lo, hi),
                show_interval(a, b)
            ))
            .with_code(codes::OVERLAPPING_RANGE_ENDPOINTS)
            .at(span)
            .help(format!(
                "ranges include both ends, so `{shared}` matches the earlier arm; \
                 if that is intended, write {fix}"
            )),
        );
    }

    /// The name a type is keyed by in the trait-impl table (`unsigned<8>` and
    /// `unsigned` share `unsigned`). `Void`/`Error`/array types have no name.
    pub(super) fn type_kind_name(&self, t: &Ty) -> Option<String> {
        match t {
            Ty::Integer => Some("integer".to_string()),
            Ty::Natural => Some("natural".to_string()),
            Ty::Real => Some("real".to_string()),
            Ty::Char => Some("Char".to_string()),
            Ty::Named(id, _) => self.definition_key(*id),
            Ty::Array {
                family: Some(family),
                ..
            } => self.definition_key(*family),
            Ty::Array { .. } | Ty::Tuple(_) | Ty::Void | Ty::Error => None,
        }
    }
}

/// Whether `pattern` matches the tuple whose positions hold `values`, where
/// `None` is a value only a wildcard matches.
fn tuple_pattern_covers(pattern: &Pattern, values: &[Option<&str>]) -> bool {
    match pattern {
        Pattern::Wildcard => true,
        Pattern::Or { alts, .. } => alts.iter().any(|alt| tuple_pattern_covers(alt, values)),
        Pattern::Tuple { elems, .. } => {
            elems.len() == values.len()
                && elems
                    .iter()
                    .zip(values)
                    .all(|(position, value)| position_covers(position, *value))
        }
        _ => false,
    }
}

/// Whether one position's pattern matches `value` (see
/// [`tuple_pattern_covers`]).
fn position_covers(pattern: &Pattern, value: Option<&str>) -> bool {
    match pattern {
        Pattern::Wildcard => true,
        Pattern::Or { alts, .. } => alts.iter().any(|alt| position_covers(alt, value)),
        Pattern::Tuple { elems, .. } => elems.iter().all(|elem| position_covers(elem, None)),
        _ => {
            let Some(value) = value else { return false };
            let (variants, _) = pattern_covers(pattern);
            variants.iter().any(|variant| variant == value)
        }
    }
}

/// The bits a bit pattern spells: one per character of a plain string, a
/// digit's worth per digit of a radix one; `_` separates and spells none.
/// `None` for a prefix the compiler cannot evaluate, reported elsewhere.
fn bit_pattern_width(text: &str) -> Option<u32> {
    let (base, digits) = text.split_once('"')?;
    let per = match base.chars().next() {
        None => 1,
        Some(prefix) if crate::syntax::is_radix_prefix(prefix) => {
            crate::syntax::bits_per_digit(prefix)
        }
        Some(_) => return None,
    };
    let count = digits
        .trim_end_matches('"')
        .chars()
        .filter(|c| *c != '_')
        .count();
    u32::try_from(count).ok()?.checked_mul(per)
}

/// A tuple type's leaf element types, nested tuples flattened in order.
fn flatten_tuple_ty(elems: &[Ty], out: &mut Vec<Ty>) {
    for ty in elems {
        match ty {
            Ty::Tuple(inner) => flatten_tuple_ty(inner, out),
            ty => out.push(ty.clone()),
        }
    }
}

/// A tuple pattern over `elems` as one pattern per leaf; `_` at a nested
/// tuple covers each of its leaves. `None` for a shape that does not
/// flatten position by position (an `or` of nested tuples).
fn flatten_tuple_pattern(pattern: &Pattern, elems: &[Ty], out: &mut Vec<Pattern>) -> Option<()> {
    fn leaves(ty: &Ty) -> usize {
        match ty {
            Ty::Tuple(inner) => inner.iter().map(leaves).sum(),
            _ => 1,
        }
    }
    match pattern {
        Pattern::Tuple {
            elems: patterns, ..
        } if patterns.len() == elems.len() => {
            for (pattern, ty) in patterns.iter().zip(elems) {
                match ty {
                    Ty::Tuple(inner) => flatten_tuple_pattern(pattern, inner, out)?,
                    _ => out.push(pattern.clone()),
                }
            }
            Some(())
        }
        Pattern::Wildcard => {
            let count: usize = elems.iter().map(leaves).sum();
            out.extend(std::iter::repeat_n(Pattern::Wildcard, count));
            Some(())
        }
        _ => None,
    }
}

/// The highest `width` bits, as a pattern, that none of `patterns` (which bits
/// each fixes, and to what) matches; `None` if there are none, or too many ways
/// to tell in `steps`.
fn unmatched_bits(
    patterns: &[&(Vec<u64>, Vec<u64>)],
    width: u32,
    steps: &mut u32,
) -> Option<String> {
    let bit = |words: &[u64], at: u32| {
        (words.get(at as usize / 64)).is_some_and(|word| word >> (at % 64) & 1 == 1)
    };
    *steps += 1;
    if patterns.is_empty() {
        return Some("-".repeat(width as usize));
    }
    if width == 0 || *steps > 10_000 {
        return None;
    }
    let at = width - 1;
    if !patterns.iter().any(|(fixed, _)| bit(fixed, at)) {
        return unmatched_bits(patterns, at, steps).map(|rest| format!("-{rest}"));
    }
    [false, true].into_iter().find_map(|set| {
        let left: Vec<_> = (patterns.iter().copied())
            .filter(|(fixed, value)| !bit(fixed, at) || bit(value, at) == set)
            .collect();
        let rest = unmatched_bits(&left, at, steps)?;
        Some(format!("{}{rest}", u8::from(set)))
    })
}

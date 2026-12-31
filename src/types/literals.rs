//! Integer and struct literals, and declared value ranges.

use super::*;

impl<'a> Checker<'a> {
    /// Give the integer literals `value` is built from the type `ty` decided
    /// by `site`: through arithmetic, branches and aggregate literals, never
    /// into a comparison, an index or a call, which type their own operands.
    /// A `real` reads a literal stored into it; arithmetic on one is on the
    /// `integer` that widens to it.
    pub(super) fn type_literals(
        &mut self,
        ty: &Ty,
        value: &Expr,
        site: LiteralSite,
        sym: &HashMap<String, Ty>,
    ) {
        match value {
            Expr::Int { text, span } => self.type_literal(ty, text, false, *span, site),
            Expr::Unary {
                op: UnOp::Neg, rhs, ..
            } => match rhs.as_ref() {
                // The minus belongs to the literal: `-9223372036854775808`.
                Expr::Int { text, span } => {
                    self.type_literal(widened(ty), text, true, *span, site);
                }
                rhs => self.type_literals(widened(ty), rhs, site, sym),
            },
            Expr::Unary { rhs, .. } => self.type_literals(ty, rhs, site, sym),
            Expr::Binary { op, lhs, rhs, .. } if !is_comparison(op) => {
                let ty = widened(ty);
                for (operand, other) in [(lhs, rhs), (rhs, lhs)] {
                    // An operand that is no `integer` types the one beside
                    // it, whatever `integer` the operator then gives.
                    if *ty != Ty::Integer || self.type_of(other, sym) == Ty::Integer {
                        self.type_literals(ty, operand, site, sym);
                    }
                }
            }
            Expr::IfExpr { then, els, .. } => {
                self.type_literals(ty, then, site, sym);
                self.type_literals(ty, els, site, sym);
            }
            Expr::Match { arms, .. } => {
                for arm in arms.iter().filter_map(MatchArm::value_expr) {
                    self.type_literals(ty, arm, site, sym);
                }
            }
            Expr::Range { lo, hi, .. } => {
                self.type_literals(ty, lo, site, sym);
                self.type_literals(ty, hi, site, sym);
            }
            Expr::Array { elems, .. } => {
                let element = match runtime_view(ty, self.resolved.lang("vec")) {
                    Ty::Array { elem, .. } => *elem,
                    _ => Ty::Error,
                };
                for elem in elems {
                    self.type_literals(&element, elem, site, sym);
                }
            }
            Expr::Repeat { value, count, .. } => {
                let element = match runtime_view(ty, self.resolved.lang("vec")) {
                    Ty::Array { elem, .. } => *elem,
                    _ => Ty::Error,
                };
                self.type_literals(&element, value, site, sym);
                self.type_literals(&Ty::Integer, count, LiteralSite::Typed, sym);
            }
            Expr::Tuple { elems, .. } => {
                for (position, elem) in elems.iter().enumerate() {
                    let element = match ty {
                        Ty::Tuple(types) => types.get(position).cloned(),
                        _ => None,
                    };
                    self.type_literals(&element.unwrap_or(Ty::Error), elem, site, sym);
                }
            }
            _ => {}
        }
    }

    /// `if c { w } else { 0xFFFF_FFFF_FFFF_FFFF }`: a branch or arm that is a
    /// packed vector or a `natural` types the literals of the others.
    pub(super) fn type_branch_literals(&mut self, value: &Expr, sym: &HashMap<String, Ty>) {
        // Not recorded: lowering reads a branch through its own target.
        let ty = self.infer_type_of(value, sym);
        if matches!(
            ty,
            Ty::Natural
                | Ty::Array {
                    family: Some(_),
                    ..
                }
        ) {
            self.type_literals(&ty, value, LiteralSite::Typed, sym);
        }
    }

    /// Keep what the strongest site makes of one integer literal. A radix
    /// literal is a bit pattern its type reads, so 64 bits are an `integer`:
    /// `0xFFFF_FFFF_FFFF_FFFF` is -1. A packed vector is checked against its
    /// width where it is stored.
    fn type_literal(&mut self, ty: &Ty, text: &str, negative: bool, span: Span, site: LiteralSite) {
        // No digits: where the parser reported a missing operand.
        if text.contains('.') || matches!(text, "" | "0x" | "0X" | "0b" | "0B") {
            return;
        }
        let magnitude = consteval::Wide::parse_literal(text);
        let sign = if negative { -1 } else { 1 };
        let value = magnitude.as_ref().and_then(|value| value.to_i128());
        let within = |low: i128, high: i128| {
            value.is_some_and(|value| (low..=high).contains(&(value * sign)))
        };
        if within(i64::MIN.into(), i64::MAX.into()) {
            return;
        }
        let pattern = text.starts_with('0')
            && text[1..].starts_with(['x', 'X', 'b', 'B'])
            && value.is_some_and(|value| value <= u64::MAX.into());
        let error = match ty {
            Ty::Integer => !pattern,
            Ty::Natural => !pattern && !within(0, u64::MAX.into()),
            _ => false,
        }
        .then(|| {
            let shown = format!("{}{text}", if negative { "-" } else { "" });
            let help = match magnitude {
                Some(magnitude) => {
                    // A negative number's sign takes a bit of its own.
                    let magnitude =
                        magnitude.sub(&consteval::Wide::from_i128(i128::from(negative)));
                    let bits = magnitude
                        .limbs()
                        .iter()
                        .rev()
                        .fold(0, |bits, limb| match bits {
                            0 => 64 - limb.leading_zeros(),
                            bits => bits + 64,
                        });
                    let holder = match (negative, bits) {
                        (true, _) => format!("`signed<{}>`", bits + 1),
                        (false, 64) => "`natural` or `unsigned<64>`".to_string(),
                        (false, _) => format!("`unsigned<{bits}>`"),
                    };
                    format!("give it a type that holds it, such as {holder}")
                }
                None => "give it a type that holds it".to_string(),
            };
            Diagnostic::error(format!("`{shown}` does not fit `{}`", self.ty_name(ty)))
                .with_code(codes::TYPE_MISMATCH)
                .at(span)
                .help(help)
        });
        // Lowering compares by the operands' types: beside a `natural`, a
        // literal left an `integer` read as negative and never equalled it.
        if *ty == Ty::Natural && error.is_none() {
            self.expr_types.borrow_mut().insert(span, Ty::Natural);
        }
        match self.oversized_literals.get(&span) {
            Some((stronger, _)) if *stronger > site => {}
            // Two instantiations of one body: either may not fit.
            Some((same, Some(_))) if *same == site => {}
            _ => {
                self.oversized_literals.insert(span, (site, error));
            }
        }
    }

    /// Report each literal its deciding site cannot hold, once every site has
    /// been seen: `9223372036854775808` printed -9223372036854775808.
    pub(super) fn report_oversized_literals(&mut self) {
        let mut errors: Vec<_> = std::mem::take(&mut self.oversized_literals)
            .into_iter()
            .filter_map(|(span, (_, error))| Some((span, error?)))
            .collect();
        errors.sort_by_key(|(span, _)| (span.file.0, span.start, span.expansion));
        for (_, error) in errors {
            self.sink.emit(error);
        }
    }

    /// An instance's connection to a newtype port (`a: Vector<integer, 3>`)
    /// is a store site, as a `let` is: `.a = [1, 2, 3]` or `.a = arr`
    /// converts through an `Assign`, recorded for lowering, and a value with
    /// no conversion is an error. Unchecked, the port read zero in silence.
    pub(super) fn check_port_connections(&mut self, l: &LetDecl, sym: &HashMap<String, Ty>) {
        let instance = l.ty.as_ref().map_or(Ty::Error, |ty| self.ast_ty(ty));
        if let Some(value) = &l.value {
            self.check_instance_connections(&instance, value, sym);
        }
    }

    /// The connections of an `instance`, by its type, or of the entity the
    /// construct names: also one assigned to an element of an instance array
    /// (`subs[k] = Sub { .. };`, #958).
    pub(super) fn check_instance_connections(
        &mut self,
        instance: &Ty,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        let Expr::Construct { ty, args, .. } = value else {
            return;
        };
        let named = ty.as_ref().map(|ty| self.ast_ty(ty));
        let instance = named.as_ref().unwrap_or(instance);
        let entity = self.entity_id(instance);
        let Some(ports) = entity.and_then(|id| self.entities.get(&id)).cloned() else {
            return;
        };
        for (position, argument) in args.iter().enumerate() {
            let Some(value) = &argument.value else {
                continue;
            };
            let port = match &argument.field {
                Some(name) => ports.iter().find(|port| port.name == name.text),
                None => ports.get(position),
            };
            let Some(port) = port else {
                continue;
            };
            if port.dir == Some(Direction::In) {
                self.check_value_range(&port.declared, value);
            }
            if self.check_connected_type(instance, port, value, sym)
                || port.dir == Some(Direction::Out)
                || matches!(value, Expr::Construct { .. })
            {
                continue;
            }
            self.type_literals(&port.ty, value, LiteralSite::Typed, sym);
            let newtype = matches!(&port.ty, Ty::Named(owner, _) if
            self.declarations.structure(*owner).is_some_and(|structure| {
                structure.base.is_some() && structure.fields.is_empty()
                    || matches!(&structure.fields[..], [field] if field.name.text == "0")
            }));
            if !newtype || self.site_assignable(&port.ty, value, sym) {
                continue;
            }
            let actual = self.type_of(value, sym);
            if matches!(actual, Ty::Error) {
                continue;
            }
            self.error_with_help(
                codes::TYPE_MISMATCH,
                expr_span(value),
                format!(
                    "type mismatch on port `{}`: the port is `{}` but the value is `{}`",
                    port.name,
                    self.ty_display(&port.ty),
                    self.ty_display(&actual)
                ),
                format!(
                    "convert the value explicitly to {}",
                    self.ty_display(&port.ty)
                ),
            );
        }
    }

    /// Report the connection of `value` to `port` of an `instance` if one is
    /// not assignable to the other as its type stands: a connection converts
    /// nothing. Whether it was reported. A literal reads through the port, and
    /// elaboration, which has every width, compares those.
    fn check_connected_type(
        &mut self,
        instance: &Ty,
        port: &PortInfo,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        let place = matches!(
            value,
            Expr::Path(_) | Expr::Field { .. } | Expr::Index { .. }
        );
        let typed = place
            || matches!(
                value,
                Expr::Call { .. } | Expr::Unary { .. } | Expr::Binary { .. }
            );
        let Ty::Named(_, arguments) = instance else {
            return false;
        };
        // A view gives the fields of its struct directions, no type.
        let declared = without_views(&port.declared);
        let declared = self.with_arguments(arguments.as_deref(), || self.ast_ty(&declared));
        let declared = self.behind_view(declared);
        let output = port.dir == Some(Direction::Out);
        // Typed alone, a literal would keep that type, not its port's.
        if !typed && (output || self.family_conflicts(&declared, value, sym).is_empty()) {
            return false;
        }
        let own = self.stored_type(&declared, value, sym);
        let own = self.behind_view(own);
        let (to, from) = if output {
            (&own, &declared)
        } else {
            (&declared, &own)
        };
        // An array on a port of a newtype converts through an `Assign`.
        let newtype = matches!((to, from), (Ty::Named(..), Ty::Array { .. }))
            && self.site_assignable(to, value, sym);
        let vec = self.resolved.lang("vec");
        // Bits of every kind connect to one another, alone and in vectors.
        let bits = |checker: &Self| {
            let (one, other) = (scalar_of(to), scalar_of(from));
            let bit = |ty| checker.implements_role(ty, "logic_encoding");
            (bit(one) && bit(other)).then(|| with_scalar(from, one))
        };
        let from = bits(self).unwrap_or_else(|| from.clone());
        let apart = match place {
            true => Self::families_differ(to, &from),
            false => !self.family_conflicts(to, value, sym).is_empty(),
        };
        // What is computed there is assigned to the port, and widens as such.
        let computed = !place && self.assignable(to, value, sym);
        let fits = !typed || newtype || computed || compatible(to, &from, vec);
        if fits && !apart {
            return false;
        }
        let place = crate::syntax::pretty::expr_string(value);
        let shown = |checker: &Self| {
            format!(
                "the port is `{}` but `{place}` is `{}`",
                checker.applied_display(&declared),
                checker.applied_display(&own)
            )
        };
        if !apart
            && lengths(to) != lengths(&from)
            && compatible(&without_lengths(to), &without_lengths(&from), vec)
        {
            let message = format!("width mismatch on port `{}`: {}", port.name, shown(self));
            self.error(codes::TYPE_MISMATCH, expr_span(value), message);
            return true;
        }
        let help = self.no_conversion_help(to, &from).unwrap_or_else(|| {
            let to = self.applied_display(to);
            match output {
                true => format!("connect a signal of the port's type and convert it: `{to}(..)`"),
                false => format!("convert it where it is connected, `{to}({place})`"),
            }
        });
        let message = format!("type mismatch on port `{}`: {}", port.name, shown(self));
        if output {
            self.error_with_help(codes::TYPE_MISMATCH, expr_span(value), message, help);
        } else {
            let to = to.clone();
            self.report_store_mismatch(message, &to, value, Some(help), sym);
        }
        true
    }

    /// `ty`, or the struct whose view it is, also in an array.
    fn behind_view(&self, ty: Ty) -> Ty {
        match ty {
            Ty::Array {
                elem,
                len,
                family: None,
                low,
            } => Ty::Array {
                elem: Box::new(self.behind_view(*elem)),
                len,
                family: None,
                low,
            },
            ty => match self.view_backing_type(&ty) {
                // A view of a generic struct does not say which.
                Some(target) => match self.ast_ty(target) {
                    Ty::Named(_, Some(_)) => Ty::Error,
                    backing => backing,
                },
                None => ty,
            },
        }
    }

    /// Whether the declaration of a vector family says how wide it is:
    /// `struct Score(unsigned<8>);`, which has no width to write.
    fn fixes_its_width(&self, family: DefId) -> bool {
        let base = (self.declarations.structure(family)).and_then(|family| family.base.as_ref());
        let base = base.and_then(|base| self.declarations.normalize_type(base));
        matches!(base.as_deref(), Some(Type::Indexed { index: Some(width), .. })
            if self.index_shape(width).0 != 0)
    }

    /// `ty` with its type arguments, by which two types of one name differ.
    pub(super) fn applied_display(&self, ty: &Ty) -> String {
        match ty {
            Ty::Named(id, Some(arguments)) if !arguments.is_empty() => {
                let arguments = (arguments.iter())
                    .map(|(_, argument)| match argument {
                        TypeArgument::Type(ty) => self.applied_display(ty),
                        value => self.type_argument_display(value),
                    })
                    .collect::<Vec<_>>();
                let name = self.ty_display(&Ty::named(*id));
                format!("{name}<{}>", arguments.join(", "))
            }
            Ty::Array {
                elem,
                len,
                family: None,
                ..
            } => format!("[{}; {len}]", self.applied_display(elem)),
            Ty::Array {
                family: Some(family),
                ..
            } if self.fixes_its_width(*family) => self.ty_display(&Ty::named(*family)),
            ty => self.ty_display(ty),
        }
    }

    /// Validate construction only when the target names a resolved struct.
    pub(super) fn check_struct_literal_fields(&mut self, l: &LetDecl, sym: &HashMap<String, Ty>) {
        let Some(ty) = &l.ty else { return };
        let Some(value) = &l.value else { return };
        self.check_struct_literal_value(ty, value, sym);
    }

    /// Check a struct literal against its declared type. Privacy constrains
    /// constructing the representation, not every use of the value.
    pub(super) fn check_struct_literal_value(
        &mut self,
        declared: &Type,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        // Privacy constrains representation construction, not every value
        // expression assigned to a struct-typed slot. A call, operator result,
        // or another variable already denotes a constructed value.
        if !matches!(value, Expr::Construct { .. } | Expr::Concat { .. }) {
            return;
        }
        let Some(ty) = self.declarations.normalize_type(declared) else {
            return;
        };
        let Some(head) = self.type_key(&ty) else {
            return;
        };
        if self.struct_type_id(&ty).is_none() {
            return;
        }
        let expected = self.ast_ty(&ty);
        self.check_struct_literal_for_head(&expected, &head, value, sym);
    }

    /// Validate a contextual struct literal when only the consumer's semantic
    /// type is available (assignments, returns, and call arguments). Returns
    /// true when this was a struct-literal context, so the caller does not also
    /// emit a generic mismatch for the literal's intentionally context-free
    /// `Ty::Error`.
    pub(super) fn check_struct_literal_for_ty(
        &mut self,
        expected: &Ty,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        if !matches!(value, Expr::Construct { .. } | Expr::Concat { .. }) {
            return false;
        }
        let Ty::Named(id, _) = expected else {
            return false;
        };
        let Some(head) = self.definition_key(*id) else {
            return false;
        };
        if self.declarations.structure(*id).is_none() {
            return false;
        }
        self.check_struct_literal_for_head(expected, &head, value, sym);
        true
    }

    /// Check a struct literal against a known struct head, reporting missing,
    /// unknown or ill-typed fields.
    pub(super) fn check_struct_literal_for_head(
        &mut self,
        expected: &Ty,
        head: &str,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        let Ty::Named(owner, _) = expected else {
            return;
        };
        let fields = self.base_struct_fields_of(*owner);
        if fields.is_empty() {
            return;
        }

        // Expected-vs-explicit type belongs to the consumer relationship, not
        // to the literal itself. Run it before the single-shot guard so an
        // expression walk may validate `B { .. }` and a later assignment may
        // still diagnose that `A` was required.
        if let Expr::Construct {
            ty: Some(actual),
            span,
            ..
        } = value
        {
            let actual = self.ast_ty(actual);
            if !compatible(expected, &actual, self.resolved.lang("vec")) {
                self.error(
                    codes::TYPE_MISMATCH,
                    *span,
                    format!(
                        "cannot construct {} where {} is required",
                        self.ty_display(&actual),
                        self.ty_display(expected)
                    ),
                );
                return;
            }
        }

        if !self
            .checked_struct_literals
            .borrow_mut()
            .insert(value as *const Expr as usize)
        {
            return;
        }

        if let Some(private) = fields.iter().find_map(|field| {
            let visibility = self.field_visibility_for(*owner, field)?;
            (!visibility.is_pub && !self.member_access_allowed(&visibility, expr_span(value)))
                .then_some(visibility)
        }) {
            self.sink.emit(
                Diagnostic::error(format!(
                    "cannot construct `{head}` here because it has private fields"
                ))
                .with_code(codes::PRIVATE_MEMBER)
                .at(expr_span(value))
                .label(private.span, "private field declared here")
                .help(format!(
                    "construct it in `impl {head}` and expose a `pub` constructor, or make its representation fields `pub`"
                )),
            );
            return;
        }

        let (args, spread, span) = match value {
            Expr::Construct {
                args, spread, span, ..
            } => (args.as_slice(), spread.as_deref(), *span),
            // A name-less positional literal (`{ a, b }`) is represented as
            // concatenation until its declared struct type supplies context.
            Expr::Concat { parts, span } => {
                if parts.len() > fields.len() {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!(
                            "literal for `{head}` has {} values but only {} fields",
                            parts.len(),
                            fields.len()
                        ),
                    );
                }
                for (field, value) in fields.iter().zip(parts) {
                    self.check_struct_field_value(expected, field, value, sym);
                }
                // `{ 42 }` for a two-field struct leaves the rest at the
                // default, as a named literal does (#566).
                if let Some(missing) = fields.get(parts.len()..).filter(|m| !m.is_empty()) {
                    self.sink.emit(
                        Diagnostic::warning(format!(
                            "literal for `{head}` leaves {} at the default value",
                            missing
                                .iter()
                                .map(|f| format!("`{f}`"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ))
                        .with_code(codes::INCOMPLETE_STRUCT_LITERAL)
                        .at(*span)
                        .help(
                            "give every field a value, or copy the rest with `{ ..base, .x = v }`",
                        ),
                    );
                }
                return;
            }
            _ => return,
        };

        if let Some(base) = spread {
            if !self.assignable(expected, base, sym) {
                let actual = self.type_of(base, sym);
                self.error(
                    codes::TYPE_MISMATCH,
                    expr_span(base),
                    format!(
                        "struct spread for `{head}` has type {}, expected {}",
                        self.ty_display(&actual),
                        self.ty_display(expected)
                    ),
                );
            }
        }

        let mut seen: HashSet<String> = HashSet::new();
        let mut positional = false;
        for (position, c) in args.iter().enumerate() {
            match &c.field {
                // A misspelled name was dropped whole: the field kept its
                // default and the literal still type-checked.
                Some(f) if !fields.iter().any(|n| n == &f.text) => self.error_with_help(
                    codes::TYPE_MISMATCH,
                    f.span,
                    format!("struct `{head}` has no field `{}`", f.text),
                    format!("`{head}` has: {}", fields.join(", ")),
                ),
                Some(f) => {
                    seen.insert(f.text.clone());
                    if let Some(value) = &c.value {
                        self.check_struct_field_value(expected, &f.text, value, sym);
                    }
                }
                None => {
                    positional = true;
                    if let (Some(field), Some(value)) = (fields.get(position), &c.value) {
                        self.check_struct_field_value(expected, field, value, sym);
                    }
                }
            }
        }
        if positional && args.len() > fields.len() {
            self.error(
                codes::TYPE_MISMATCH,
                span,
                format!(
                    "literal for `{head}` has {} values but only {} fields",
                    args.len(),
                    fields.len()
                ),
            );
        }
        // A spread supplies the rest, and the positional form is bound by
        // ordinal elsewhere.
        if spread.is_some() || positional {
            return;
        }
        let missing: Vec<&str> = fields
            .iter()
            .filter(|f| !seen.contains(*f))
            .map(|f| f.as_str())
            .collect();
        if !missing.is_empty() {
            self.sink.emit(
                Diagnostic::warning(format!(
                    "literal for `{head}` leaves {} at the default value",
                    missing
                        .iter()
                        .map(|f| format!("`{f}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
                .with_code(codes::INCOMPLETE_STRUCT_LITERAL)
                .at(span)
                .help("give every field a value, or copy the rest with `{ ..base, .x = v }`"),
            );
        }
    }

    /// Check one field's value against the field's declared type.
    pub(super) fn check_struct_field_value(
        &mut self,
        receiver: &Ty,
        field: &str,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        let Ty::Named(display_owner, _) = receiver else {
            return;
        };
        let Some((owner, declaration)) = self.applied_field_contract(receiver, field) else {
            return;
        };
        let Ty::Named(_, arguments) = &owner else {
            return;
        };
        let saved = self.bind_arguments(arguments.as_deref());
        self.check_bound_struct_field(*display_owner, &declaration.ty, field, value, sym);
        self.check_value_range(&declaration.ty, value);
        self.restore_arguments(saved);
    }

    fn check_bound_struct_field(
        &mut self,
        owner: DefId,
        declared: &Type,
        field: &str,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        let expected = self.ast_ty(declared);
        self.type_literals(&expected, value, LiteralSite::Typed, sym);

        // A name-less nested literal gets its type from this field. Recurse so
        // every nested leaf is contextualized, instead of accepting it merely
        // because an unknown expression type suppresses compatibility checks.
        if self.check_struct_literal_for_ty(&expected, value, sym) {
            return;
        }

        // A field is a store site: an `impl Assign` converts into it, as into a
        // `let` (conversions proposal).
        if !matches!(expected, Ty::Error) && !self.site_assignable(&expected, value, sym) {
            let Some(owner) = self.definition_key(owner) else {
                return;
            };
            let actual = self.stored_type(&expected, value, sym);
            let message = format!(
                "cannot initialize `{owner}.{field}` ({}) with {}",
                self.ty_display(&expected),
                self.ty_display(&actual)
            );
            let help = format!(
                "convert the value explicitly to {}",
                self.ty_display(&expected)
            );
            self.report_store_mismatch(message, &expected, value, Some(help), sym);
        }
        // A field's constant must fit it: `{ .y = 20 }` into an
        // `unsigned<4>` field stored 4 (#489).
        self.check_literal_fit(&expected, value);
    }

    /// The inclusive labels of a packed vector or data-array declaration:
    /// `unsigned<15..8>` is `(15, 8)`, left then right, while `unsigned<8>`
    /// and `[unsigned<8>; 4]` are `(7, 0)` and `(0, 3)`. Instance arrays use
    /// the same declared labels; unknown parametric bounds return `None`.
    pub(super) fn declared_index_bounds(&self, decl_ty: &Type) -> Option<(i64, i64)> {
        let resolved = self.declarations.normalize_type(decl_ty)?;
        let Type::Indexed {
            index: Some(ix),
            vector,
            ..
        } = resolved.as_ref()
        else {
            return None;
        };
        match self.ast_ty(&resolved) {
            Ty::Array { .. } => {}
            _ => return None,
        }
        // In written order, `'left` then `'right`: an open range's omitted
        // bound is one of them (`down[..4]` is `7..4`).
        match ix.as_ref() {
            // Folded: a format type's range is written in its parameters,
            // and `ufixed<8, 4>` expands to `ufixed[8 - 4 - 1..0 - 4]`. Read
            // as `0..7`, its half bit `x[-1]` was rejected (#245).
            Expr::Range { lo, hi, .. } => {
                Some((self.constant_value(lo)?, self.constant_value(hi)?))
            }
            other => {
                let n = self.constant_value(other)?;
                (n > 0).then_some(match vector {
                    true => (n - 1, 0),
                    false => (0, n - 1),
                })
            }
        }
    }

    /// `y = 50` where `y: integer<0..10>`. The initializer form was checked,
    /// the assignment form was not — and the value wraps to the storage width
    /// (50 -> 2), so the runtime range assert saw an in-range value and the
    /// violation vanished.
    pub(super) fn check_assign_range(
        &mut self,
        target: &Expr,
        value: &Expr,
        ranged: &HashMap<String, (i64, i64)>,
    ) {
        let Some(name) = target_root_name(target) else {
            return;
        };
        let Some(&(lo, hi)) = ranged.get(&name) else {
            return;
        };
        let Some(v) = self.constant_value(value) else {
            return;
        };
        if v < lo || v > hi {
            self.error(
                codes::TYPE_MISMATCH,
                expr_span(value),
                format!("value {v} is outside the range {lo}..{hi}"),
            );
        }
    }

    /// Check a value against a ranged numeric's declared domain, so an
    /// out-of-range constant is rejected at compile time.
    /// Each value of an array, a tuple and a branch is one of its own.
    pub(super) fn check_value_range(&mut self, decl_ty: &Type, value: &Expr) {
        if matches!(
            value,
            Expr::Array { .. } | Expr::Repeat { .. } | Expr::Tuple { .. }
        ) {
            let Some(ty) = self.declarations.normalize_type(decl_ty) else {
                return;
            };
            match (ty.as_ref(), value) {
                (Type::Indexed { base, .. }, Expr::Array { elems, .. }) => {
                    let base = base.as_ref().clone();
                    (elems.iter()).for_each(|elem| self.check_value_range(&base, elem));
                }
                (Type::Indexed { base, .. }, Expr::Repeat { value, .. }) => {
                    let base = base.as_ref().clone();
                    self.check_value_range(&base, value);
                }
                (Type::Tuple { elems: types, .. }, Expr::Tuple { elems, .. }) => {
                    for (ty, elem) in types.clone().iter().zip(elems) {
                        self.check_value_range(ty, elem);
                    }
                }
                _ => {}
            }
            return;
        }
        let Some((a, b)) = self.declared_range(decl_ty) else {
            return;
        };
        let (min, max) = (a.min(b), a.max(b));
        if let Some(v) = self.constant_value(value) {
            if v < min || v > max {
                self.error(
                    codes::TYPE_MISMATCH,
                    expr_span(value),
                    format!("value {v} is outside the range {min}..{max}"),
                );
            }
        }
    }
}

/// The type of a literal operand that `ty` types: `real` arithmetic widens
/// the `integer` the literal is.
pub(super) fn widened(ty: &Ty) -> &Ty {
    match ty {
        Ty::Real => &Ty::Integer,
        ty => ty,
    }
}

/// `ty` with the struct of each view it applies, to it or to its elements.
fn without_views(ty: &Type) -> Type {
    match ty {
        Type::View { target, .. } => (**target).clone(),
        Type::Indexed {
            base,
            index,
            vector: false,
            span,
        } => Type::Indexed {
            base: Box::new(without_views(base)),
            index: index.clone(),
            vector: false,
            span: *span,
        },
        ty => ty.clone(),
    }
}

/// What an array holds in the end, or the type itself.
fn scalar_of(ty: &Ty) -> &Ty {
    match ty {
        Ty::Array { elem, .. } => scalar_of(elem),
        ty => ty,
    }
}

/// `ty` with `scalar` as [`scalar_of`] it.
fn with_scalar(ty: &Ty, scalar: &Ty) -> Ty {
    match ty {
        Ty::Array {
            elem,
            len,
            family,
            low,
        } => Ty::Array {
            elem: Box::new(with_scalar(elem, scalar)),
            len: *len,
            family: *family,
            low: *low,
        },
        _ => scalar.clone(),
    }
}

/// The length of each array in `ty`, outermost first.
fn lengths(ty: &Ty) -> Vec<u32> {
    let (mut found, mut at) = (Vec::new(), ty);
    while let Ty::Array { elem, len, .. } = at {
        found.push(*len);
        at = elem;
    }
    found
}

/// `ty` with the lengths of its arrays open.
fn without_lengths(ty: &Ty) -> Ty {
    match ty {
        Ty::Array {
            elem, family, low, ..
        } => Ty::Array {
            elem: Box::new(without_lengths(elem)),
            len: 0,
            family: *family,
            low: *low,
        },
        ty => ty.clone(),
    }
}

//! Field and method access: existence, visibility, and argument checks.

use super::*;

impl<'a> Checker<'a> {
    /// Explicit unconditionally applicable method contracts. The resolved
    /// trait identity comes from the original impl, never its displayed name.
    pub(super) fn method_trait_ids(
        &self,
        owner: &str,
        member: &str,
    ) -> impl Iterator<Item = DefId> + '_ {
        self.method_overloads
            .get(&(owner.to_owned(), member.to_owned()))
            .into_iter()
            .flatten()
            .filter(|method| {
                !method.has_receiver() || !method.implementation.has_specialized_receiver()
            })
            .filter_map(|method| {
                self.resolved
                    .resolved(method.implementation.trait_.as_ref()?.span)
            })
    }

    /// `p.nosuch` on a struct/entity: the field access lowered to `Unknown`, so
    /// the driver silently carried no value. Struct receivers are checked, as
    /// are entity ports and bus ports through their view's backing struct; the
    /// check walks a struct derivation chain so an inherited field counts as
    /// present.
    pub(super) fn check_field_exists(
        &mut self,
        base: &Expr,
        field: &Ident,
        sym: &HashMap<String, Ty>,
    ) {
        let base_ty = self.type_of(base, sym);
        if self.is_view_method_receiver(base, &base_ty)
            && self
                .receiver_method_head(base, &base_ty)
                .is_some_and(|head| self.methods.contains_key(&(head, field.text.clone())))
        {
            return;
        }
        if let Ty::Tuple(elems) = &base_ty {
            if !field
                .text
                .parse::<usize>()
                .is_ok_and(|index| index < elems.len())
            {
                self.error_with_help(
                    codes::UNKNOWN_NAME,
                    field.span,
                    format!(
                        "`{}` has no position `{}`",
                        self.ty_display(&base_ty),
                        field.text
                    ),
                    format!(
                        "a tuple's positions are `.0` to `.{}`",
                        elems.len().saturating_sub(1)
                    ),
                );
            }
            return;
        }
        // A scalar, an enum value or an array has no fields: `x.foo` on an
        // `integer` passed and did not lower (#259).
        let fieldless = match &base_ty {
            Ty::Integer | Ty::Natural | Ty::Real | Ty::Char => true,
            Ty::Array { family: None, .. } => true,
            Ty::Named(_, _) => self.is_enum_ty(&base_ty),
            _ => false,
        };
        if fieldless {
            self.error(
                codes::UNKNOWN_NAME,
                field.span,
                format!(
                    "`{}` has no field `{}`",
                    self.ty_display(&base_ty),
                    field.text
                ),
            );
            return;
        }
        let Some(head) = self.ty_head(&base_ty) else {
            return;
        };
        // A view's method reaches here through a bus. Read bare (`d.tag`), a
        // struct's method is no value, and failed in lowering (#574); a call
        // (`d.tag()`) is checked as one and does not come here.
        if self
            .methods
            .contains_key(&(head.clone(), field.text.clone()))
        {
            let has_field = matches!(&base_ty, Ty::Named(owner, _)
                if self.field_declaration(*owner, &field.text).is_some());
            if !has_field && self.is_struct_ty(&base_ty) {
                self.error_with_help(
                    codes::TYPE_MISMATCH,
                    field.span,
                    format!(
                        "`{}` is a method of `{}`, not a field",
                        field.text,
                        self.key_leaf(&head)
                    ),
                    format!("call it: `.{}()`", field.text),
                );
            }
            return;
        }
        // An entity value exposes ports, not the storage declarations in its
        // implementation. Previously every non-port field returned silently
        // here because entities are not structs, so `instance.hidden` could
        // survive semantic checking even though lowering had no such member.
        if let Some(entity) = self.entity_id(&base_ty) {
            if self
                .entities
                .get(&entity)
                .is_some_and(|ports| ports.iter().any(|port| port.name == field.text))
            {
                return;
            }
            if let Some(declaration) = self
                .private_entity_members
                .get(&(entity, field.text.clone()))
                .copied()
            {
                self.sink.emit(
                    Diagnostic::error(format!(
                        "implementation member `{}::{}` is private to the entity",
                        self.key_leaf(&head),
                        field.text
                    ))
                    .with_code(codes::PRIVATE_MEMBER)
                    .at(field.span)
                    .label(declaration, "private implementation member declared here")
                    .help("expose entity behavior through ports"),
                );
            } else {
                self.error(
                    codes::UNKNOWN_NAME,
                    field.span,
                    format!(
                        "entity `{}` has no port or method `{}`",
                        self.key_leaf(&head),
                        field.text
                    ),
                );
            }
            return;
        }
        // A bus port (`bus: Stream Source`) types as the *view*, which owns no
        // fields, so the walk below found no struct and returned silently —
        // leaving every field access through a bus unchecked.
        let through_view = self.view_backing(&base_ty);
        let borrowed_owner = if through_view.is_some() {
            self.view_backing_type(&base_ty)
                .and_then(|target| self.struct_type_id(target))
        } else {
            match &base_ty {
                Ty::Named(owner, _) if self.declarations.structure(*owner).is_some() => {
                    Some(*owner)
                }
                _ => None,
            }
        };
        let head = through_view.clone().unwrap_or(head);
        // The backing struct's own methods are callable through the bus, and
        // reach here as field nodes just as the view's own methods do.
        if self
            .methods
            .contains_key(&(head.clone(), field.text.clone()))
        {
            return;
        }
        let fields = if let Some(owner) = borrowed_owner {
            if field.text.parse::<usize>().is_ok()
                && self.applied_field_type(&base_ty, &field.text).is_some()
            {
                return;
            }
            if self.field_declaration(owner, &field.text).is_some() {
                if through_view.is_none() {
                    self.check_field_visibility(owner, field);
                }
                return;
            }
            // Resolution already reports cyclic derivation; its interface is unknown.
            if self.struct_field_count(owner).is_none() {
                return;
            }
            self.base_struct_fields_of(owner)
        } else if self.is_array_family(&head) {
            Vec::new()
        } else {
            return;
        };
        let mut d = Diagnostic::error(format!(
            "`{}` has no field `{}`",
            self.key_leaf(&head),
            field.text
        ))
        .with_code(codes::UNKNOWN_NAME)
        .at(field.span);
        if !fields.is_empty() {
            d = d.help(format!("it has: {}", fields.join(", ")));
        }
        self.sink.emit(d);
    }

    /// Reject access to a private field from outside the owning type's module
    /// (E-P024).
    pub(super) fn check_field_visibility(&mut self, owner: DefId, field: &Ident) {
        let Some(visibility) = self.field_visibility_for(owner, &field.text) else {
            return;
        };
        if visibility.is_pub || self.member_access_allowed(&visibility, field.span) {
            return;
        }
        self.sink.emit(
            Diagnostic::error(format!(
                "field `{}.{}` is private to its owning type",
                visibility.owner, field.text
            ))
            .with_code(codes::PRIVATE_MEMBER)
            .at(field.span)
            .label(visibility.span, "declared private here")
            .help(format!(
                "mark the field `pub`, or expose the operation through a `pub fn` in `impl {}`",
                visibility.owner
            )),
        );
    }

    /// A specialization is valid only when its original receiver pattern,
    /// including literal template values, matches the checked application.
    pub(super) fn specialized_receiver_method(
        &self,
        receiver: &Ty,
        name: &str,
    ) -> Option<MethodContract<'a>> {
        let Ty::Named(owner, Some(_)) = receiver else {
            return None;
        };
        let key = (self.definition_key(*owner)?, name.to_owned());
        let mut matches = self
            .method_overloads
            .get(&key)?
            .iter()
            .copied()
            .filter(|method| {
                method.has_receiver()
                    && method.implementation.has_specialized_receiver()
                    && self
                        .with_impl_scope(receiver, method.implementation, || ())
                        .is_some()
            });
        let method = matches.next()?;
        matches.next().is_none().then_some(method)
    }

    /// A method call whose name no impl provides for the receiver's type.
    /// It used to lower to `Unknown` — silently producing a driver with an
    /// unknown value, or (worse) an unknown *condition*, so an `if
    /// clk.typo()` block quietly became combinational.
    ///
    /// Deliberately conservative: only a receiver whose type head is known
    /// *and* which has at least one method recorded is checked, so a type
    /// whose methods this stage never collected can't false-positive.
    pub(super) fn check_method_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        let Expr::Field { base, field, span } = callee else {
            return;
        };
        // A `Vec<T>` takes `Vec`'s methods and a runtime array's `push`.
        let declared = self.type_of(base, sym);
        let recv = runtime_view(&declared, self.resolved.lang("vec"));
        if let Some(method) = self.specialized_receiver_method(&recv, &field.text) {
            let Some(owner) = self.type_kind_name(&recv) else {
                return;
            };
            if !self.enforce_method_visibility(
                &(owner.clone(), field.text.clone()),
                self.method_visibility(&owner, method),
                field.span,
            ) {
                return;
            }
            if let Some(id) = self.resolved.declared(method.function.name.span) {
                self.specialized_calls.insert(*span, id);
            }
            let expected = method.parameters().count();
            if args.len() != expected {
                self.error(
                    codes::TYPE_MISMATCH,
                    *span,
                    format!(
                        "`{owner}::{}` takes {expected} argument(s) but {} were given",
                        field.text,
                        args.len()
                    ),
                );
                return;
            }
            self.check_generic_params(method.function, *span, args, sym);
            for (argument, parameter) in args.iter().zip(method.parameters()) {
                if let Some(ty) = &parameter.ty {
                    let wanted = self.ast_ty_for_method(ty, &recv, method);
                    if !self.site_assignable(&wanted, argument, sym) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            expr_span(argument),
                            format!(
                                "`{owner}::{}` needs an argument of type {}",
                                field.text,
                                self.ty_display(&wanted)
                            ),
                        );
                    }
                }
            }
            return;
        }
        // Growth belongs to `Vec<T>`; a `[T]` takes its length from its
        // value (vec phase 5).
        if field.text == "push" {
            if let Ty::Array {
                elem,
                len: 0,
                family: None,
                ..
            } = &declared
            {
                self.error_with_help(
                    codes::INVALID_METHOD_CALL,
                    *span,
                    format!("`[{}]` cannot grow", self.ty_display(elem)),
                    format!(
                        "declare it `Vec<{}>`: a `Vec` grows by `push`, a `[T]` takes its length from its value",
                        self.ty_display(elem)
                    ),
                );
                return;
            }
        }
        // A blanket impl's method (`impl<T> ToString for T`) is every
        // type's, unless the type declares its own.
        let blanket = ("*".to_string(), field.text.clone());
        if self.methods.contains_key(&blanket) {
            let own = self
                .receiver_method_head(base, &recv)
                .is_some_and(|head| self.methods.contains_key(&(head, field.text.clone())))
                || self
                    .receiver_method_backing(base, &recv)
                    .is_some_and(|(_, head)| {
                        self.methods.contains_key(&(head, field.text.clone()))
                    })
                || matches!(recv, Ty::Array { family: None, .. })
                    && (self.array_methods.contains(&field.text)
                        || matches!(recv, Ty::Array { len: 0, .. })
                            && self.vec_key().is_some_and(|key| {
                                self.methods.contains_key(&(key, field.text.clone()))
                            }));
            if !own {
                return;
            }
        }
        // A method `std::vec::Vec` declares (`v.len()`) is checked as any
        // method is, through `method_head` (proposal `vec`).
        let vec_method = matches!(
            &recv,
            Ty::Array {
                len: 0,
                family: None,
                ..
            }
        ) && self
            .vec_key()
            .is_some_and(|key| self.methods.contains_key(&(key, field.text.clone())));
        if vec_method
            && Self::char_store(&recv)
            && matches!(field.text.as_str(), "insert" | "remove")
        {
            self.vec_char_unsupported(field.span, &format!("`Vec<Char>::{}`", field.text));
        }
        // A runtime array (`[T]`) grows by `push`, as a Rust `Vec` does.
        if let Ty::Array {
            elem,
            len: 0,
            family: None,
            ..
        } = &recv
        {
            if !vec_method {
                match (field.text.as_str(), args) {
                    ("push", [value]) => {
                        if !self.assignable(elem, value, sym) {
                            self.error(
                                codes::TYPE_MISMATCH,
                                expr_span(value),
                                format!(
                                    "cannot push {} onto {}",
                                    self.ty_display(&self.type_of(value, sym)),
                                    self.ty_display(&recv)
                                ),
                            );
                        }
                    }
                    _ => self.error_with_help(
                        codes::INVALID_METHOD_CALL,
                        *span,
                        format!("a runtime array has no method `{}`", field.text),
                        "a runtime array has `push(value)`; its length is `xs::length`".to_string(),
                    ),
                }
                return;
            }
        }
        // A fixed array has only its blanket methods, and a tuple none:
        // `xs.push(4)` and `p.foo()` passed and did not lower (#205). A
        // string (`[Char]`) is one too: any method passed (#472).
        let fixed_array = matches!(recv, Ty::Array { family: None, .. });
        if (fixed_array && !vec_method && !self.array_methods.contains(&field.text))
            || matches!(recv, Ty::Tuple(_))
        {
            let string = matches!(&recv, Ty::Array { elem, len: 0, .. } if matches!(elem.as_ref(), Ty::Char));
            self.error_with_help(
                codes::INVALID_METHOD_CALL,
                *span,
                format!(
                    "`{}` has no method `{}`",
                    if string {
                        "[Char]".to_string()
                    } else {
                        self.ty_display(&recv)
                    },
                    field.text
                ),
                if string {
                    "fixed text is a `Char` array: it has the array methods, and its length is `s::length`"
                        .to_string()
                } else if fixed_array {
                    "a fixed-size array cannot grow; its length is `xs::length`".to_string()
                } else {
                    "a tuple has fields `.0`, `.1`, ..., not methods".to_string()
                },
            );
            return;
        }
        let Some(head) = self.receiver_method_head(base, &recv) else {
            return;
        };
        let key = (head.clone(), field.text.clone());
        // `names.sort()` of a `Vec<String>`: `sort` is in `impl<T: Ord<T>>
        // Vec<T>`, so only a `Vec` whose elements order has it, as Rust's.
        if let Some((parameter, given, bound)) = self.unmet_method_bound(&declared, &field.text) {
            self.error_with_help(
                codes::INVALID_METHOD_CALL,
                *span,
                format!(
                    "`{}` needs `{parameter}: {bound}`, and `{given}` is not",
                    field.text
                ),
                format!("`{}` is declared where `{parameter}: {bound}`", field.text),
            );
            return;
        }
        if self.methods.contains_key(&key) {
            if self.entity_id(&recv).is_some() && !is_self_value(base) {
                self.error_with_help(
                    codes::PRIVATE_MEMBER,
                    *span,
                    format!(
                        "entity method `{}::{}` cannot be called through an instance yet",
                        self.key_leaf(&head),
                        field.text
                    ),
                    "expose behavior through ports; cross-hierarchy method calls do not yet have defined hardware semantics".to_string(),
                );
                return;
            }
            if !self.check_method_visibility(&key, field.span) {
                return;
            }
            if !self
                .methods
                .get(&key)
                .is_some_and(|method| method.has_receiver())
            {
                self.error_with_help(
                    codes::INVALID_METHOD_CALL,
                    *span,
                    format!(
                        "associated function `{}::{}` has no `self` receiver",
                        head, field.text
                    ),
                    format!("call it as `{}::{}(...)`", head, field.text),
                );
                return;
            }
            if self.is_view_method_receiver(base, &recv) {
                self.record_view_method_call(&key, *span);
            }
            self.check_collected_method_args(&head, &recv, &field.text, *span, args, sym);
            return;
        }
        // A view receiver may use inherent methods of its backing struct.
        if let Some((target, backing)) = self.receiver_method_backing(base, &recv) {
            let backing_key = (backing.clone(), field.text.clone());
            if self.methods.contains_key(&backing_key) {
                if !self.check_method_visibility(&backing_key, field.span) {
                    return;
                }
                if !self
                    .methods
                    .get(&backing_key)
                    .is_some_and(|method| method.has_receiver())
                {
                    self.error_with_help(
                        codes::INVALID_METHOD_CALL,
                        *span,
                        format!(
                            "associated function `{}::{}` has no `self` receiver",
                            backing, field.text
                        ),
                        format!("call it as `{}::{}(...)`", backing, field.text),
                    );
                    return;
                }
                self.record_view_method_call(&backing_key, *span);
                self.check_collected_method_args(&backing, &target, &field.text, *span, args, sym);
                return;
            }
        }
        // Only complain about a type we know all the methods of: one with
        // methods, or a declared struct or enum, which has none without an
        // impl (`p.foo()` on a bare struct passed and did not lower, #222).
        if !self.methods.keys().any(|(h, _)| *h == head)
            && !self.is_struct_ty(&recv)
            && !self.is_enum_ty(&recv)
            && !matches!(head.as_str(), "integer" | "natural" | "real" | "Char")
        {
            return;
        }
        let mut known: Vec<&str> = self
            .methods
            .keys()
            .filter(|(h, _)| *h == head)
            .map(|(_, m)| m.as_str())
            .collect();
        known.sort();
        // Named as written (`String`), as the field message names a type.
        let mut d = Diagnostic::error(format!(
            "`{}` has no method `{}`",
            self.key_leaf(&head),
            field.text
        ))
        .with_code(codes::INVALID_METHOD_CALL)
        .at(*span);
        if !known.is_empty() {
            d = d.help(format!("it has: {}", known.join(", ")));
        }
        self.sink.emit(d);
    }

    /// Check `Type::function(args)` against the same collected impl signature
    /// as receiver syntax, while enforcing that this declaration has no
    /// `self` parameter.
    pub(super) fn check_associated_call(
        &mut self,
        callee: &Expr,
        qualifier: Option<&Type>,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        let Expr::Path(path) = callee else { return };
        if path.segments.len() < 2 {
            return;
        }
        let Some(mut owner) = self.associated_owner_key(path) else {
            return;
        };
        let name = &path.segments[path.segments.len() - 1].text;
        // A type's own `fn default(..)` replaces the derived `T::default()`.
        let declared = self.methods.contains_key(&(owner.clone(), name.clone()));
        if name == "default" && !declared && self.associated_conversion_ty(path).is_some() {
            if !args.is_empty() {
                self.error(
                    codes::TYPE_MISMATCH,
                    expr_span(callee),
                    format!(
                        "`{owner}::default` takes no arguments, but {} were given",
                        args.len()
                    ),
                );
            }
            return;
        }
        // `T::new()` was the default's old name (W-P020, retired); `new` is
        // an ordinary constructor name a type declares itself.
        if name == "new" && !declared && self.associated_conversion_ty(path).is_some() {
            let owner_name = &path.segments[path.segments.len() - 2];
            self.error_with_help(
                codes::UNKNOWN_NAME,
                expr_span(callee),
                format!("`{owner}` has no function `new`"),
                format!(
                    "the default constructor is `{0}::default()`, or `{0}()`",
                    owner_name.text
                ),
            );
            return;
        }
        // `Vector<integer, 3>::cross`: a specialized impl's methods are kept
        // under its own key (#886).
        if let Some(head) = qualifier
            .and_then(|qualifier| self.method_head(&self.ast_ty(qualifier)))
            .filter(|head| self.methods.contains_key(&(head.clone(), name.clone())))
        {
            owner = head;
        }
        // A specialized impl's receiver member is kept only as an overload,
        // matched against the qualifier's application.
        let specialized = qualifier.is_some_and(|qualifier| {
            self.specialized_receiver_method(&self.ast_ty(qualifier), name)
                .is_some()
        });
        let key = (owner.clone(), name.clone());
        if !specialized && !self.methods.contains_key(&key) {
            return;
        }
        if !specialized && !self.check_method_visibility(&key, expr_span(callee)) {
            return;
        }
        if specialized
            || self
                .methods
                .get(&key)
                .is_some_and(|method| method.has_receiver())
        {
            self.error_with_help(
                codes::INVALID_METHOD_CALL,
                expr_span(callee),
                format!("method `{owner}.{name}` has a receiver"),
                format!(
                    "call it on a `{owner}` value, e.g. `value.{name}(...)`, or declare it \
                     `static fn {name}` if it needs none"
                ),
            );
            return;
        }
        let applied = qualifier
            .map(|qualifier| self.ast_ty(qualifier))
            .or_else(|| self.associated_owner_ty(path))
            .unwrap_or(Ty::Error);
        self.check_collected_method_args(&owner, &applied, name, expr_span(callee), args, sym);
    }

    fn collected_method_visibility(&self, key: &(String, String)) -> Option<MemberVisibility> {
        let method = *self.methods.get(key)?;
        Some(self.method_visibility(&key.0, method))
    }

    fn method_visibility(&self, owner: &str, method: MethodContract<'a>) -> MemberVisibility {
        let implementation = method.implementation;
        let function = method.function;
        let contract = implementation
            .trait_
            .as_ref()
            .and_then(|path| self.resolved.resolved(path.span))
            .and_then(|id| self.declarations.trait_decl(id));
        MemberVisibility {
            is_pub: contract
                .map(|contract| contract.is_pub)
                .unwrap_or(function.is_pub || implementation.trait_.is_some()),
            type_private: implementation.trait_.is_none(),
            owner: owner.to_owned(),
            module: contract
                .map(|contract| self.module_of(contract.span))
                .unwrap_or_else(|| self.module_of(implementation.span)),
            span: contract
                .map(|contract| contract.name.span)
                .unwrap_or(function.name.span),
        }
    }

    /// Reject a call to a private method from outside its module. Returns
    /// whether the call is allowed.
    pub(super) fn check_method_visibility(
        &mut self,
        key: &(String, String),
        use_span: Span,
    ) -> bool {
        let Some(visibility) = self.collected_method_visibility(key) else {
            return true;
        };
        self.enforce_method_visibility(key, visibility, use_span)
    }

    fn enforce_method_visibility(
        &mut self,
        key: &(String, String),
        visibility: MemberVisibility,
        use_span: Span,
    ) -> bool {
        if visibility.is_pub || self.member_access_allowed(&visibility, use_span) {
            return true;
        }
        let boundary = if visibility.type_private {
            "its owning type".to_string()
        } else {
            format!("module `{}`", visibility.module)
        };
        self.sink.emit(
            Diagnostic::error(format!(
                "method `{}::{}` is private to {boundary}",
                key.0, key.1,
            ))
            .with_code(codes::PRIVATE_MEMBER)
            .at(use_span)
            .label(visibility.span, "declared private here")
            .help(if visibility.type_private {
                "mark the inherent method `pub` to include it in the type's API"
            } else {
                "mark the trait `pub` to expose its methods outside its module"
            }),
        );
        false
    }

    /// Whether a member is reachable from `use_span`. A private representation
    /// member belongs to the nominal type's module, not to whoever holds a value
    /// of it.
    pub(super) fn member_access_allowed(
        &self,
        visibility: &MemberVisibility,
        use_span: Span,
    ) -> bool {
        // A private representation member belongs to the nominal type, not to
        // every declaration that happens to share its module. The module
        // check keeps a foreign trait impl from acquiring private access just
        // by targeting the type; the owner check excludes module functions and
        // impls of neighboring types.
        if self.module_of(use_span) != visibility.module {
            return false;
        }
        if !visibility.type_private {
            return true;
        }
        let self_owner = self
            .current_self_ty
            .borrow()
            .as_ref()
            .and_then(|ty| self.ty_head(ty));
        self_owner.as_deref() == Some(visibility.owner.as_str())
            || self.current_impl_owner.borrow().as_deref() == Some(visibility.owner.as_str())
    }

    /// Hand off the exact applied-view or backing method to Process lowering.
    fn record_view_method_call(&mut self, key: &(String, String), site: Span) {
        if let Some(id) = self
            .methods
            .get(key)
            .and_then(|method| self.resolved.declared(method.function.name.span))
            .filter(|id| self.declarations.impl_method(*id).is_some())
        {
            self.specialized_calls.insert(site, id);
        }
    }

    /// Check a method call's arguments against the declared signature.
    pub(super) fn check_collected_method_args(
        &mut self,
        owner: &str,
        owner_ty: &Ty,
        name: &str,
        span: Span,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        let key = (owner.to_string(), name.to_string());
        let Some(method) = self.methods.get(&key).copied() else {
            return;
        };
        let params = method.parameters();
        let count = params.clone().count();
        if args.len() != count {
            self.error(
                codes::TYPE_MISMATCH,
                span,
                format!(
                    "`{owner}::{name}` takes {} argument(s) but {} were given",
                    count,
                    args.len()
                ),
            );
            return;
        }
        self.check_generic_params(method.function, span, args, sym);
        // Another overload of this name that takes these arguments
        // (`regs.index(2)` beside `Index<Range, _>`'s `index`).
        if self.method_overloads.get(&key).is_some_and(|overloads| {
            overloads.len() > 1
                && overloads.iter().any(|overload| {
                    !overload.implementation.has_specialized_receiver()
                        && overload.parameters().count() == args.len()
                        && args
                            .iter()
                            .zip(overload.parameters())
                            .all(|(argument, parameter)| {
                                parameter.ty.as_ref().is_none_or(|declared| {
                                    let expected =
                                        self.ast_ty_for_method(declared, owner_ty, *overload);
                                    matches!(expected, Ty::Error)
                                        || self.assignable(&expected, argument, sym)
                                })
                            })
                })
        }) {
            return;
        }
        for (argument, parameter) in args.iter().zip(params) {
            let Some(declared) = &parameter.ty else {
                continue;
            };
            let expected = self.ast_ty_for_method(declared, owner_ty, method);
            if self.check_struct_literal_for_ty(&expected, argument, sym)
                || matches!(expected, Ty::Error)
                || self.assignable(&expected, argument, sym)
            {
                continue;
            }
            let actual = self.type_of(argument, sym);
            if matches!(actual, Ty::Error) {
                continue;
            }
            self.error_with_help(
                codes::TYPE_MISMATCH,
                expr_span(argument),
                format!(
                    "cannot pass {} to the {} parameter of `{owner}::{name}`",
                    self.ty_display(&actual),
                    self.ty_display(&expected)
                ),
                format!(
                    "wrap it in a conversion, e.g. `{}(...)`",
                    self.ty_display(&expected)
                ),
            );
        }
    }
}

impl Checker<'_> {
    /// A method of `recv` declared in a generic impl whose bound `recv`'s
    /// type argument does not satisfy: the parameter, the argument shown,
    /// and the bound shown.
    pub(super) fn unmet_method_bound(
        &self,
        recv: &Ty,
        method: &str,
    ) -> Option<(String, String, String)> {
        let Ty::Named(owner, Some(arguments)) = recv else {
            return None;
        };
        let head = self.method_head(recv)?;
        for im in self.declarations.implementations_for(*owner) {
            if im.trait_.is_some() || self.type_key(&im.target).as_deref() != Some(head.as_str()) {
                continue;
            }
            let declares = im
                .items
                .iter()
                .any(|item| matches!(item, ImplItem::Fn(f) if f.name.text == method));
            if !declares {
                continue;
            }
            let Some(target) = self.declarations.normalize_type(&im.target) else {
                continue;
            };
            let Type::Generic { args: written, .. } = target.as_ref() else {
                continue;
            };
            let Some(parameters) = self.declarations.layout_params(*owner) else {
                continue;
            };
            let Ok(written) = self.declarations.arguments(parameters, written) else {
                continue;
            };
            for (parameter, given) in arguments.iter() {
                let TypeArgument::Type(given) = given else {
                    continue;
                };
                let Some(Type::Path(path)) = written.type_argument(*parameter) else {
                    continue;
                };
                let Some(parameter) = self.resolved.resolved(path.span) else {
                    continue;
                };
                let Some(parameter) = im
                    .params
                    .params
                    .iter()
                    .find(|param| self.resolved.declared(param.name.span) == Some(parameter))
                else {
                    continue;
                };
                let Some(bound) = &parameter.bound else {
                    continue;
                };
                let Some(trait_id) = self.trait_type_id(bound) else {
                    continue;
                };
                if !given.contains_error() && !self.satisfies(given, trait_id) {
                    return Some((
                        parameter.name.text.clone(),
                        self.ty_display(given),
                        crate::syntax::pretty::type_str(bound),
                    ));
                }
            }
        }
        None
    }
}

//! Source-layout construction and flattened signal allocation.

use super::*;

impl<'a> Lowering<'a> {
    /// Add a signal for `name: ty`, flattening composites into scalar leaves: a
    /// struct into one signal per field (`s.valid`), an array into one per
    /// element (`a[0]`). Nested composites recurse. An integer vector
    /// (`unsigned<8>`) stays a single scalar signal.
    pub(super) fn add_typed_signal(
        &mut self,
        entity: &str,
        name: &str,
        ty: &ast::Type,
        env: &HashMap<String, i64>,
        declaration_span: crate::diag::Span,
    ) {
        // A generic entity's type parameters (`T -> unsigned<8>`) substitute first,
        // so a port/signal typed `T` becomes its concrete type here.
        let subst_ty;
        let ty = if self.cur_type_env.is_empty() {
            ty
        } else {
            subst_ty = subst_type_params(ty, &self.cur_type_env);
            &subst_ty
        };
        // Substitute aliases transitively without consuming an array dimension:
        // `[Bytes; 4]` is four `Bytes`, even when `Bytes` is unconstrained.
        let normalized = self.free_fns.normalize_type(ty);
        let ty = normalized.as_deref().unwrap_or(ty);
        // An unconstrained array (`[Char]`) has no length to flatten with.
        if let ast::Type::Indexed { index: None, .. } = ty {
            self.sink.emit(
                crate::diag::Diagnostic::error(format!(
                    "unconstrained array type for `{name}`: the range must be set here                      (e.g. an explicit length)"
                ))
                .with_code(crate::diag::codes::TYPE_MISMATCH)
                .at(declaration_span),
            );
            return;
        }
        let layout = self.source_layout(ty, env);
        self.add_layout_signal(entity, name, &layout, declaration_span);
    }

    /// Persist and flatten one already-resolved layout. This is now the sole
    /// recursive storage traversal; AST declarations are consulted only while
    /// constructing the root `SourceLayout` above.
    pub(super) fn add_layout_signal(
        &mut self,
        entity: &str,
        name: &str,
        layout: &SourceLayout,
        declaration_span: crate::diag::Span,
    ) {
        self.out
            .source_layouts
            .insert(format!("{entity}.{name}"), layout.clone());
        match &layout.kind {
            LayoutKind::Struct { owner, fields, .. } => {
                if let Some(owner) = owner {
                    self.local_struct.insert(name.to_string(), *owner);
                }
                self.local_struct_repr.insert(name.to_string());
                for field in fields {
                    self.add_layout_signal(
                        entity,
                        &format!("{name}.{}", field.name),
                        &field.layout,
                        declaration_span,
                    );
                }
            }
            LayoutKind::Array { range, element } => {
                let Some(range) = range else {
                    return;
                };
                let indices = loop_range(range.left, range.right);
                self.local_array.insert(name.to_string(), indices.clone());
                for index in indices {
                    self.add_layout_signal(
                        entity,
                        &format!("{name}[{index}]"),
                        element,
                        declaration_span,
                    );
                }
            }
            LayoutKind::Packed {
                width,
                field,
                family,
                owner,
                element_enum,
                element,
                element_owner,
                ..
            } => {
                self.add_signal(entity, name, *width, declaration_span);
                if let (Some(element), Some(&id)) = (element, self.locals.get(name)) {
                    (self.composite_elements).insert(id.0, ((**element).clone(), *field));
                    self.out.signals[id.0 as usize].init = self.composite_default(layout);
                }
                if let Some(owner) = owner {
                    self.local_numeric.insert(name.to_string(), (*owner, None));
                }
                if let Some(&id) = self.locals.get(name) {
                    if let Some(owner) = owner {
                        self.sig_type.insert(id.0, (*owner, None));
                    }
                    if let Some(element) = element_enum {
                        if *field == 1 {
                            self.out.array_element_enums.insert(id.0, element.clone());
                        } else if let Some(owner) = element_owner {
                            self.code_elements.insert(id.0, (*owner, *field));
                        }
                        self.out.signals[id.0 as usize].init = self.packed_default(layout);
                    }
                    // A newtype's own `impl Default` (`Score(42)` for
                    // `struct Score(unsigned<8>)`), as a testbench local of
                    // it starts at (#708).
                    if let Some(&default) = self.out.new_defaults.get(family) {
                        if *width <= 64 {
                            self.out.signals[id.0 as usize].init = vec![default];
                        }
                    }
                }
            }
            LayoutKind::Scalar {
                width,
                domain,
                nominal,
                owner,
                value_range,
            } => {
                self.add_signal(entity, name, *width, declaration_span);
                let Some(&id) = self.locals.get(name) else {
                    return;
                };
                if let Some(nominal) = nominal {
                    if let Some(owner) = owner {
                        self.local_numeric.insert(name.to_string(), (*owner, None));
                        self.sig_type.insert(id.0, (*owner, None));
                    }
                    if let Some(&default) = self.out.new_defaults.get(nominal) {
                        self.out.signals[id.0 as usize].init = vec![default];
                    }
                }
                let signal = &mut self.out.signals[id.0 as usize];
                signal.range = *value_range;
                match domain {
                    // A `natural` is an unsigned 64-bit word, as unflagged.
                    ScalarDomain::Bits | ScalarDomain::Natural => {}
                    ScalarDomain::Integer => signal.integer = true,
                    ScalarDomain::Real => signal.real = true,
                    ScalarDomain::Character => {
                        signal.char = true;
                        self.local_char.insert(name.to_string());
                    }
                    ScalarDomain::Enum(enum_name) => {
                        if let Some(owner) = owner {
                            self.local_enum.insert(name.to_string(), (*owner, None));
                            self.sig_type.insert(id.0, (*owner, None));
                        }
                        signal.enum_type = Some(enum_name.clone());
                        if let Some(&default) = self.out.new_defaults.get(enum_name) {
                            signal.init = vec![default];
                        }
                    }
                }
            }
            LayoutKind::Opaque { width, .. } => {
                self.add_signal(entity, name, width.unwrap_or(0), declaration_span);
            }
        }
    }

    /// The words of a packed array whose elements all have their default.
    pub(super) fn packed_default(&self, layout: &SourceLayout) -> Vec<u64> {
        let LayoutKind::Packed {
            width,
            field,
            element_enum: Some(element),
            ..
        } = &layout.kind
        else {
            return vec![0];
        };
        // An element of a plain array is its enum's code, one of a vector the
        // bit its encoding gives.
        let code = if layout.is_packed_array() {
            self.out.new_defaults.get(element).copied().unwrap_or(0)
        } else {
            u64::from(self.out.element_default_bit(element))
        };
        if code == 0 {
            return vec![0];
        }
        crate::ir::storage::joined(&vec![code; (width / field) as usize], *field)
    }

    /// The bits each element of the packed `signal` takes.
    pub(super) fn signal_field(&self, signal: SignalId) -> u32 {
        let composite = self.composite_elements.get(&signal.0);
        let field = composite.map(|(_, field)| *field);
        let field = field.or_else(|| self.code_elements.get(&signal.0).map(|(_, field)| *field));
        field.unwrap_or(1)
    }

    /// The output key of the enum of the elements of the packed `signal`.
    pub(super) fn signal_element(&self, signal: SignalId) -> Option<String> {
        match self.code_elements.get(&signal.0) {
            Some(&(element, _)) => self.free_fns.enum_id_key(element),
            None => self.out.array_element_enums.get(&signal.0).cloned(),
        }
    }

    /// Build the language-neutral recursive layout persisted on `Design`.
    /// Alias expansion, generic substitution, inherited fields, and concrete
    /// ranges happen here once; consumers must not need the source AST to
    /// recover them again.
    pub(super) fn source_layout(&self, ty: &ast::Type, env: &HashMap<String, i64>) -> SourceLayout {
        self.source_layout_at(ty, env, &mut HashSet::new())
    }

    /// Already-resolved nominal identity, without manufacturing a source type use.
    pub(super) fn named_source_layout(
        &self,
        ty: ImplOwner,
        span: crate::diag::Span,
    ) -> Option<SourceLayout> {
        if self.structure_of(ty).is_some() {
            return self.out.type_layouts.get(&ty.0).cloned();
        }
        let (owner, None) = ty else {
            return None;
        };
        let name = self.free_fns.enum_id_key(owner)?;
        Some(SourceLayout {
            span,
            kind: LayoutKind::Scalar {
                width: self.free_fns.enum_width(owner)?,
                domain: ScalarDomain::Enum(name.clone()),
                nominal: Some(name),
                owner: Some(owner),
                value_range: None,
            },
        })
    }

    /// The element layout of std's `Vec<T>` (lang `vec`) or `String` (lang
    /// `String`): a runtime-owned store, held as its handle (an unranged
    /// array) wherever it sits, a struct field included.
    fn runtime_store_element(
        &self,
        ty: &ast::Type,
        env: &HashMap<String, i64>,
        expanding: &mut HashSet<String>,
    ) -> Option<SourceLayout> {
        let is = |path: &ast::Path, role: &str| {
            self.resolved.resolved(path.span).is_some()
                && self.resolved.resolved(path.span) == self.resolved.lang(role)
        };
        match ty {
            ast::Type::Path(path) if is(path, "String") => Some(SourceLayout {
                span: path.span,
                kind: LayoutKind::Scalar {
                    width: 32,
                    domain: ScalarDomain::Character,
                    nominal: None,
                    owner: None,
                    value_range: None,
                },
            }),
            ast::Type::Generic { base, args, .. } if matches!(base.as_ref(), ast::Type::Path(path) if is(path, "vec")) =>
            {
                // `children: Vec<Tree>` inside a `Tree`: the handle breaks
                // the cycle, so the element is laid out once more in full,
                // its own `Vec<Tree>` elements opaque past that (#904).
                let element = args.first()?.as_type()?;
                let key = crate::syntax::pretty::type_str(&self.normalize_layout_type(&element));
                let reentry = format!("$handle:{key}");
                if expanding.contains(&key) && expanding.insert(reentry.clone()) {
                    expanding.remove(&key);
                    let layout = self.source_layout_at(&element, env, expanding);
                    expanding.insert(key);
                    expanding.remove(&reentry);
                    return Some(layout);
                }
                Some(self.source_layout_at(&element, env, expanding))
            }
            _ => None,
        }
    }

    /// The source layout for a type in `env`, recursing through fields and
    /// elements.
    pub(super) fn source_layout_at(
        &self,
        ty: &ast::Type,
        env: &HashMap<String, i64>,
        expanding: &mut HashSet<String>,
    ) -> SourceLayout {
        // `std::ffi::c_float` is a `real` by type; the layout keeps its name
        // so a C call can store it as a `float`.
        let c_float = crate::ir::CScalar::of(ty, self.resolved, |path| {
            self.alias_target(path).map(|(_, target)| target)
        }) == Some(crate::ir::CScalar::Float);
        let ty = self.normalize_layout_type(ty);
        let span = source_type_span(&ty);
        let rendered = crate::syntax::pretty::type_str(&ty);
        if let Some(element) = self.runtime_store_element(&ty, env, expanding) {
            return SourceLayout {
                span,
                kind: LayoutKind::Array {
                    range: None,
                    element: Box::new(element),
                },
            };
        }

        if let ast::Type::Tuple { elems, .. } = &ty {
            return SourceLayout {
                span,
                kind: LayoutKind::Struct {
                    name: rendered,
                    view: None,
                    owner: self.free_fns.impl_owner(&ty),
                    fields: elems
                        .iter()
                        .enumerate()
                        .map(|(index, ty)| LayoutField {
                            name: index.to_string(),
                            direction: None,
                            layout: self.source_layout_at(ty, env, expanding),
                        })
                        .collect(),
                    overlay: false,
                },
            };
        }

        if let Some(fields) = self.struct_fields(&ty).filter(|fields| !fields.is_empty()) {
            let recursion_key = rendered.clone();
            if !expanding.insert(recursion_key.clone()) {
                return SourceLayout {
                    span,
                    kind: LayoutKind::Opaque {
                        name: rendered,
                        width: None,
                    },
                };
            }
            let (name, view) = match &ty {
                ast::Type::View { target, .. } => (
                    self.free_fns
                        .type_head_key(target)
                        .unwrap_or_else(|| "<anonymous>".to_string()),
                    self.view_of(&ty),
                ),
                ast::Type::Generic { base, .. } => (
                    self.free_fns
                        .type_head_key(base)
                        .unwrap_or_else(|| "<anonymous>".to_string()),
                    None,
                ),
                _ => (
                    self.free_fns
                        .type_head_key(&ty)
                        .unwrap_or_else(|| "<anonymous>".to_string()),
                    None,
                ),
            };
            let selected_view = self
                .free_fns
                .declarations()
                .applied_view(&ty)
                .map(|(_, view)| view);
            let fields = fields
                .into_iter()
                .map(|(name, ty)| {
                    let direction = selected_view
                        .and_then(|view| view.fields.iter().find(|field| field.name.text == name))
                        .map(|field| match field.dir {
                            ast::Direction::In => LayoutDirection::In,
                            ast::Direction::Out => LayoutDirection::Out,
                            ast::Direction::Inout => LayoutDirection::InOut,
                        });
                    LayoutField {
                        name,
                        direction,
                        layout: self.source_layout_at(&ty, env, expanding),
                    }
                })
                .collect::<Vec<_>>();
            expanding.remove(&recursion_key);
            let overlay = self.free_fns.is_sum_overlay(&fields);
            return SourceLayout {
                span,
                kind: LayoutKind::Struct {
                    name,
                    view,
                    owner: self.free_fns.impl_owner(&ty),
                    fields,
                    overlay,
                },
            };
        }

        // An unconstrained ordinary array still has an array shape even though
        // its concrete range comes from a declaration use or initializer.
        // `array_of` intentionally handles only `index: Some(_)`; falling
        // through here used to turn `string = Char[]` into a zero-width Char
        // scalar and discarded the very dimension later stages must constrain.
        if let ast::Type::Indexed {
            base, index: None, ..
        } = &ty
        {
            let base_is_family =
                matches!(base.as_ref(), ast::Type::Path(_)) && self.family_of_type(base).is_some();
            if !base_is_family {
                return SourceLayout {
                    span,
                    kind: LayoutKind::Array {
                        range: None,
                        element: Box::new(self.source_layout_at(base, env, expanding)),
                    },
                };
            }
        }

        if let Some((element, indices)) = array_of(&ty, env, &self.array_families, &self.free_fns) {
            let range = indices
                .first()
                .copied()
                .zip(indices.last().copied())
                .map(|(left, right)| LayoutRange { left, right });
            let element = self.source_layout_at(element, env, expanding);
            let holds = crate::ir::storage::codes_held(&self.out.logic_encodings);
            return SourceLayout::array(span, range, element, &holds);
        }

        if let Some((owner, family)) = self
            .packed_family(&ty, env)
            .and_then(|owner| Some((owner, self.free_fns.nominal_type_key(owner)?)))
        {
            let range = self.layout_range(&ty, env);
            let width = range
                .and_then(|range| range.len())
                .and_then(|width| u32::try_from(width).ok())
                .unwrap_or_else(|| type_width(&ty, env, &self.free_fns));
            return SourceLayout {
                span,
                kind: LayoutKind::Packed {
                    width,
                    field: 1,
                    element: None,
                    range,
                    element_enum: self.family_element_enum(owner),
                    element_owner: self.free_fns.family_element_enum(owner),
                    family,
                    owner: Some(owner),
                    signed: self.family_signed(owner),
                },
            };
        }

        if let Some((width, owner, enum_name)) = self
            .enum_representation_owner(&ty)
            .and_then(|(width, owner)| Some((width, owner, self.free_fns.enum_id_key(owner)?)))
        {
            return SourceLayout {
                span,
                kind: LayoutKind::Scalar {
                    width,
                    domain: ScalarDomain::Enum(enum_name.clone()),
                    nominal: Some(enum_name),
                    owner: Some(owner),
                    value_range: None,
                },
            };
        }

        if let Some((width, real, value_range)) = self.ranged_numeric(&ty) {
            return SourceLayout {
                span,
                kind: LayoutKind::Scalar {
                    width,
                    domain: if real {
                        ScalarDomain::Real
                    } else {
                        ScalarDomain::Integer
                    },
                    nominal: None,
                    owner: None,
                    value_range,
                },
            };
        }

        let width = type_width(&ty, env, &self.free_fns);
        let head = self.free_fns.type_head_key(&ty);
        let head_id = self.free_fns.type_head_id(&ty);
        // A kernel scalar carries no nominal name or owner: the builtin the
        // head resolves to, never a user type spelled like one.
        let derives = |kernel: &str| {
            head_id.is_some_and(|id| struct_derives_kernel(id, kernel, &self.free_fns))
        };
        let nominal = !head_id
            .is_some_and(|id| self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Builtin));
        let domain = match head {
            Some(_) if derives("real") => Some(ScalarDomain::Real),
            Some(_) if derives("integer") => Some(ScalarDomain::Integer),
            Some(_) if derives("natural") => Some(ScalarDomain::Natural),
            Some(_) if derives("Char") => Some(ScalarDomain::Character),
            Some(_) if width != 0 => Some(ScalarDomain::Bits),
            _ => None,
        };
        match domain {
            Some(domain) => SourceLayout {
                span,
                kind: LayoutKind::Scalar {
                    width,
                    domain,
                    owner: nominal.then(|| self.free_fns.type_head_id(&ty)).flatten(),
                    nominal: if c_float {
                        Some(crate::ir::C_FLOAT_NOMINAL.to_string())
                    } else {
                        head.filter(|_| nominal)
                    },
                    value_range: None,
                },
            },
            None => SourceLayout {
                span,
                kind: LayoutKind::Opaque {
                    name: rendered,
                    width: (width != 0).then_some(width),
                },
            },
        }
    }

    /// Apply the same concrete alias/type-parameter rules signal lowering uses
    /// before building layout metadata for nested fields.
    pub(super) fn normalize_layout_type(&self, ty: &ast::Type) -> ast::Type {
        let substituted = if self.cur_type_env.is_empty() {
            ty.clone()
        } else {
            subst_type_params(ty, &self.cur_type_env)
        };
        if let Some(normalized) = self.free_fns.normalize_type(&substituted) {
            if !std::ptr::eq(normalized.as_ref(), &substituted) {
                return normalized.into_owned();
            }
        }
        match &substituted {
            ast::Type::Path(_) => self.resolve_alias(&substituted).clone(),
            _ => substituted,
        }
    }

    /// The vector family a type packs into, or `None` when it is not packed.
    pub(super) fn packed_family(
        &self,
        ty: &ast::Type,
        env: &HashMap<String, i64>,
    ) -> Option<DefId> {
        match ty {
            ast::Type::Indexed {
                base, vector: true, ..
            } => self.family_of_type(base),
            // `Fixed<8, 4>` of `struct Fixed<W, F>(sfixed<W, F>)` too (#973).
            ast::Type::Path(_) | ast::Type::Generic { .. } => {
                let family = self.family_of_type(ty)?;
                self.layout_range(ty, env)
                    .and_then(|range| range.len())
                    .is_some_and(|length| length > 0)
                    .then_some(family)
            }
            _ => None,
        }
    }

    /// Written labels through the same checked nominal/alias representation.
    pub(super) fn layout_range(
        &self,
        ty: &ast::Type,
        env: &HashMap<String, i64>,
    ) -> Option<LayoutRange> {
        let representation = self.free_fns.declarations().array_representation(ty)?;
        if type_width(&representation, env, &self.free_fns) == 0 {
            return None;
        }
        let (left, right) = self.declared_range(&representation, env)?;
        Some(LayoutRange { left, right })
    }

    /// The array family an operand type is, by its declaration.
    pub(super) fn family_of(&self, ty: ImplOwner) -> Option<DefId> {
        (ty.1.is_none() && self.array_families.contains(&ty.0)).then_some(ty.0)
    }

    /// The array family a type expression's head names, by its declaration.
    pub(super) fn family_of_type(&self, ty: &ast::Type) -> Option<DefId> {
        self.free_fns
            .type_head_id(ty)
            .filter(|owner| self.array_families.contains(owner))
    }

    /// The array family a path names, by its declaration.
    pub(super) fn family_of_path(&self, path: &ast::Path) -> Option<DefId> {
        self.family_of_type(&ast::Type::Path(path.clone()))
    }

    /// The array family a callee path names (`unsigned(x)`), if any.
    pub(super) fn family_of_expr(&self, e: &ast::Expr) -> Option<DefId> {
        match e {
            ast::Expr::Path(path) => self.family_of_path(path),
            _ => None,
        }
    }

    /// The element enum of an array family, so companions can render variants.
    pub(super) fn family_element_enum(&self, family: DefId) -> Option<String> {
        self.free_fns
            .enum_id_key(self.free_fns.family_element_enum(family)?)
    }

    /// A family's packed layout at `len` elements labelled down to `low`.
    pub(super) fn family_packed_kind(
        &self,
        family: DefId,
        len: u32,
        low: i64,
    ) -> Option<LayoutKind> {
        Some(LayoutKind::Packed {
            width: len,
            field: 1,
            family: self.free_fns.nominal_type_key(family)?,
            owner: Some(family),
            signed: self.family_signed(family),
            range: Some(LayoutRange {
                left: low + i64::from(len) - 1,
                right: low,
            }),
            element_enum: self.family_element_enum(family),
            element: None,
            element_owner: self.free_fns.family_element_enum(family),
        })
    }

    /// Whether a family is two's complement, by its lang role.
    pub(super) fn family_signed(&self, family: DefId) -> bool {
        crate::types::is_signed_word(self.free_fns.resolved(), family)
    }

    /// Whether an operand type is an array family.
    pub(super) fn is_family(&self, ty: ImplOwner) -> bool {
        self.family_of(ty).is_some()
    }

    /// The element enum of the array family an operand type is: the type of
    /// one of its bits.
    pub(super) fn family_element(&self, ty: ImplOwner) -> Option<ImplOwner> {
        Some((
            self.free_fns.family_element_enum(self.family_of(ty)?)?,
            None,
        ))
    }

    /// A kernel builtin as an operand type (`integer`, `real`, `Char`).
    pub(super) fn kernel(&self, name: &str) -> Option<ImplOwner> {
        Some((self.resolved.builtin(name)?, None))
    }

    /// Whether an operand type is the kernel builtin `name`, by identity: a
    /// user type spelled like it is not.
    pub(super) fn is_kernel(&self, ty: Option<ImplOwner>, name: &str) -> bool {
        ty.is_some() && ty == self.kernel(name)
    }

    /// Whether an operand type is one of the kernel builtins.
    pub(super) fn is_any_kernel(&self, ty: Option<ImplOwner>) -> bool {
        ty.is_some_and(|(id, _)| {
            self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Builtin)
        })
    }

    /// The struct declaration an operand type names (not through a view).
    pub(super) fn structure_of(&self, ty: ImplOwner) -> Option<&'a ast::StructDecl> {
        match ty {
            (id, None) => self.free_fns.declarations().structure(id),
            _ => None,
        }
    }

    /// The operand type a checked type is: its declaration, or a kernel
    /// builtin. An anonymous array has none.
    pub(super) fn checked_type(&self, ty: &crate::types::Ty) -> Option<ImplOwner> {
        use crate::types::Ty;
        match ty {
            Ty::Integer => self.kernel("integer"),
            Ty::Natural => self.kernel("natural"),
            Ty::Real => self.kernel("real"),
            Ty::Char => self.kernel("Char"),
            Ty::Named(definition, ..) => Some(self.free_fns.impl_owner_of(*definition)),
            Ty::Array {
                family: Some(family),
                ..
            } => Some((*family, None)),
            _ => None,
        }
    }

    /// Whether an operand type is an enum with known members.
    pub(super) fn is_enum(&self, ty: ImplOwner) -> bool {
        ty.1.is_none() && self.free_fns.enum_members(ty.0).is_some()
    }

    /// An operand type's lowering key: output only (layout and waveform
    /// names, diagnostics), never read back to select.
    pub(super) fn type_key(&self, ty: ImplOwner) -> String {
        self.free_fns
            .owner_key(ty)
            .unwrap_or_else(|| "<anonymous>".to_owned())
    }

    /// The storage width of a value-range-constrained numeric type
    /// (`integer<left..right>` / `real<left..right>`), if `ty` is one. Returns
    /// `(width, is_real, declared bounds)`.
    pub(super) fn ranged_numeric(&self, ty: &ast::Type) -> Option<NumericRangeInfo> {
        let ast::Type::Generic { base, args, .. } = ty else {
            return None;
        };
        let ast::Type::Path(p) = base.as_ref() else {
            return None;
        };
        // The kernel the head resolves to, never its spelling.
        let kernel = self.free_fns.type_path_id(p)?;
        let real = self.resolved.builtin("real") == Some(kernel);
        if !real && self.resolved.builtin("integer") != Some(kernel) {
            return None;
        }
        let [ast::GenericArg::Positional(arg)] = args.as_slice() else {
            return None;
        };
        if real {
            return Some((64, true, None)); // range is a constraint, storage is f64
        }
        let EvaluatedIndex::Range(a, b) = self.eval_index(arg, &self.cur_env)? else {
            return None;
        };
        let (lo, hi) = (a.min(b), a.max(b));
        // Smallest width whose (signed, when lo < 0) domain covers [lo, hi].
        for w in 1..=64u32 {
            let fits = if lo < 0 {
                let half = 1i128 << (w - 1);
                (lo as i128) >= -half && (hi as i128) < half
            } else {
                (hi as i128) < (1i128 << w.min(63)) || w >= 64
            };
            if fits {
                return Some((w, false, Some((lo, hi))));
            }
        }
        Some((64, false, None))
    }

    /// The bit width of `ty` if it names a known enum or a fieldless nominal
    /// type whose representation ultimately derives from one, with the enum.
    pub(super) fn enum_representation_owner(&self, ty: &ast::Type) -> Option<(u32, DefId)> {
        let ast::Type::Path(_) = ty else {
            return None;
        };
        let declarations = self.free_fns.declarations();
        let mut current = declarations.normalize_type(ty)?;
        let mut seen = HashSet::new();
        loop {
            let (head, args) = match current.as_ref() {
                ast::Type::Path(_) => (current.as_ref(), &[][..]),
                ast::Type::Generic { base, args, .. } => (base.as_ref(), args.as_slice()),
                // An array newtype is not its element enum wearing another name.
                _ => return None,
            };
            let owner = declarations.scalar_type_id(head)?;
            if !seen.insert(owner) {
                return None;
            }
            if let Some(width) = self.free_fns.enum_width(owner) {
                return Some((width, owner));
            }
            let declaration = declarations.structure(owner)?;
            if !declaration.fields.is_empty() {
                return None;
            }
            let base = declaration.base.as_ref()?;
            let arguments = declarations.arguments(&declaration.params, args).ok()?;
            current = declarations.instantiate_type(&arguments, base)?;
        }
    }

    /// The `(field name, field type)` list if `ty` names a known struct —
    /// resolving generic applications (`Pair<unsigned<8>>`) and bus-mode views
    /// (`Stream::Source`, `Stream<unsigned<8>>::Source`, spec 3.19).
    /// Normalize an instance's connection args into `(port, value)` pairs:
    /// positional args (`Inv { a, b }`) bind by the sub-entity's port order,
    /// explicit args (`.clk = clk`) bind by name. Every arg carries a value, so
    /// downstream sites don't special-case the connection shape.
    pub(super) fn norm_conns(
        &self,
        conns: &[ast::ConnectArg],
        entity_id: DefId,
    ) -> Vec<(String, ast::Expr)> {
        let order: Vec<String> = self
            .free_fns
            .entity(entity_id)
            .map(|d| d.ports.iter().map(|p| p.name.text.clone()).collect())
            .unwrap_or_default();
        conns
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let port = match &c.field {
                    Some(f) => f.text.clone(),
                    None => order.get(i).cloned()?,
                };
                // The connected value is read against the *port's* declared
                // type, so a positional literal on a struct port
                // (`.p = { 7, 8 }`) is a struct literal, not the concat it
                // lexes as. It connected nothing and the child read zeros.
                let port_ty = self
                    .free_fns
                    .entity(entity_id)
                    .and_then(|d| d.ports.iter().find(|p| p.name.text == port))
                    .map(|p| p.ty.clone());
                let value = self.as_struct_literal(port_ty.as_ref(), &c.value.clone()?);
                Some((port, value))
            })
            .collect()
    }

    /// The declared fields of a struct type, or `None` when it is not one.
    pub(super) fn struct_fields(&self, ty: &ast::Type) -> Option<Vec<(String, ast::Type)>> {
        // Declaration-layout anchors identify a terminal struct without a reference span.
        let normalized = match ty {
            ast::Type::Path(path) if self.free_fns.struct_path_id(path).is_some() => {
                std::borrow::Cow::Borrowed(ty)
            }
            _ => self.free_fns.normalize_type(ty)?,
        };
        match normalized.as_ref() {
            // A generic application: substitute the type parameters into the
            // base struct's field types.
            ast::Type::Generic { base, args, .. } => {
                let owner = self.free_fns.struct_type_id(base)?;
                let s = self.free_fns.declarations().structure(owner)?;
                let mut subst: HashMap<String, ast::Type> = HashMap::new();
                // Value parameters (`D: integer`) size fields (`unsigned<D>`):
                // substitute the argument expression, which the field's layout
                // then evaluates in the use site's environment.
                let mut values: HashMap<String, ast::Expr> = HashMap::new();
                for (index, arg) in args.iter().enumerate() {
                    let declared = match arg {
                        ast::GenericArg::Named { name, .. }
                        | ast::GenericArg::NamedType { name, .. } => {
                            s.params.params.iter().find(|p| p.name.text == name.text)
                        }
                        _ => s.params.params.get(index),
                    };
                    if let (
                        Some(parameter),
                        ast::GenericArg::Positional(value) | ast::GenericArg::Named { value, .. },
                    ) = (declared, arg)
                    {
                        if parameter.is_value() {
                            values.insert(parameter.name.text.clone(), value.clone());
                            continue;
                        }
                    }
                    let Some(ty) = (match arg {
                        ast::GenericArg::Positional(e) => expr_to_type(e),
                        ast::GenericArg::PositionalType(ty) => Some(ty.clone()),
                        ast::GenericArg::Named { value, .. } => expr_to_type(value),
                        ast::GenericArg::NamedType { ty, .. } => Some(ty.clone()),
                    }) else {
                        continue;
                    };
                    let parameter = match arg {
                        ast::GenericArg::Named { name, .. }
                        | ast::GenericArg::NamedType { name, .. } => name.text.clone(),
                        _ => s
                            .params
                            .params
                            .get(index)
                            .map(|parameter| parameter.name.text.clone())
                            .unwrap_or_default(),
                    };
                    if !parameter.is_empty() {
                        subst.insert(parameter, ty);
                    }
                }
                let fields = self.raw_struct_fields_of(owner)?;
                Some(
                    fields
                        .into_iter()
                        .map(|(n, ft)| {
                            (
                                n,
                                subst_type_values(&subst_type_params(&ft, &subst), &values),
                            )
                        })
                        .collect(),
                )
            }
            // An applied view reuses the backing struct's representation.
            ast::Type::View { target, .. } => self.struct_fields(target),
            ast::Type::Path(p) => self
                .free_fns
                .struct_path_id(p)
                .and_then(|owner| self.raw_struct_fields_of(owner)),
            _ => None,
        }
    }

    /// The base-first field list of a struct named directly (no generics/mode).
    /// Every leaf of a struct as a dotted path (`a.x`, `a.y`, `z`), descending
    /// through fields that are themselves structs. Composition makes a struct
    /// value a tree while the signal table holds only its leaves, so anything
    /// copying a whole struct value has to work in these terms.
    pub(super) fn struct_leaf_names(&self, owner: DefId) -> Vec<String> {
        self.struct_leaf_names_at(owner, &mut HashSet::new())
    }

    /// The flattened leaf names of a struct, guarding against a recursive type.
    pub(super) fn struct_leaf_names_at(
        &self,
        owner: DefId,
        seen: &mut HashSet<DefId>,
    ) -> Vec<String> {
        if !seen.insert(owner) {
            return Vec::new();
        }
        let Some(fields) = self.raw_struct_fields_of(owner) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (f, ty) in fields {
            let nested = self
                .free_fns
                .struct_type_id(&ty)
                .map(|nested| self.struct_leaf_names_at(nested, seen))
                .unwrap_or_default();
            if nested.is_empty() {
                out.push(f);
            } else {
                out.extend(nested.into_iter().map(|n| format!("{f}.{n}")));
            }
        }
        seen.remove(&owner);
        out
    }

    /// The struct's own declared fields, before derivation bases are merged in.
    /// The base-first field list of a struct declaration.
    pub(super) fn raw_struct_fields_of(&self, owner: DefId) -> Option<Vec<(String, ast::Type)>> {
        let s = self.free_fns.declarations().structure(owner)?;
        // Derived struct: inherited base fields come first (spec: derivation).
        // A cyclic derivation is reported by resolve, but lowering still runs
        // (best-effort) — and `struct_fields` calls straight back here, so
        // without this guard the pair recursed until the stack overflowed and
        // the process aborted.
        let mut fields = match &s.base {
            Some(_) if !self.expanding_structs.borrow_mut().insert(owner) => Vec::new(),
            Some(b) => {
                let inherited = self.struct_fields(b).unwrap_or_default();
                self.expanding_structs.borrow_mut().remove(&owner);
                inherited
            }
            None => Vec::new(),
        };
        fields.extend(s.fields.iter().map(|f| (f.name.text.clone(), f.ty.clone())));
        Some(fields)
    }

    /// The view applied to a type, if any.
    pub(super) fn view_of(&self, ty: &ast::Type) -> Option<String> {
        let declarations = self.free_fns.declarations();
        let (_, view) = declarations.applied_view(ty)?;
        let backing = declarations.structure(declarations.view_target_id(&view.target)?)?;
        Some(format!(
            "{}@{}",
            self.free_fns.view_decl_key(&view.name),
            self.free_fns.struct_decl_key(&backing.name)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowering_struct_queries_borrow_original_contracts_and_kernel_aliases() {
        let sources = [
            "module left;
             pub type Kernel = real;
             pub struct Measure(Kernel);
             pub struct Count(integer);
             pub struct Label(Char);
             #[vector] pub struct Samples([real; 2]);
             pub struct Pair { pub count: integer }
             pub struct Derived(Pair);",
            "module right;
             pub struct Measure(integer);
             pub struct Pair { pub count: real }
             pub struct Derived(Pair);",
        ];
        for reversed in [false, true] {
            let mut sink = DiagnosticSink::new();
            let mut modules: Vec<_> = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(
                        crate::diag::FileId(index as u32),
                        source,
                        &mut sink,
                    )
                })
                .collect();
            if reversed {
                modules.reverse();
            }
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let mut lowering = Lowering::new(&mut sink, &resolved);
            lowering.collect(&modules);
            assert!(lowering.free_fns.structure_by_key("Measure").is_none());
            assert!(lowering
                .free_fns
                .structure_by_key("unrelated::Measure")
                .is_none());
            for declaration in modules
                .iter()
                .flat_map(|module| &module.items)
                .filter_map(|item| match item {
                    ast::Item::Struct(declaration) => Some(declaration),
                    _ => None,
                })
            {
                let key = lowering.free_fns.struct_decl_key(&declaration.name);
                let borrowed = lowering.free_fns.structure_by_key(&key).unwrap();
                assert!(std::ptr::eq(borrowed, declaration), "{key}");
            }
            // The struct a key names, as its declaration.
            let id = |key: &str| {
                resolved
                    .declared(lowering.free_fns.structure_by_key(key).unwrap().name.span)
                    .unwrap()
            };
            for (name, kernel, expected) in [
                ("left::Measure", "real", true),
                ("left::Measure", "integer", false),
                ("right::Measure", "integer", true),
                ("right::Measure", "real", false),
                ("Count", "integer", true),
                ("Label", "Char", true),
                ("Samples", "real", false),
                ("right::Pair", "real", false),
            ] {
                assert_eq!(
                    struct_derives_kernel(id(name), kernel, &lowering.free_fns),
                    expected,
                    "{name}: {kernel}"
                );
            }
            assert_eq!(lowering.struct_field_names(id("left::Derived")), ["count"]);
            assert_eq!(lowering.struct_field_names(id("right::Derived")), ["count"]);
        }
    }

    #[test]
    fn borrowed_struct_kernel_cycles_do_not_hide_healthy_declarations() {
        let mut sink = DiagnosticSink::new();
        let mut modules = [crate::syntax::parse_module(
            crate::diag::FileId(0),
            "module cyclic; struct Left(Right); struct Right(Left); struct Healthy(real);",
            &mut sink,
        )];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(
            sink.has_errors(),
            "resolution must still report cyclic bases"
        );
        let mut lowering = Lowering::new(&mut sink, &resolved);
        lowering.collect(&modules);
        let id = |key: &str| {
            resolved
                .declared(lowering.free_fns.structure_by_key(key).unwrap().name.span)
                .unwrap()
        };
        for _ in 0..2 {
            assert!(!struct_derives_kernel(
                id("Left"),
                "real",
                &lowering.free_fns
            ));
            assert!(!struct_derives_kernel(
                id("Right"),
                "real",
                &lowering.free_fns
            ));
            assert!(struct_derives_kernel(
                id("Healthy"),
                "real",
                &lowering.free_fns
            ));
            assert!(lowering.free_fns.structure_by_key("missing").is_none());
        }
    }

    #[test]
    fn enum_layout_contracts_keep_original_owners_widths_and_scalar_bases() {
        let sources = [
            "module left;
             pub enum Cell { First = 3, Last = 9 }
             pub type Alias = Cell;
             pub enum Derived(Alias);
             pub enum Wide { Low = 1, High = 0x8000000000000000 }
             pub struct Scalar(Alias);
             #[vector] pub struct Array([Cell; 8]);
             pub struct Identity<T>(T);
             pub struct Repeated<T>([T]);
             type Applied = Identity<Alias>;
             type AppliedArray = Repeated<Cell>;
             fn shapes(scalar: Scalar, array: Array, applied: Applied, repeated: AppliedArray) {}",
            "module right; pub enum Cell { First = 17, Last = 31 }",
        ];
        for reversed in [false, true] {
            let mut sink = DiagnosticSink::new();
            let mut modules: Vec<_> = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(
                        crate::diag::FileId(index as u32),
                        source,
                        &mut sink,
                    )
                })
                .collect();
            if reversed {
                modules.reverse();
            }
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let declarations =
                crate::resolve::declarations::DeclarationIndex::collect(&resolved, &modules);
            let values = std::sync::Arc::new(crate::types::enum_values::EnumValues::collect(
                &declarations,
            ));
            let mut lowering = Lowering::new(&mut sink, &resolved);
            lowering.free_fns.set_enum_values(values);
            lowering.collect(&modules);
            assert!(lowering.free_fns.enum_key_id("Cell").is_none());
            assert!(lowering.free_fns.enum_key_id("unrelated::Cell").is_none());
            for (owner, declaration) in declarations.enumerations() {
                let key = lowering.free_fns.enum_id_key(owner).unwrap();
                assert_eq!(lowering.free_fns.enum_key_id(&key), Some(owner));
                let expected = match key.as_str() {
                    // By the count of variants, not by their numbers.
                    "left::Cell" | "Derived" | "right::Cell" | "Wide" => 1,
                    _ => panic!("unexpected enum {key}"),
                };
                assert_eq!(lowering.free_fns.enum_width(owner), Some(expected));
                assert_eq!(
                    lowering
                        .named_source_layout((owner, None), declaration.span)
                        .unwrap()
                        .packed_width(),
                    Some(expected)
                );
            }
            let id = |key: &str| lowering.free_fns.enum_key_id(key).unwrap();
            assert!(lowering.enum_ancestor(id("left::Cell"), id("Derived")));
            assert!(!lowering.enum_ancestor(id("right::Cell"), id("Derived")));
            assert!(!lowering.enum_ancestor(id("left::Cell"), id("left::Cell")));
            let function = modules
                .iter()
                .flat_map(|module| &module.items)
                .find_map(|item| match item {
                    ast::Item::Fn(function) => Some(function),
                    _ => None,
                })
                .unwrap();
            assert_eq!(
                lowering
                    .enum_representation_owner(function.params[0].ty.as_ref().unwrap())
                    .map(|(width, owner)| (width, lowering.free_fns.enum_id_key(owner).unwrap())),
                Some((1, "left::Cell".to_string()))
            );
            assert!(lowering
                .enum_representation_owner(function.params[1].ty.as_ref().unwrap())
                .is_none());
            assert_eq!(
                lowering
                    .enum_representation_owner(function.params[2].ty.as_ref().unwrap())
                    .map(|(width, owner)| (width, lowering.free_fns.enum_id_key(owner).unwrap())),
                Some((1, "left::Cell".to_string()))
            );
            assert!(lowering
                .enum_representation_owner(function.params[3].ty.as_ref().unwrap())
                .is_none());
            let array = resolved
                .declared(
                    lowering
                        .free_fns
                        .structure_by_key("Array")
                        .unwrap()
                        .name
                        .span,
                )
                .unwrap();
            assert_eq!(
                lowering.family_element_enum(array).as_deref(),
                Some("left::Cell")
            );
            // Semantic queries do not depend on the serialized output cache.
            assert!(lowering.out.enum_bases.is_empty());
        }
    }

    #[test]
    fn enum_layout_cycles_and_missing_facts_do_not_invent_widths() {
        let mut sink = DiagnosticSink::new();
        let mut modules = [crate::syntax::parse_module(
            crate::diag::FileId(0),
            "module cyclic;
             enum Left(Right);
             enum Right(Left);
             enum Invalid(integer);
             type InvalidBase = integer;
             enum InvalidAlias(InvalidBase);
             enum InvalidArray(Healthy[12]);
             enum InvalidChild(InvalidAlias);
             enum Healthy { Value = 11 }",
            &mut sink,
        )];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let declarations =
            crate::resolve::declarations::DeclarationIndex::collect(&resolved, &modules);
        let values = std::sync::Arc::new(crate::types::enum_values::EnumValues::collect(
            &declarations,
        ));
        let mut lowering = Lowering::new(&mut sink, &resolved);
        lowering.collect(&modules);
        let healthy = lowering.free_fns.enum_key_id("Healthy").unwrap();
        assert!(lowering.free_fns.enum_width(healthy).is_none());
        for name in ["Invalid", "InvalidAlias", "InvalidArray", "InvalidChild"] {
            let owner = lowering.free_fns.enum_key_id(name).unwrap();
            assert_eq!(lowering.free_fns.enum_width(owner), None, "{name}");
        }
        lowering.free_fns.set_enum_values(values);
        for _ in 0..2 {
            for name in ["Invalid", "InvalidAlias", "InvalidArray", "InvalidChild"] {
                let owner = lowering.free_fns.enum_key_id(name).unwrap();
                assert_eq!(lowering.free_fns.enum_width(owner), None, "{name}");
            }
            assert!(
                !lowering.enum_ancestor(healthy, lowering.free_fns.enum_key_id("Left").unwrap())
            );
            assert!(lowering
                .free_fns
                .enum_width(lowering.free_fns.enum_key_id("Left").unwrap())
                .is_none());
            assert!(lowering
                .free_fns
                .enum_width(lowering.free_fns.enum_key_id("Right").unwrap())
                .is_none());
            assert_eq!(lowering.free_fns.enum_width(healthy), Some(1));
        }
    }

    #[test]
    fn derivation_expansion_tracks_original_owners_and_restores_active_scopes() {
        let sources = [
            "module left;
             pub struct Base { pub integer_field: integer }
             pub struct Node(Base);",
            "module right;
             pub struct Base { pub real_field: real }
             pub struct Node(Base);",
        ];
        for reverse in [false, true] {
            let mut sink = DiagnosticSink::default();
            let mut modules: Vec<_> = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(
                        crate::diag::FileId(index as u32),
                        source,
                        &mut sink,
                    )
                })
                .collect();
            if reverse {
                modules.reverse();
            }
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let mut lowering = Lowering::new(&mut sink, &resolved);
            lowering.collect(&modules);
            let nodes: Vec<_> = modules
                .iter()
                .flat_map(|module| &module.items)
                .filter_map(|item| match item {
                    ast::Item::Struct(declaration) if declaration.name.text == "Node" => {
                        Some(declaration)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(nodes.len(), 2);
            let active = resolved.declared(nodes[0].name.span).unwrap();
            let other = resolved.declared(nodes[1].name.span).unwrap();
            assert_ne!(active, other);
            lowering.expanding_structs.borrow_mut().insert(active);

            let active_fields = lowering.raw_struct_fields_of(active).unwrap();
            assert!(active_fields.is_empty(), "skip only the active base chain");
            let other_fields = lowering.raw_struct_fields_of(other).unwrap();
            assert_eq!(other_fields.len(), 1, "the other Node keeps its own base");
            let base_name = if reverse {
                "integer_field"
            } else {
                "real_field"
            };
            assert_eq!(other_fields[0].0, base_name);
            assert_eq!(lowering.expanding_structs.borrow().len(), 1);
            assert!(lowering.expanding_structs.borrow_mut().remove(&active));

            let fields = lowering.raw_struct_fields_of(active).unwrap();
            assert_eq!(fields.len(), 1, "a completed expansion is not still active");
            assert_eq!(
                fields[0].0,
                if reverse {
                    "real_field"
                } else {
                    "integer_field"
                }
            );
            assert!(lowering.expanding_structs.borrow().is_empty());
        }
    }

    #[test]
    fn cyclic_derivation_field_recovery_terminates_without_leaking_active_owners() {
        let mut sink = DiagnosticSink::default();
        let module = crate::syntax::parse_module(
            crate::diag::FileId(0),
            "module cyclic;
             struct Left(Right);
             struct Right(Left);
             struct Healthy { pub value: integer }",
            &mut sink,
        );
        let mut modules = [module];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(sink.has_errors(), "resolution must still reject the cycle");
        let mut lowering = Lowering::new(&mut sink, &resolved);
        lowering.collect(&modules);
        for declaration in modules[0].items.iter().filter_map(|item| match item {
            ast::Item::Struct(declaration) => Some(declaration),
            _ => None,
        }) {
            let owner = resolved.declared(declaration.name.span).unwrap();
            let fields = lowering.raw_struct_fields_of(owner).unwrap();
            if declaration.name.text == "Healthy" {
                assert_eq!(fields.len(), 1);
                assert_eq!(fields[0].0, "value");
            } else {
                assert!(fields.is_empty(), "a cyclic newtype has no record fields");
            }
            assert!(lowering.expanding_structs.borrow().is_empty());
        }
    }
}

//! Owned constant data; source contracts remain borrowed from the shared index.

use super::wide::MAX_BITS;
use super::*;
use crate::syntax::ast::{type_span, ConnectArg};

impl<'a> Interpreter<'a> {
    pub(super) fn instantiated_type<'t>(&self, ty: &'t Type) -> Option<std::borrow::Cow<'t, Type>>
    where
        'a: 't,
    {
        match self.locals.last().and_then(|frame| frame.applied.as_ref()) {
            Some(applied) => self.environment.source()?.instantiated_type(applied, ty),
            None => Some(std::borrow::Cow::Borrowed(ty)),
        }
    }

    pub(super) fn aggregate_attribute(
        &mut self,
        base: &Expr,
        attr: &Ident,
        span: Span,
        depth: u32,
    ) -> Result<Value, NotConstant> {
        if let Some(value) = self.declared_attribute(base, attr, span, depth) {
            return value;
        }
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let value = self.expression(base, None, depth).map_err(|error| {
            if error.reason == Reason::UnknownConstant {
                fail()
            } else {
                error
            }
        })?;
        let Value::Array {
            values,
            left,
            descending,
            ..
        } = value
        else {
            return Err(fail());
        };
        let len = u64::try_from(values.len()).map_err(|_| fail())?;
        self.array_attribute(len, left, descending, attr, span)
    }

    fn declared_attribute(
        &mut self,
        base: &Expr,
        attr: &Ident,
        span: Span,
        depth: u32,
    ) -> Option<Result<Value, NotConstant>> {
        let source = self.environment.source()?;
        enum Projection<'e> {
            Field(&'e Ident),
            Index(&'e Expr),
        }
        let mut projections = Vec::new();
        let mut base = base;
        loop {
            match base {
                Expr::Field {
                    base: inner, field, ..
                } => {
                    projections.push(Projection::Field(field));
                    base = inner;
                }
                Expr::Index {
                    base: inner, index, ..
                } => {
                    projections.push(Projection::Index(index));
                    base = inner;
                }
                _ => break,
            }
        }
        // Only statically known places can ignore runtime contents.
        let local = match base {
            Expr::Path(path) => self.environment.local_key(path).and_then(|key| {
                self.locals
                    .last()?
                    .bindings
                    .iter()
                    .rev()
                    .find(|binding| binding.key == key)?
                    .ty
                    .clone()
            }),
            _ => None,
        };
        let ty = local.or_else(|| source.declared_type(base).map(std::borrow::Cow::Borrowed))?;
        let mut ty = self.instantiated_type(&ty)?;
        for projection in projections.into_iter().rev() {
            ty = match projection {
                Projection::Field(field) => source.field_type(&ty, &field.text)?,
                Projection::Index(label) => {
                    // Resolve aliases but do not use a nominal type's storage
                    // representation in place of its potentially overloaded Index.
                    let normalized = source.normalized_type(&ty)?;
                    let Type::Indexed {
                        base,
                        index: Some(index),
                        vector,
                        ..
                    } = normalized.as_ref()
                    else {
                        return None;
                    };
                    let label = self.expression(label, None, depth + 1).ok()?.integer()?;
                    let (len, left, descending) = self
                        .array_bounds(Some(index), None, *vector, depth + 1, span)
                        .ok()?;
                    if array_offset(label, left, descending)? >= usize::try_from(len).ok()? {
                        return None;
                    }
                    std::borrow::Cow::Owned(base.as_ref().clone())
                }
            };
        }
        let representation = source.array_representation(&ty)?;
        let Type::Indexed {
            index: Some(index),
            vector,
            ..
        } = representation.as_ref()
        else {
            return None;
        };
        Some(
            self.array_bounds(Some(index), None, *vector, depth + 1, span)
                .and_then(|(len, left, descending)| {
                    self.array_attribute(u64::from(len), left, descending, attr, span)
                }),
        )
    }

    fn array_attribute(
        &self,
        len: u64,
        left: i64,
        descending: bool,
        attr: &Ident,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        if attr.text == "length" {
            return Ok(Value::Integer(i128::from(len)));
        }
        if attr.text == "ascending" {
            return self
                .environment
                .source()
                .and_then(|source| source.boolean(!descending))
                .ok_or_else(fail);
        }
        let distance = i64::try_from(len.checked_sub(1).ok_or_else(fail)?).map_err(|_| fail())?;
        let right = if descending {
            left.checked_sub(distance)
        } else {
            left.checked_add(distance)
        }
        .ok_or_else(fail)?;
        Ok(Value::Integer(i128::from(match attr.text.as_str() {
            "left" => left,
            "right" => right,
            "low" => left.min(right),
            "high" => left.max(right),
            _ => return Err(fail()),
        })))
    }

    pub(super) fn declared_expression(
        &mut self,
        expression: &Expr,
        ty: &Type,
        receiver: Option<DefId>,
        depth: u32,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span: expr_span(expression),
            reason: Reason::Unsupported,
        };
        let ty = self.instantiated_type(ty).ok_or_else(fail)?;
        let ranged = (self.environment.source()).and_then(|source| source.ranged_base(&ty));
        let ty = ranged.as_ref().unwrap_or(ty.as_ref());
        let joined = match expression {
            Expr::Concat { parts, span } => Some((parts.as_slice(), *span)),
            // `['1'; 8]` into a vector is that bit, eight times.
            Expr::Repeat { span, .. }
                if (self.environment.source())
                    .is_some_and(|source| source.vector_family_index(ty).is_some()) =>
            {
                Some((std::slice::from_ref(expression), *span))
            }
            _ => None,
        };
        if let Some((parts, span)) = joined {
            if let Some(value) = self.concatenation(parts, ty, depth, span)? {
                return Ok(value);
            }
        }
        if let Some(value) = self.reread_vector(expression, ty, depth) {
            return Ok(value);
        }
        if let Some(bits) = self.family_bits(expression, ty, depth)? {
            return Ok(bits);
        }
        if let Some(built) = self.family_construction(expression, ty, depth)? {
            return Ok(built);
        }
        // A newtype over an array, from the array written as one or by its
        // constructor.
        let newtype = self.environment.source().and_then(|source| {
            let (owner, base) = source.array_newtype(ty, receiver)?;
            let array = match expression {
                Expr::Array { .. } | Expr::Repeat { .. } => expression,
                _ => source.constructor_argument(expression, owner)?,
            };
            Some((owner, base, array))
        });
        if let Some((owner, base, array)) = newtype {
            let value = self.declared_expression(array, &base, Some(owner), depth + 1)?;
            return Ok(Value::Record {
                owner,
                fields: Arc::from([value]),
            });
        }
        if let Expr::Call {
            callee, args, span, ..
        } = expression
        {
            let selected = (self.environment.source())
                .and_then(|source| source.applied_static(callee, ty))
                .filter(|selected| selected.function.params.len() == args.len());
            if let Some(selected) = selected {
                return self.call_applied(selected, args, receiver, depth, *span);
            }
        }
        // An unsized word (`rhs: unsigned`) keeps the general path.
        if let Some((Some(index), signed)) = self
            .environment
            .source()
            .and_then(|source| source.packed_word_index(ty))
        {
            return self.packed_word(expression, &index, signed, ty, depth);
        }
        let expected = self.environment.source().and_then(|source| {
            let id = source.type_id(ty, receiver)?;
            if Some(id) == source.primitive_id("natural") {
                Some(Ty::Natural)
            } else if Some(id) == source.primitive_id("real") {
                Some(Ty::Real)
            } else {
                None
            }
        });
        let value =
            if let Some(value) = expected.and_then(|ty| self.numeric_literal(expression, &ty)) {
                value?
            } else {
                match expression {
                    Expr::Int { text, .. } => {
                        let value = self.environment.literal_value(text).ok_or_else(fail)?;
                        match self.environment.source() {
                            Some(source) => source
                                .bind_value(ty, value, receiver, true)
                                .ok_or_else(fail)?,
                            None => value,
                        }
                    }
                    Expr::StrLit { .. }
                    | Expr::Array { .. }
                    | Expr::Repeat { .. }
                    | Expr::Tuple { .. }
                    | Expr::Construct { .. } => {
                        self.aggregate_expression(expression, Some(ty), receiver, depth)?
                    }
                    // `{ 6, 7 }` against a struct type is its positional
                    // literal, binding by declaration order; against a word
                    // it stays a concatenation.
                    Expr::Concat { parts, span }
                        if self.environment.source().is_some_and(|source| {
                            source.type_id(ty, receiver).is_some_and(|id| {
                                source
                                    .structure(id)
                                    .is_some_and(|s| s.base.is_none() && s.params.params.is_empty())
                            })
                        }) =>
                    {
                        let literal = Expr::Construct {
                            ty: None,
                            args: parts
                                .iter()
                                .map(|part| ConnectArg {
                                    field: None,
                                    value: Some(part.clone()),
                                    span: expr_span(part),
                                })
                                .collect(),
                            spread: None,
                            span: *span,
                        };
                        self.aggregate_expression(&literal, Some(ty), receiver, depth)?
                    }
                    Expr::IfExpr {
                        cond, then, els, ..
                    } => {
                        let value = self.expression(cond, None, depth + 1)?;
                        let selected = self.condition(value, depth + 1, expr_span(cond))?;
                        return self.declared_expression(
                            if selected { then } else { els },
                            ty,
                            receiver,
                            depth + 1,
                        );
                    }
                    Expr::Match {
                        scrutinee, arms, ..
                    } => {
                        let value = self.expression(scrutinee, None, depth + 1)?;
                        let arm = self
                            .select_arm(arms, &value, expr_span(expression), depth + 1)?
                            .and_then(|arm| arm.value_expr())
                            .ok_or_else(fail)?;
                        return self.declared_expression(arm, ty, receiver, depth + 1);
                    }
                    _ => {
                        let owner = self.environment.enum_type(ty, receiver);
                        self.expression(expression, owner, depth)?
                    }
                }
            };
        let value = self.bind_concrete(ty, value, receiver, depth, expr_span(expression))?;
        self.checked_value(value, expr_span(expression))
    }

    /// Calls a static function whose type parameters are bound.
    fn call_applied(
        &mut self,
        selected: SelectedFunction<'a>,
        arguments: &[Expr],
        receiver: Option<DefId>,
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let source = self.environment.source().ok_or_else(fail)?;
        let applied = selected.applied.as_ref().ok_or_else(fail)?;
        let mut values = Vec::with_capacity(arguments.len());
        for (parameter, argument) in selected.function.params.iter().zip(arguments) {
            let ty = parameter.ty.as_ref().ok_or_else(fail)?;
            let ty = source.instantiated_type(applied, ty).ok_or_else(fail)?;
            values.push(self.declared_expression(argument, &ty, receiver, depth + 1)?);
        }
        self.invoke_selected(selected, values, depth + 1, span)
    }

    /// A sized vector family's value as a bit pattern: the family over an
    /// array of its element enum's values, the first character the MSB
    /// (#853), labelled at the declared width. Metavalues are elements like
    /// any other (`Word<4> = "10XZ"`). `None` for an expression that is no
    /// bit pattern, and for a packed word with an exact number, which keeps
    /// its number.
    fn family_bits(
        &mut self,
        expression: &Expr,
        ty: &Type,
        depth: u32,
    ) -> Result<Option<Value>, NotConstant> {
        let Some(source) = self.environment.source() else {
            return Ok(None);
        };
        let Some((family, index)) = source.vector_family_index(ty) else {
            return Ok(None);
        };
        // An element range of another constant's pattern (`M[3..2]`) or a
        // struct constant's field (`P.a`); a packed word's number keeps its
        // number.
        if let Expr::Index { .. } | Expr::Field { .. } = expression {
            let value = self.expression(expression, None, depth + 1)?;
            return match value {
                Value::Record { owner, .. } if owner == family => self
                    .bind_concrete(ty, value, None, depth + 1, expr_span(expression))
                    .map(Some),
                _ => Ok(None),
            };
        }
        if !source.bits_literal(expression, &mut std::collections::HashSet::new())
            || (source.packed_word_index(ty).is_some() && source.exact_word(expression))
        {
            return Ok(None);
        }
        let span = expr_span(expression);
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let (width, left, descending) =
            self.array_bounds(Some(&index), None, true, depth + 1, span)?;
        if let Expr::Path(_) = expression {
            // Another constant's pattern, of this family and width.
            let value = self.expression(expression, None, depth + 1)?;
            return match &value {
                Value::Record { owner, fields }
                    if *owner == family
                        && matches!(fields.as_ref(), [Value::Array { values, .. }]
                        if values.len() == width as usize) =>
                {
                    Ok(Some(value))
                }
                _ => Err(fail()),
            };
        }
        let text = bits_text(expression, width).ok_or_else(fail)?;
        self.bits_record(family, &text, left, descending, span)
            .map(Some)
    }

    /// A concatenation into a sized vector family (language.md 3.9): its
    /// parts' elements, the first part the most significant, at the
    /// declared width. A packed word whose elements are all `0`/`1` is its
    /// number, anything else the family's bit pattern, metavalues included.
    /// `None` when `ty` is no vector family (a struct's positional literal).
    fn concatenation(
        &mut self,
        parts: &[Expr],
        ty: &Type,
        depth: u32,
        span: Span,
    ) -> Result<Option<Value>, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let Some(source) = self.environment.source() else {
            return Ok(None);
        };
        let Some((family, index)) = source.vector_family_index(ty) else {
            return self.array_concatenation(parts, ty, depth, span);
        };
        let element = source.family_element(family).ok_or_else(fail)?;
        let mut values = Vec::new();
        for part in parts {
            self.concat_part(part, element, &mut values, depth + 1)?;
        }
        let (width, left, descending) =
            self.array_bounds(Some(&index), None, true, depth + 1, span)?;
        if values.len() != width as usize {
            return Err(fail());
        }
        let clean = values
            .iter()
            .all(|value| matches!(source.element_character(value), Some('0' | '1')));
        let array = Value::Array {
            element: Arc::new(Ty::named(element)),
            values: values.into(),
            left,
            descending,
        };
        match source.packed_word_index(ty) {
            Some((_, signed)) if clean => {
                let number = self
                    .rejoin_elements(Elements::Number, array, span)?
                    .exact()
                    .ok_or_else(fail)?;
                Ok(Some(Value::from_exact(wrap_word(
                    &number,
                    Word { width, signed },
                ))))
            }
            _ => Ok(Some(Value::Record {
                owner: family,
                fields: Arc::from([array]),
            })),
        }
    }

    /// The vector a conversion written for a `ty` keeps the bits of:
    /// `signed<8>(u)`. `None` for one that converts a number or
    /// runs a `From` of the program's own.
    fn reread<'e>(&self, expression: &'e Expr, ty: &Type) -> Option<&'e Expr> {
        let source = self.environment.source()?;
        let (family, _) = source.vector_family_index(ty)?;
        let argument = source.constructor_argument(expression, family)?;
        if let Some(bits) = source.array_bits(argument) {
            return Some(bits);
        }
        let from = self.declared_type(argument)?;
        source.keeps_bits(ty, &from).then_some(argument)
    }

    /// The value of a conversion that rereads a vector of the same length.
    fn reread_vector(&mut self, expression: &Expr, ty: &Type, depth: u32) -> Option<Value> {
        let argument = self.reread(expression, ty)?;
        let span = expr_span(expression);
        // `ufixed<8, 4>(u)` converts the number, where `ufixed<8, 0>(u)` keeps it.
        let source = self.environment.source()?;
        let numeric = |ty: &Type| {
            let (family, index) = source.vector_family_index(ty)?;
            crate::types::numeric_rung(source.resolved(), family).map(|_| index)
        };
        let from = self.declared_type(argument);
        if let (Some(to), Some(from)) = (numeric(ty), from.as_ref().and_then(numeric)) {
            for index in [to, from] {
                let (width, left, _) =
                    (self.array_bounds(Some(&index), None, true, depth + 1, span)).ok()?;
                if left != i64::from(width) - 1 {
                    return None;
                }
            }
        }
        (self.concatenation(std::slice::from_ref(argument), ty, depth + 1, span)).ok()?
    }

    /// A concatenation into a plain array (`[Logic; 4] = { l, "0Z" }`): its
    /// parts' elements, the leftmost first. `None` for any other type.
    fn array_concatenation(
        &mut self,
        parts: &[Expr],
        ty: &Type,
        depth: u32,
        span: Span,
    ) -> Result<Option<Value>, NotConstant> {
        let source = self.environment.source();
        let normalized = source.and_then(|source| source.normalized_type(ty));
        let Some(Type::Indexed {
            base,
            index,
            vector: false,
            ..
        }) = normalized.as_deref()
        else {
            return Ok(None);
        };
        let mut values = Vec::new();
        let bits = source
            .and_then(|source| source.enum_type(base, None))
            .filter(|element| {
                source.is_some_and(|source| source.enum_literal('0', *element).is_some())
            });
        let element = self.contract(base, None, depth + 1)?;
        for part in parts {
            if let Some(element) = bits {
                self.concat_part(part, element, &mut values, depth + 1)?;
                continue;
            }
            if let (Expr::Repeat { value, count, .. }, false) =
                (part, matches!(element, Ty::Array { family: None, .. }))
            {
                let (count, ..) = self.array_bounds(Some(count), None, false, depth + 1, span)?;
                let one = self.declared_expression(value, base, None, depth + 1)?;
                values.extend(std::iter::repeat_n(one, count as usize));
                continue;
            }
            // An array of the elements joins as them.
            let whole = match part {
                Expr::Array { .. }
                | Expr::StrLit { .. }
                | Expr::Int { .. }
                | Expr::Concat { .. } => None,
                _ => self.expression(part, None, depth + 1).ok(),
            };
            match whole {
                Some(Value::Array {
                    element: one,
                    values: elements,
                    ..
                }) if *one == element => values.extend(elements.iter().cloned()),
                _ => values.push(self.declared_expression(part, base, None, depth + 1)?),
            }
        }
        let (len, left, descending) =
            self.array_bounds(index.as_deref(), Some(values.len()), false, depth + 1, span)?;
        if len as usize != values.len() {
            return Err(NotConstant {
                span,
                reason: Reason::Unsupported,
            });
        }
        Ok(Some(Value::Array {
            element: Arc::new(element),
            values: values.into(),
            left,
            descending,
        }))
    }

    /// One part's elements of `element`, MSB first, onto `values`: a literal
    /// as written, a character one element, a nested concatenation its
    /// parts, an element of a pattern one element, and any other value its
    /// `elements` (a pattern, a packed word's bits at its declared width).
    fn concat_part(
        &mut self,
        part: &Expr,
        element: DefId,
        values: &mut Vec<Value>,
        depth: u32,
    ) -> Result<(), NotConstant> {
        let span = expr_span(part);
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        if depth > 64 {
            return Err(NotConstant {
                span,
                reason: Reason::RecursionLimit,
            });
        }
        let environment = self.environment;
        if let Expr::Concat { parts, .. } = part {
            for part in parts {
                self.concat_part(part, element, values, depth + 1)?;
            }
            return Ok(());
        }
        if let Some(bits) = (environment.source())
            .and_then(|source| source.reread_bits(part, &|value| self.declared_type(value)))
        {
            return self.concat_part(bits, element, values, depth + 1);
        }
        if let Expr::Repeat { value, count, .. } = part {
            let (count, ..) = self.array_bounds(Some(count), None, false, depth + 1, span)?;
            let mut one = Vec::new();
            self.concat_part(value, element, &mut one, depth + 1)?;
            for _ in 0..count {
                values.extend(one.iter().cloned());
            }
            return Ok(());
        }
        if let Expr::CharLit { ch, .. } = part {
            values.push(environment.enum_literal(*ch, element).ok_or_else(fail)?);
            return Ok(());
        }
        if let Some(text) = literal_bits(part) {
            for character in text.chars() {
                values.push(
                    environment
                        .enum_literal(character, element)
                        .ok_or_else(fail)?,
                );
            }
            return Ok(());
        }
        // A `Bit` joins a vector of `Logic` as the character it is.
        let joined = |value: Value| match value.enum_owner() {
            Some(owner) if owner == element => Ok(value),
            _ => environment
                .source()
                .and_then(|source| source.element_character(&value))
                .and_then(|character| environment.enum_literal(character, element))
                .ok_or_else(fail),
        };
        let array = match part {
            // A slice's elements, whatever its base's form (`U[3..2]` of a
            // packed word is no word of its own).
            Expr::Index { base, index, .. }
                if matches!(
                    index.as_ref(),
                    Expr::Range { .. } | Expr::PartialRange { .. }
                ) =>
            {
                let value = self.expression(base, None, depth + 1)?;
                let (value, _) = self.elements(base, value, depth + 1)?;
                self.slice(value, index, depth + 1)?
            }
            _ => {
                let ty = self.declared_type(part);
                let reread = ty.and_then(|ty| self.reread_vector(part, &ty, depth + 1));
                let value = match reread {
                    Some(value) => value,
                    None => self.expression(part, Some(element), depth + 1)?,
                };
                if value.enum_owner().is_some() {
                    values.push(joined(value)?);
                    return Ok(());
                }
                self.elements(part, value, depth + 1)?.0
            }
        };
        let Value::Array {
            values: elements, ..
        } = array
        else {
            return Err(fail());
        };
        for value in elements.iter() {
            values.push(joined(value.clone())?);
        }
        Ok(())
    }

    /// A vector family built by its constructor from an array literal,
    /// `States([a, b, c])`: element `k` is at the lowest label plus `k` (#774).
    /// `None` for any other expression.
    fn family_construction(
        &mut self,
        expression: &Expr,
        ty: &Type,
        depth: u32,
    ) -> Result<Option<Value>, NotConstant> {
        let Some(source) = self.environment.source() else {
            return Ok(None);
        };
        let Some((family, index, fixed)) = source.sized_family(ty) else {
            return Ok(None);
        };
        let Some(Expr::Array { elems, span }) = source.constructor_argument(expression, family)
        else {
            return Ok(None);
        };
        let fail = || NotConstant {
            span: *span,
            reason: Reason::Unsupported,
        };
        let element = source.family_element(family).ok_or_else(fail)?;
        let element_type = source.family_element_type(family).ok_or_else(fail)?;
        let (width, left, descending) =
            self.array_bounds(Some(&index), None, !fixed, depth + 1, *span)?;
        if elems.len() != width as usize {
            return Err(fail());
        }
        let mut values = elems
            .iter()
            .map(|value| self.declared_expression(value, &element_type, None, depth + 1))
            .collect::<Result<Vec<_>, _>>()?;
        if descending {
            values.reverse();
        }
        Ok(Some(Value::Record {
            owner: family,
            fields: Arc::from([Value::Array {
                element: Arc::new(Ty::named(element)),
                values: values.into(),
                left,
                descending,
            }]),
        }))
    }

    /// A family's bit pattern from its element characters, MSB first.
    fn bits_record(
        &self,
        family: DefId,
        text: &str,
        left: i64,
        descending: bool,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let source = self.environment.source().ok_or_else(fail)?;
        let element = source.family_element(family).ok_or_else(fail)?;
        let values = text
            .chars()
            .map(|character| self.environment.enum_literal(character, element))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(fail)?;
        Ok(Value::Record {
            owner: family,
            fields: Arc::from([Value::Array {
                element: Arc::new(Ty::named(element)),
                values: values.into(),
                left,
                descending,
            }]),
        })
    }

    /// A value's elements as an array to index or slice: an array as is, a
    /// vector family's bit pattern its array, and a packed word's exact
    /// number its bits at the word's labels, the left one the MSB (#853).
    pub(super) fn elements(
        &mut self,
        base: &Expr,
        value: Value,
        depth: u32,
    ) -> Result<(Value, Elements), NotConstant> {
        let span = expr_span(base);
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let environment = self.environment;
        let source = environment.source();
        match value {
            Value::Array { .. } => Ok((value, Elements::Array)),
            Value::Record { owner, fields }
                if source.is_some_and(|source| source.is_vector_family(owner)) =>
            {
                match fields.as_ref() {
                    [array @ Value::Array { .. }] => Ok((array.clone(), Elements::Pattern(owner))),
                    _ => Err(fail()),
                }
            }
            Value::Integer(_) | Value::Wide(_) => {
                let number = value.exact().ok_or_else(fail)?;
                let source = source.ok_or_else(fail)?;
                let ty = self.declared_type(base).ok_or_else(fail)?;
                let ty = self.instantiated_type(&ty).ok_or_else(fail)?.into_owned();
                let (family, index) = source.vector_family_index(&ty).ok_or_else(fail)?;
                let element = source.family_element(family).ok_or_else(fail)?;
                let (width, left, descending) =
                    self.array_bounds(Some(&index), None, true, depth + 1, span)?;
                let words = number.words(width);
                let values = (0..width)
                    .rev()
                    .map(|bit| {
                        let set = words[(bit / 64) as usize] >> (bit % 64) & 1 == 1;
                        environment.enum_literal(if set { '1' } else { '0' }, element)
                    })
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(fail)?;
                let array = Value::Array {
                    element: Arc::new(Ty::named(element)),
                    values: values.into(),
                    left,
                    descending,
                };
                Ok((array, Elements::Number))
            }
            _ => Err(fail()),
        }
    }

    /// A slice of `elements` in its base's form: a family's slice a pattern
    /// of the family, a packed word's slice the number of its bits.
    pub(super) fn rejoin_elements(
        &self,
        elements: Elements,
        slice: Value,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        match elements {
            Elements::Array => Ok(slice),
            Elements::Pattern(owner) => Ok(Value::Record {
                owner,
                fields: Arc::from([slice]),
            }),
            Elements::Number => {
                let Value::Array { values, .. } = &slice else {
                    return Err(fail());
                };
                let source = self.environment.source().ok_or_else(fail)?;
                // Unsigned: a clear top word above the bits.
                let mut words = vec![0u64; values.len() / 64 + 1];
                for (bit, value) in values.iter().rev().enumerate() {
                    if source.element_character(value).ok_or_else(fail)? == '1' {
                        words[bit / 64] |= 1 << (bit % 64);
                    }
                }
                Ok(Value::from_exact(Wide::from_words(&words)))
            }
        }
    }

    /// A literal compared with a family's bit pattern is a pattern of the
    /// same family and width: `W == "1010"`.
    pub(super) fn peer_bits(
        &self,
        expression: &Expr,
        peer: &Value,
    ) -> Option<Result<Value, NotConstant>> {
        let Value::Record { owner, fields } = peer else {
            return None;
        };
        let [Value::Array {
            values,
            left,
            descending,
            ..
        }] = fields.as_ref()
        else {
            return None;
        };
        if !matches!(expression, Expr::StrLit { .. } | Expr::BitStrLit { .. })
            || !self.environment.source()?.is_vector_family(*owner)
        {
            return None;
        }
        let text = literal_bits(expression)?;
        (text.chars().count() == values.len())
            .then(|| self.bits_record(*owner, &text, *left, *descending, expr_span(expression)))
    }

    /// A packed word stores the low bits of an unsigned or, two's
    /// complement, a signed number. An operator keeps its receiver's format
    /// (language.md 3.25): each result wraps at its receiver's width, and a
    /// literal takes its peer's. Arithmetic on literals alone is exact,
    /// whatever the stage's native word.
    fn packed_word(
        &mut self,
        expression: &Expr,
        index: &Expr,
        signed: bool,
        ty: &Type,
        depth: u32,
    ) -> Result<Value, NotConstant> {
        let (width, _, _) = self.array_bounds(Some(index), None, true, depth + 1, type_span(ty))?;
        let (value, _) = self.packed_operand(expression, depth + 1)?;
        Ok(Value::from_exact(wrap_word(&value, Word { width, signed })))
    }

    /// One operand of a packed-word expression and its format, `None` for an
    /// integer or a literal. Calls and locals are not evaluated at a width.
    pub(super) fn packed_operand(
        &mut self,
        expression: &Expr,
        depth: u32,
    ) -> Result<(Wide, Option<Word>), NotConstant> {
        let fail = |reason| NotConstant {
            span: expr_span(expression),
            reason,
        };
        if depth > 64 {
            return Err(fail(Reason::RecursionLimit));
        }
        match expression {
            Expr::Int { text, .. } if !text.contains('.') => {
                let value = Wide::parse_literal(text).ok_or_else(|| fail(Reason::Overflow))?;
                return Ok((value, None));
            }
            Expr::BitStrLit { .. } | Expr::StrLit { .. } => {
                let value =
                    bit_string_number(expression).ok_or_else(|| fail(Reason::Unsupported))?;
                return Ok((value, None));
            }
            Expr::Path(path) => {
                // A local holds its declared format: a packed local or
                // parameter its word, an integer one a number.
                if let Some((value, ty)) = self.local(path) {
                    let value = value
                        .and_then(|value| value.exact())
                        .ok_or_else(|| fail(Reason::Unsupported))?;
                    let word = match ty {
                        Some(ty) => self.word_of(&ty, depth + 1, path.span)?,
                        None => None,
                    };
                    return Ok((value, word));
                }
                if let Some(Binding::TypedExpression { value, ty }) = self.environment.binding(path)
                {
                    let source = self
                        .environment
                        .source()
                        .ok_or_else(|| fail(Reason::Unsupported))?;
                    if let Some((index, signed)) = source.packed_word_index(ty) {
                        let index = index.ok_or_else(|| fail(Reason::Unsupported))?;
                        let (width, _, _) =
                            self.array_bounds(Some(&index), None, true, depth + 1, path.span)?;
                        let value = self.packed_word(value, &index, signed, ty, depth + 1)?;
                        let value = value.exact().ok_or_else(|| fail(Reason::Unsupported))?;
                        return Ok((value, Some(Word { width, signed })));
                    }
                }
            }
            Expr::Unary {
                op: op @ (UnOp::Neg | UnOp::Not),
                rhs,
                ..
            } => {
                let role = match op {
                    UnOp::Neg => "neg",
                    _ => "not",
                };
                if (self.environment.source().zip(self.declared_type(rhs)))
                    .is_some_and(|(source, ty)| source.defines_hook(&ty, role, None))
                {
                    return Err(fail(Reason::Unsupported));
                }
                let (value, word) = self.packed_operand(rhs, depth + 1)?;
                if let Some(word) = word {
                    let value = match op {
                        UnOp::Neg => value.neg(),
                        _ => value.not(),
                    };
                    return Ok((wrap_word(&value, word), Some(word)));
                }
                // A negative literal is exact, whatever the stage's native
                // word: `-18446744073709551616` for a `signed<65>`.
                if matches!(op, UnOp::Neg) {
                    return Ok((value.neg(), None));
                }
            }
            Expr::Binary { op, lhs, rhs, .. }
                if !matches!(
                    op,
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                ) =>
            {
                if self.defines_operator(op, lhs, rhs) {
                    return Err(fail(Reason::Unsupported));
                }
                let (mut left, left_word) = self.packed_operand(lhs, depth + 1)?;
                let (mut right, right_word) = self.packed_operand(rhs, depth + 1)?;
                let shift = matches!(op, BinOp::Shl | BinOp::Shr);
                let word = match (left_word, right_word) {
                    // An `unsigned` and a `signed` meet in a `signed` one bit
                    // wider, which has every number of both.
                    (Some(left), Some(right)) if left.signed != right.signed && !shift => {
                        Some(Word {
                            width: left.width.max(right.width) + 1,
                            signed: true,
                        })
                    }
                    (Some(word), _) => Some(word),
                    // An `integer` that is shifted stays one.
                    (None, Some(_)) if shift => None,
                    (None, word) => word,
                };
                // A number is stored at its peer's format first: `200` beside
                // a `signed<8>` is -56. A shift count is a count, and what is
                // divided or divides counts in full: 200 / 300 is 0.
                if let Some(word) = word.filter(|_| !matches!(op, BinOp::Shl | BinOp::Shr)) {
                    let number = Word {
                        width: match op {
                            BinOp::Div | BinOp::Rem => word.width.max(64),
                            _ => word.width,
                        },
                        ..word
                    };
                    let stored = |operand: &Expr, value: &Wide| {
                        let number = match crate::types::is_radix_literal(operand) {
                            true => word,
                            false => number,
                        };
                        literal_word(operand, value, word)
                            .unwrap_or_else(|| wrap_word(value, number))
                    };
                    // Beside an `unsigned` a number divides as a `natural`.
                    if matches!(op, BinOp::Div | BinOp::Rem) && !word.signed {
                        for (value, own) in [(&left, left_word), (&right, right_word)] {
                            if own.is_none() && value.is_negative() {
                                let value = value.to_i128().unwrap_or(i128::MIN);
                                return Err(fail(Reason::stopped_by(&format!(
                                    "`{value}` is negative, and an `unsigned` divides only by, \
                                     or into, a number from 0"
                                ))));
                            }
                        }
                    }
                    if left_word.is_none() {
                        left = stored(lhs, &left);
                    }
                    if right_word.is_none() {
                        right = stored(rhs, &right);
                    }
                }
                if let (BinOp::Custom { symbol, .. }, Some(word)) = (op, word) {
                    let span = expr_span(expression);
                    return self.word_operator(symbol, [&left, &right], word, depth + 1, span);
                }
                let value = word_operation(op, &left, &right, word).map_err(fail)?;
                // Numbers are the kernel's: `n * n` past one stops the test
                // beside a vector too. Literals alone are worked out exactly.
                let kernel = i128::from(i64::MIN)..=i128::from(u64::MAX);
                if word.is_none()
                    && !crate::types::literals_only(expression)
                    && !value.to_i128().is_some_and(|value| kernel.contains(&value))
                {
                    return Err(fail(Reason::Overflow));
                }
                return Ok((value, word));
            }
            Expr::IfExpr {
                cond, then, els, ..
            } => {
                let value = self.expression(cond, None, depth + 1)?;
                let selected = self.condition(value, depth + 1, expr_span(cond))?;
                return self.packed_operand(if selected { then } else { els }, depth + 1);
            }
            // A slice of a word is one as long as itself.
            Expr::Index { base, index, .. }
                if matches!(
                    index.as_ref(),
                    Expr::Range { .. } | Expr::PartialRange { .. }
                ) && self.has_word(base) =>
            {
                let (value, word) = self.packed_operand(base, depth + 1)?;
                let (value, _) = self.elements(base, Value::from_exact(value), depth)?;
                let slice = self.slice(value, index, depth + 1)?;
                let Value::Array { values, .. } = &slice else {
                    return Err(fail(Reason::Unsupported));
                };
                let width = u32::try_from(values.len()).map_err(|_| fail(Reason::Overflow))?;
                let number =
                    self.rejoin_elements(Elements::Number, slice, expr_span(expression))?;
                let word = word.map(|word| Word { width, ..word });
                let (number, word) =
                    (number.exact().zip(word)).ok_or_else(|| fail(Reason::Unsupported))?;
                return Ok((wrap_word(&number, word), Some(word)));
            }
            // An element or field keeps its declared format: `TABLE[1]` of a
            // `[unsigned<8>; 4]` is an 8-bit word, as `PAIR.b` of an
            // `unsigned<8>` field (a generic struct's at its arguments).
            Expr::Index { .. } | Expr::Field { .. } => {
                let word = match self.declared_type(expression) {
                    Some(ty) => self.word_of(&ty, depth + 1, expr_span(expression))?,
                    None => None,
                };
                let value = self
                    .expression(expression, None, depth + 1)?
                    .exact()
                    .ok_or_else(|| fail(Reason::Unsupported))?;
                return Ok((value, word));
            }
            // A family constructor on a number, a word or a literal is its
            // number at the word's format, its raw resize: `unsigned<8>("1010")`
            // is 10, `signed<4>("1010")` is -6, `unsigned<8>(n)` of 300 is 44.
            Expr::Call {
                callee,
                type_args,
                args,
                ..
            } if self.constructs_word(callee, type_args, args) => {
                let ty = self
                    .word_constructor(callee, type_args)
                    .ok_or_else(|| fail(Reason::Unsupported))?;
                let (mut value, from) = self.packed_operand(&args[0], depth + 1)?;
                let word = self
                    .word_of(&ty, depth + 1, expr_span(expression))?
                    .ok_or_else(|| fail(Reason::Unsupported))?;
                // An `unsigned` of a `signed` is made of its bits, which a
                // longer one has zeros before.
                if let Some(from) = from.filter(|from| from.signed && !word.signed) {
                    value = value.wrap(from.width, false);
                }
                return Ok((wrap_word(&value, word), Some(word)));
            }
            // A call's value is already its return type's: a packed
            // return keeps its word.
            Expr::Call { callee, .. } => {
                let word = match self.call_word_type(callee) {
                    Some(ty) => self.word_of(ty, depth + 1, expr_span(expression))?,
                    None => None,
                };
                self.returned = None;
                let value = self
                    .expression(expression, None, depth + 1)?
                    .exact()
                    .ok_or_else(|| fail(Reason::Unsupported))?;
                let returned = self.returned.take().filter(|_| self.returns_open(callee));
                return Ok((value, word.or(returned)));
            }
            _ => {}
        }
        self.expression(expression, None, depth + 1)?
            .exact()
            .map(|value| (value, None))
            .ok_or_else(|| fail(Reason::Unsupported))
    }

    /// Whether `op` between these operands is one that a newtype over a word
    /// has of its own: it runs where the value is read, not as the word's.
    fn defines_operator(&self, op: &BinOp, lhs: &Expr, rhs: &Expr) -> bool {
        self.environment.source().is_some_and(|source| {
            [lhs, rhs].into_iter().any(|operand| {
                self.declared_type(operand)
                    .is_some_and(|ty| source.defines_operator(&ty, op))
            })
        })
    }

    /// A local's value and declared type in the active frame, or `None`
    /// when the path names no local.
    fn local(&self, path: &Path) -> Option<(Option<Value>, Option<Cow<'a, Type>>)> {
        let key = self.environment.local_key(path)?;
        let binding = self
            .locals
            .last()?
            .bindings
            .iter()
            .rev()
            .find(|binding| binding.key == key)?;
        Some((binding.value.clone(), binding.ty.clone()))
    }

    /// The declared type of a constant, a local, or an element or field of
    /// one (`TABLE[1]`, `GEN.a` of a `Duo<unsigned<8>>`).
    pub(super) fn declared_type(&self, expression: &Expr) -> Option<Type> {
        let source = self.environment.source()?;
        match expression {
            Expr::Path(path) => match self.local(path) {
                Some((_, ty)) => ty.map(Cow::into_owned),
                None => match self.environment.binding(path)? {
                    Binding::TypedExpression { ty, .. } => Some(ty.clone()),
                    _ => None,
                },
            },
            Expr::Field { base, field, .. } => {
                let ty = self.declared_type(base)?;
                let (owner, types) = source.structure_fields(&ty, None)?;
                let position = source
                    .structure(owner)?
                    .fields
                    .iter()
                    .position(|declared| declared.name.text == field.text)?;
                types.into_iter().nth(position)
            }
            // A call's value is its function's declared return type's,
            // a family constructor's its family's (`wd()[0]`).
            Expr::Call {
                callee, type_args, ..
            } => match self.environment.function(callee) {
                Some(function) => function.ret.clone(),
                None => source.family_constructor(callee, type_args),
            },
            Expr::Index { base, .. } => {
                let ty = self.declared_type(base)?;
                match source.normalized_type(&ty)?.as_ref() {
                    Type::Indexed {
                        base,
                        vector: false,
                        ..
                    } => Some(base.as_ref().clone()),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The format of a sized packed word type, `None` for any other type.
    fn word_of(&mut self, ty: &Type, depth: u32, span: Span) -> Result<Option<Word>, NotConstant> {
        let Some(source) = self.environment.source() else {
            return Ok(None);
        };
        let ty = self.instantiated_type(ty).ok_or(NotConstant {
            span,
            reason: Reason::Unsupported,
        })?;
        let Some((Some(index), signed)) = source.packed_word_index(&ty) else {
            return Ok(None);
        };
        let (width, _, _) = self.array_bounds(Some(&index), None, true, depth + 1, span)?;
        Ok(Some(Word { width, signed }))
    }

    /// Whether a type is a sized packed word (in the active frame's generics).
    pub(super) fn is_word_type(&self, ty: &Type) -> bool {
        let Some(source) = self.environment.source() else {
            return false;
        };
        self.instantiated_type(ty).is_some_and(|ty| {
            source
                .packed_word_index(&ty)
                .is_some_and(|(index, _)| index.is_some())
        })
    }

    /// The word a family constructor builds (`unsigned<8>(x)`).
    fn word_constructor(&self, callee: &Expr, type_args: &[GenericArg]) -> Option<Type> {
        self.environment
            .source()?
            .word_constructor(callee, type_args)
    }

    /// Whether `callee(args)` builds a word of a number: of an `integer`, of
    /// another word or of a literal.
    pub(in crate::types) fn constructs_word(
        &self,
        callee: &Expr,
        type_args: &[GenericArg],
        args: &[Expr],
    ) -> bool {
        matches!(args, [argument] if super::source::word_literal(argument)
            || self.has_word(argument)
            || self.is_number(argument))
            && self.word_constructor(callee, type_args).is_some()
    }

    /// Whether `expression` is an `integer` or a `natural`, read from
    /// declarations alone.
    fn is_number(&self, expression: &Expr) -> bool {
        let source = self.environment.source();
        let number = |ty: &Type| {
            source.is_some_and(|source| {
                source.type_id(ty, None).is_some_and(|id| {
                    [
                        source.primitive_id("integer"),
                        source.primitive_id("natural"),
                    ]
                    .contains(&Some(id))
                })
            })
        };
        match expression {
            Expr::Int { text, .. } => !text.contains('.'),
            Expr::Unary {
                op: UnOp::Neg, rhs, ..
            } => self.is_number(rhs),
            Expr::Binary { op, lhs, rhs, .. } => {
                matches!(
                    op,
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
                ) && self.is_number(lhs)
                    && self.is_number(rhs)
            }
            Expr::IfExpr { then, els, .. } => self.is_number(then) && self.is_number(els),
            Expr::Call { callee, .. } => {
                matches!(callee.as_ref(), Expr::Path(path)
                    if number(&Type::Path(path.clone())))
                    || matches!(callee.as_ref(), Expr::Field { base, field, .. }
                        if self.has_word(base) && self.counts_word(field, &number))
                    || self.declared_type(expression).is_some_and(|ty| number(&ty))
            }
            _ => self.declared_type(expression).is_some_and(|ty| number(&ty)),
        }
    }

    /// Whether the method `name` of a word gives a number: `count_ones`.
    fn counts_word(&self, name: &Ident, number: &dyn Fn(&Type) -> bool) -> bool {
        self.environment.source().is_some_and(|source| {
            [false, true].into_iter().any(|signed| {
                (source.word_method(name, Word { width: 1, signed }))
                    .is_some_and(|(function, _)| function.ret.as_ref().is_some_and(number))
            })
        })
    }

    /// The declared packed return type of a plain function call's callee.
    fn call_word_type(&self, callee: &Expr) -> Option<&'a Type> {
        let environment = self.environment;
        let ty = environment.function(callee)?.ret.as_ref()?;
        self.is_word_type(ty).then_some(ty)
    }

    /// Whether an operand is a packed word, read from declarations alone:
    /// such a value is a number whose format the expression's type holds,
    /// so its arithmetic and comparisons run at that format, never as an
    /// exact integer.
    pub(super) fn has_word(&self, expression: &Expr) -> bool {
        match expression {
            Expr::Path(path) => match self.local(path) {
                Some((_, ty)) => ty.is_some_and(|ty| self.is_word_type(&ty)),
                None => matches!(
                    self.environment.binding(path),
                    Some(Binding::TypedExpression { ty, .. }) if self.is_word_type(ty)
                ),
            },
            Expr::Unary {
                op: UnOp::Neg | UnOp::Not,
                rhs,
                ..
            } => self.has_word(rhs),
            Expr::Binary { op, lhs, rhs, .. } => {
                !matches!(
                    op,
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                ) && (self.has_word(lhs) || self.has_word(rhs))
            }
            Expr::IfExpr { then, els, .. } => self.has_word(then) || self.has_word(els),
            Expr::Call {
                callee,
                type_args,
                args,
                ..
            } => {
                self.call_word_type(callee).is_some()
                    || self.returns_open(callee)
                    || self.constructs_word(callee, type_args, args)
            }
            Expr::Index { base, index, .. } => {
                matches!(
                    index.as_ref(),
                    Expr::Range { .. } | Expr::PartialRange { .. }
                ) && self.has_word(base)
            }
            _ => false,
        }
    }

    /// An operator on a packed operand outside a packed initializer: the
    /// same receiver-format arithmetic, and a comparison of the two numbers
    /// after a literal takes its peer's format (`X + 250 > 255` on an
    /// `unsigned<8>` compares 14).
    pub(super) fn word_expression(
        &mut self,
        expression: &Expr,
        depth: u32,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span: expr_span(expression),
            reason: Reason::Unsupported,
        };
        let Expr::Binary {
            op: op @ (BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge),
            lhs,
            rhs,
            ..
        } = expression
        else {
            let (value, _) = self.packed_operand(expression, depth)?;
            return Ok(Value::from_exact(value));
        };
        if self.defines_operator(op, lhs, rhs) {
            return Err(fail());
        }
        let (mut left, left_word) = self.packed_operand(lhs, depth + 1)?;
        let (mut right, right_word) = self.packed_operand(rhs, depth + 1)?;
        let bits = crate::types::is_radix_literal;
        // Bits have their peer's format (`0xFF` beside a `signed<8>` is -1);
        // numbers are compared as they are: no `unsigned<8>` is below -5.
        if let Some(word) = left_word.or(right_word) {
            if left_word.is_none() {
                left = literal_word(lhs, &left, word).unwrap_or(left);
            }
            if right_word.is_none() {
                right = literal_word(rhs, &right, word).unwrap_or(right);
            }
            if left_word.is_none() && bits(lhs) {
                left = wrap_word(&left, word);
            }
            if right_word.is_none() && bits(rhs) {
                right = wrap_word(&right, word);
            }
        }
        let result = match op {
            BinOp::Eq => left == right,
            BinOp::Ne => left != right,
            BinOp::Lt => left < right,
            BinOp::Le => left <= right,
            BinOp::Gt => left > right,
            _ => left >= right,
        };
        self.environment
            .source()
            .and_then(|source| source.boolean(result))
            .ok_or_else(fail)
    }

    pub(super) fn contract(
        &mut self,
        ty: &Type,
        receiver: Option<DefId>,
        depth: u32,
    ) -> Result<Ty, NotConstant> {
        let fail = || NotConstant {
            span: type_span(ty),
            reason: Reason::Unsupported,
        };
        if depth > 64 {
            return Err(NotConstant {
                reason: Reason::RecursionLimit,
                ..fail()
            });
        }
        let source = self.environment.source().ok_or_else(fail)?;
        let ranged = source.ranged_base(ty);
        let ty = ranged.as_ref().unwrap_or(ty);
        let normalized = source.normalized_type(ty).ok_or_else(fail)?;
        match normalized.as_ref() {
            Type::Indexed {
                base,
                index,
                vector,
                ..
            } => {
                let (len, left, descending) =
                    self.array_bounds(index.as_deref(), None, *vector, depth + 1, type_span(ty))?;
                // A packed word is its family over the family's elements:
                // `unsigned<8>` holds eight of `unsigned`'s `Logic`.
                let family = source
                    .packed_word_index(&normalized)
                    .and_then(|_| source.type_id(base, receiver))
                    .or_else(|| {
                        source
                            .vector_family_index(&normalized)
                            .map(|(family, _)| family)
                    });
                let element = match family
                    .and_then(|family| source.structure(family)?.base.as_ref())
                    .and_then(|base| source.normalized_type(base))
                    .as_deref()
                {
                    Some(Type::Indexed { base: element, .. }) => {
                        self.contract(element, receiver, depth + 1)?
                    }
                    _ => self.contract(base, receiver, depth + 1)?,
                };
                Ok(Ty::Array {
                    elem: Box::new(element),
                    len,
                    family,
                    low: if descending {
                        left.checked_sub(i64::from(len) - 1).ok_or_else(fail)?
                    } else {
                        left
                    },
                })
            }
            Type::Tuple { elems, .. } => Ok(Ty::Tuple(
                elems
                    .iter()
                    .map(|ty| self.contract(ty, receiver, depth + 1))
                    .collect::<Result<_, _>>()?,
            )),
            _ => {
                let id = source.type_id(&normalized, receiver).ok_or_else(fail)?;
                if Some(id) == source.primitive_id("integer") {
                    Ok(Ty::Integer)
                } else if Some(id) == source.primitive_id("natural") {
                    Ok(Ty::Natural)
                } else if Some(id) == source.primitive_id("real") {
                    Ok(Ty::Real)
                } else if Some(id) == source.primitive_id("Char") {
                    Ok(Ty::Char)
                } else if source.supported(&normalized, receiver) {
                    Ok(Ty::named(id))
                } else {
                    Err(fail())
                }
            }
        }
    }

    pub(super) fn array_bounds(
        &mut self,
        index: Option<&Expr>,
        inferred: Option<usize>,
        packed: bool,
        depth: u32,
        span: Span,
    ) -> Result<(u32, i64, bool), NotConstant> {
        let fail = || NotConstant {
            span: index.map(expr_span).unwrap_or(span),
            reason: Reason::Unsupported,
        };
        let integer = |this: &mut Self, value: &Expr| {
            this.expression(value, None, depth)?
                .integer()
                .ok_or_else(fail)
        };
        let count = |len: u32| {
            let (left, right) = width_array_labels(i64::from(len), packed);
            (len, left, left > right)
        };
        match index {
            Some(Expr::Range { lo, hi, .. }) => {
                let left = i64::try_from(integer(self, lo)?).map_err(|_| fail())?;
                let right = i64::try_from(integer(self, hi)?).map_err(|_| fail())?;
                let len = left
                    .abs_diff(right)
                    .checked_add(1)
                    .and_then(|len| u32::try_from(len).ok())
                    .ok_or_else(fail)?;
                Ok((len, left, left > right))
            }
            Some(expression) => {
                let value = self.expression(expression, None, depth)?;
                if let Some((left, right)) = self
                    .environment
                    .source()
                    .and_then(|source| source.range_bounds(&value))
                {
                    let left = i64::try_from(left).map_err(|_| fail())?;
                    let right = i64::try_from(right).map_err(|_| fail())?;
                    let len = left
                        .abs_diff(right)
                        .checked_add(1)
                        .and_then(|len| u32::try_from(len).ok())
                        .ok_or_else(fail)?;
                    Ok((len, left, left > right))
                } else {
                    Ok(count(
                        u32::try_from(value.integer().ok_or_else(fail)?).map_err(|_| fail())?,
                    ))
                }
            }
            None => Ok(count(
                u32::try_from(inferred.ok_or_else(fail)?).map_err(|_| fail())?,
            )),
        }
    }

    pub(super) fn bind_declared(
        &mut self,
        ty: &Type,
        value: Value,
        receiver: Option<DefId>,
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let ty = self.instantiated_type(ty).ok_or(NotConstant {
            span,
            reason: Reason::Unsupported,
        })?;
        self.bind_concrete(&ty, value, receiver, depth, span)
    }

    pub(super) fn bind_concrete(
        &mut self,
        ty: &Type,
        value: Value,
        receiver: Option<DefId>,
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        if depth > 64 {
            return Err(NotConstant {
                span,
                reason: Reason::RecursionLimit,
            });
        }
        if self.environment.source().is_none() {
            return Ok(value);
        }
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let source = self.environment.source().unwrap();
        // A family's bit pattern (`family_bits`) at its own family and
        // width, a struct field or table element of one, is already bound.
        if let (Some((family, index)), Value::Record { owner, fields }) =
            (source.vector_family_index(ty), &value)
        {
            if let (
                [Value::Array {
                    element, values, ..
                }],
                true,
            ) = (fields.as_ref(), *owner == family)
            {
                let (width, left, descending) =
                    self.array_bounds(Some(&index), None, true, depth + 1, span)?;
                if values.len() != width as usize {
                    return Err(fail());
                }
                // At the declared labels: a slice `W[2..1]` bound to a
                // `Word<2>` is labelled `1..0`.
                return Ok(Value::Record {
                    owner: *owner,
                    fields: Arc::from([Value::Array {
                        element: element.clone(),
                        values: values.clone(),
                        left,
                        descending,
                    }]),
                });
            }
        }
        // A packed word's number, already wrapped at its width by
        // `packed_word`: a table element or a struct field of one.
        if let Some((Some(index), signed)) = source.packed_word_index(ty) {
            let exact = value.exact().ok_or_else(fail)?;
            let (width, _, _) = self.array_bounds(Some(&index), None, true, depth + 1, span)?;
            return if exact.wrap(width, signed) == exact {
                Ok(value)
            } else {
                Err(fail())
            };
        }
        let ranged = source.ranged_base(ty);
        let ty = ranged.as_ref().unwrap_or(ty);
        let normalized = source.normalized_type(ty).ok_or_else(fail)?;
        if let (
            Type::Indexed {
                base,
                index,
                vector,
                ..
            },
            Value::Array {
                element, values, ..
            },
        ) = (normalized.as_ref(), &value)
        {
            let (len, left, descending) = self.array_bounds(
                index.as_deref(),
                Some(values.len()),
                *vector,
                depth + 1,
                span,
            )?;
            let target = self.contract(base, receiver, depth + 1)?;
            let nested = matches!(target, Ty::Array { .. } | Ty::Tuple(_));
            if usize::try_from(len).ok() != Some(values.len())
                || ((!nested || values.is_empty()) && target != **element)
            {
                return Err(fail());
            }
            // Array assignment conforms positions to the target's declared labels.
            let Value::Array { values, .. } = value else {
                unreachable!()
            };
            let values = if nested {
                let count = values.len();
                self.conform_values(
                    values,
                    std::iter::repeat_n(base.as_ref(), count),
                    receiver,
                    depth + 1,
                    span,
                )?
            } else {
                values
            };
            return Ok(Value::Array {
                element: Arc::new(target),
                values,
                left,
                descending,
            });
        }
        if let (Type::Tuple { elems, .. }, Value::Tuple(values)) = (normalized.as_ref(), &value) {
            if elems.len() != values.len() {
                return Err(fail());
            }
            let Value::Tuple(values) = value else {
                unreachable!()
            };
            return self
                .conform_values(values, elems.iter(), receiver, depth + 1, span)
                .map(Value::Tuple);
        }
        if let Value::Record { owner, fields } = &value {
            if source.type_id(ty, receiver) == Some(*owner) && source.derived_base(*owner).is_some()
            {
                return self.derived_value(*owner, fields.clone(), depth + 1, span);
            }
            if let Some((_, types)) = source
                .structure_fields(ty, receiver)
                .filter(|(declared, _)| declared == owner)
            {
                if fields.len() != types.len() {
                    return Err(fail());
                }
                return Ok(Value::Record {
                    owner: *owner,
                    fields: self.conform_values(
                        fields.clone(),
                        types.iter(),
                        Some(*owner),
                        depth + 1,
                        span,
                    )?,
                });
            }
        }
        source
            .bind_value(ty, value, receiver, false)
            .ok_or_else(fail)
    }

    pub(super) fn derived_conversion(
        &mut self,
        target: DefId,
        value: Value,
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        if depth > 64 {
            return Err(NotConstant {
                reason: Reason::RecursionLimit,
                ..fail()
            });
        }
        let source = self.environment.source().ok_or_else(fail)?;
        if let Some(projected) = source.project_derived(&value, target) {
            if let Value::Record { owner, fields } = projected.as_ref() {
                if source.derived_base(*owner).is_some() {
                    return self.derived_value(*owner, fields.clone(), depth + 1, span);
                }
            }
            return Ok(projected.into_owned());
        }
        // A common representation does not make two sibling newtypes convertible.
        let owner = source.value_type(&value).ok_or_else(fail)?;
        if !source.derives_from(target, owner) {
            return Err(fail());
        }
        let base = source.derived_base(target).ok_or_else(fail)?;
        let parent = source.type_id(base, None).ok_or_else(fail)?;
        let value = self.derived_conversion(parent, value, depth + 1, span)?;
        self.derived_value(target, Arc::from([value]), depth + 1, span)
    }

    /// `Byte(200)`, `Row([1, 2])`: a literal has no type of its own, and takes
    /// the one the newtype `target` wraps.
    pub(super) fn wrapped_literal(
        &mut self,
        target: DefId,
        argument: &Expr,
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let source = self.environment.source().ok_or_else(fail)?;
        let structure = source.structure(target).ok_or_else(fail)?;
        let base = (structure.base.as_ref())
            .filter(|_| structure.fields.is_empty() && structure.params.params.is_empty())
            .ok_or_else(fail)?;
        let value = self.declared_expression(argument, base, Some(target), depth + 1)?;
        Ok(Value::Record {
            owner: target,
            fields: Arc::from([value]),
        })
    }

    fn derived_value(
        &mut self,
        owner: DefId,
        fields: Arc<[Value]>,
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        if fields.len() != 1 {
            return Err(fail());
        }
        let source = self.environment.source().ok_or_else(fail)?;
        let base = source.derived_base(owner).ok_or_else(fail)?;
        Ok(Value::Record {
            owner,
            fields: self.conform_values(fields, std::iter::once(base), Some(owner), depth, span)?,
        })
    }

    /// Keep the original allocation unless a nested target changes its labels.
    fn conform_values<'t>(
        &mut self,
        values: Arc<[Value]>,
        types: impl Iterator<Item = &'t Type>,
        receiver: Option<DefId>,
        depth: u32,
        span: Span,
    ) -> Result<Arc<[Value]>, NotConstant> {
        let mut changed: Option<Vec<Value>> = None;
        for (index, (value, ty)) in values.iter().zip(types).enumerate() {
            let bound = self.bind_declared(ty, value.clone(), receiver, depth, span)?;
            let same = match (value, &bound) {
                (
                    Value::Array {
                        values: a,
                        left: al,
                        descending: ad,
                        ..
                    },
                    Value::Array {
                        values: b,
                        left: bl,
                        descending: bd,
                        ..
                    },
                ) => al == bl && ad == bd && Arc::ptr_eq(a, b),
                (Value::Tuple(a), Value::Tuple(b)) => Arc::ptr_eq(a, b),
                (
                    Value::Record {
                        owner: a,
                        fields: af,
                    },
                    Value::Record {
                        owner: b,
                        fields: bf,
                    },
                ) => a == b && Arc::ptr_eq(af, bf),
                (Value::Real(a), Value::Real(b)) => a.to_bits() == b.to_bits(),
                _ => value == &bound,
            };
            if !same && changed.is_none() {
                changed = Some(values[..index].to_vec());
            }
            if let Some(values) = &mut changed {
                values.push(bound);
            }
        }
        Ok(changed.map(Arc::from).unwrap_or(values))
    }

    pub(super) fn aggregate_expression(
        &mut self,
        expression: &Expr,
        declared: Option<&Type>,
        receiver: Option<DefId>,
        depth: u32,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span: expr_span(expression),
            reason: Reason::Unsupported,
        };
        if depth > 64 {
            return Err(NotConstant {
                reason: Reason::RecursionLimit,
                ..fail()
            });
        }
        let source = self.environment.source();
        let normalized = declared.and_then(|ty| source?.normalized_type(ty));
        match expression {
            Expr::StrLit { text, .. } => {
                let (element, index, packed) = match normalized.as_deref() {
                    Some(Type::Indexed {
                        base,
                        index,
                        vector,
                        ..
                    }) => {
                        let element = self.contract(base, receiver, depth + 1)?;
                        if !matches!(element, Ty::Char)
                            && !matches!(&element, Ty::Named(owner, _)
                                if self.environment.enum_type(base, receiver) == Some(*owner))
                        {
                            return Err(fail());
                        }
                        (element, index.as_deref(), *vector)
                    }
                    Some(_) => return Err(fail()),
                    None => (Ty::Char, None, false),
                };
                let count = text.chars().count();
                let (len, left, descending) = self.array_bounds(
                    index,
                    Some(count),
                    packed,
                    depth + 1,
                    expr_span(expression),
                )?;
                if usize::try_from(len).ok() != Some(count) {
                    return Err(fail());
                }
                let mut values = Vec::with_capacity(count);
                for character in text.chars() {
                    values.push(match &element {
                        Ty::Char => Value::Character(character),
                        Ty::Named(owner, _) => self
                            .environment
                            .enum_literal(character, *owner)
                            .ok_or_else(fail)?,
                        _ => return Err(fail()),
                    });
                }
                Ok(Value::Array {
                    element: Arc::new(element),
                    values: values.into(),
                    left,
                    descending,
                })
            }
            Expr::Array { .. } | Expr::Repeat { .. } => {
                // The values written, and how many of it one is.
                let (elems, count) = match expression {
                    Expr::Array { elems, .. } => (elems.as_slice(), None),
                    Expr::Repeat { value, count, .. } => {
                        (std::slice::from_ref(value.as_ref()), Some(count.as_ref()))
                    }
                    _ => unreachable!("matched above"),
                };
                let own = match count {
                    Some(count) => Some(self.array_bounds(
                        Some(count),
                        None,
                        false,
                        depth + 1,
                        expr_span(expression),
                    )?),
                    None => None,
                };
                let length = own.map_or(elems.len(), |(length, ..)| length as usize);
                let (base, index, packed) = match normalized.as_deref() {
                    Some(Type::Indexed {
                        base,
                        index,
                        vector,
                        ..
                    }) => (Some(base.as_ref()), index.as_deref(), *vector),
                    Some(_) => return Err(fail()),
                    None => (None, None, false),
                };
                let (len, left, descending) = match (index, own) {
                    (None, Some(own)) => own,
                    _ => self.array_bounds(
                        index,
                        Some(length),
                        packed,
                        depth + 1,
                        expr_span(expression),
                    )?,
                };
                if usize::try_from(len).ok() != Some(length) {
                    return Err(fail());
                }
                let mut values = elems
                    .iter()
                    .map(|value| match base {
                        Some(ty) => self.declared_expression(value, ty, receiver, depth + 1),
                        None => self.expression(value, None, depth + 1),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if count.is_some() {
                    values = std::iter::repeat_n(values.swap_remove(0), length).collect();
                }
                let element = match base {
                    Some(ty) => self.contract(ty, receiver, depth + 1)?,
                    None => Value::ty(values.first().ok_or_else(fail)?).ok_or_else(fail)?,
                };
                // A packed word's value is its number and a family's its
                // bit pattern, typed by the table.
                let packed = base.is_some_and(|ty| {
                    source.is_some_and(|source| {
                        source
                            .packed_word_index(ty)
                            .is_some_and(|(index, _)| index.is_some())
                            || source.vector_family_index(ty).is_some()
                    })
                });
                if !packed
                    && values
                        .iter()
                        .any(|value| Value::ty(value).as_ref() != Some(&element))
                {
                    return Err(fail());
                }
                Ok(Value::Array {
                    element: Arc::new(element),
                    values: values.into(),
                    left,
                    descending,
                })
            }
            Expr::Tuple { elems, .. } => {
                let types = match normalized.as_deref() {
                    Some(Type::Tuple { elems: types, .. }) if types.len() == elems.len() => {
                        Some(types)
                    }
                    Some(_) => return Err(fail()),
                    None => None,
                };
                Ok(Value::Tuple(
                    elems
                        .iter()
                        .enumerate()
                        .map(|(index, value)| match types {
                            Some(types) => {
                                self.declared_expression(value, &types[index], receiver, depth + 1)
                            }
                            None => self.expression(value, None, depth + 1),
                        })
                        .collect::<Result<Vec<_>, _>>()?
                        .into(),
                ))
            }
            Expr::Construct {
                ty, args, spread, ..
            } => {
                let source = source.ok_or_else(fail)?;
                let mut written = ty.as_ref().or(declared).ok_or_else(fail)?;
                let applied;
                if ty.is_some() {
                    applied = self.instantiated_type(written).ok_or_else(fail)?;
                    written = applied.as_ref();
                }
                // `Pair { .a = 5 }` for a `Pair<integer>` has its arguments.
                if let (None, Some(declared)) =
                    (source.structure_fields(written, receiver), declared)
                {
                    let generic = |ty: &Type| match source.normalized_type(ty)?.as_ref() {
                        Type::Generic { base, .. } => source.type_id(base, receiver),
                        plain => source.type_id(plain, receiver),
                    };
                    if generic(written).is_some() && generic(written) == generic(declared) {
                        written = declared;
                    }
                }
                let (owner, types) = source
                    .structure_fields(written, receiver)
                    .ok_or_else(fail)?;
                let structure = source.structure(owner).ok_or_else(fail)?;
                let previous = spread
                    .as_deref()
                    .map(|value| self.declared_expression(value, written, receiver, depth + 1))
                    .transpose()?;
                if previous.as_ref().is_some_and(|value| !matches!(value, Value::Record { owner: actual, .. } if *actual == owner)) { return Err(fail()); }
                let mut fields = Vec::with_capacity(structure.fields.len());
                let mut used = vec![false; args.len()];
                for (position, (field, field_ty)) in structure.fields.iter().zip(&types).enumerate()
                {
                    let mut selected =
                        args.iter()
                            .enumerate()
                            .filter(|(index, arg)| match &arg.field {
                                Some(name) => name.text == field.name.text,
                                None => *index == position,
                            });
                    let value = if let Some((index, arg)) = selected.next() {
                        if selected.next().is_some() || used[index] {
                            return Err(fail());
                        }
                        used[index] = true;
                        self.declared_expression(
                            arg.value.as_ref().ok_or_else(fail)?,
                            field_ty,
                            Some(owner),
                            depth + 1,
                        )?
                    } else if let Some(Value::Record { fields, .. }) = &previous {
                        fields.get(position).cloned().ok_or_else(fail)?
                    } else {
                        self.default_value(field_ty, Some(owner), depth + 1, expr_span(expression))?
                    };
                    fields.push(value);
                }
                if used.iter().any(|used| !used) {
                    return Err(fail());
                }
                Ok(Value::Record {
                    owner,
                    fields: fields.into(),
                })
            }
            _ => Err(fail()),
        }
    }

    /// A suffixed literal is its `impl Suffix`'s value: `4kB` runs `kB`'s
    /// `suffix(4)`, `1.5scale10` passes `1.5` to a `real` input. A fraction
    /// of an `integer` unit (`1.5ns`) scales the unit's own value exactly,
    /// `1.5 * suffix(1)`, and is not constant unless that is whole.
    pub(super) fn suffix_literal(
        &mut self,
        text: &str,
        symbol: &str,
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let environment = self.environment;
        let source = environment.source().ok_or_else(fail)?;
        let selected = source.suffix_function(symbol).ok_or_else(fail)?;
        self.selected_suffix(text, selected, depth, span)
    }

    /// [`Self::suffix_literal`] of the implementation its caller selected.
    pub(super) fn selected_suffix(
        &mut self,
        text: &str,
        selected: SelectedFunction<'a>,
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let environment = self.environment;
        let source = environment.source().ok_or_else(fail)?;
        let input = selected
            .function
            .params
            .iter()
            .find(|parameter| !parameter.is_self)
            .and_then(|parameter| parameter.ty.as_ref())
            .and_then(|ty| source.type_id(ty, None))
            .ok_or_else(fail)?;
        let digits = text.replace('_', "");
        if input == source.primitive_id("real").ok_or_else(fail)? {
            let value = super::real_literal(&digits).ok_or_else(fail)?;
            return self.invoke_selected(selected, vec![Value::Real(value)], depth + 1, span);
        }
        let Some((whole, fraction)) = digits.split_once('.') else {
            let value = self.environment.literal_value(text).ok_or_else(fail)?;
            return self.invoke_selected(selected, vec![value], depth + 1, span);
        };
        let unit = self.invoke_selected(selected, vec![Value::Integer(1)], depth + 1, span)?;
        let Value::Record { owner, fields } = &unit else {
            return Err(fail());
        };
        let [Value::Integer(per)] = fields.as_ref() else {
            return Err(fail());
        };
        let scale = 10i128
            .checked_pow(u32::try_from(fraction.len()).map_err(|_| fail())?)
            .ok_or_else(fail)?;
        let total = format!("{whole}{fraction}")
            .parse::<i128>()
            .ok()
            .and_then(|mantissa| mantissa.checked_mul(*per))
            .filter(|total| total % scale == 0)
            .ok_or_else(fail)?;
        self.derived_value(
            *owner,
            Arc::from([Value::Integer(total / scale)]),
            depth + 1,
            span,
        )
    }

    /// Write `value` to `target`, a local or a part of one.
    pub(super) fn write_part(
        &mut self,
        target: &Expr,
        value: Value,
        depth: u32,
    ) -> Result<(), NotConstant> {
        let fail = || NotConstant {
            span: expr_span(target),
            reason: Reason::Unsupported,
        };
        match target {
            Expr::Path(path) => {
                let key = self.environment.local_key(path).ok_or_else(fail)?;
                let bindings = &mut self.locals.last_mut().unwrap().bindings;
                let binding = bindings.iter_mut().rev().find(|local| local.key == key);
                binding.ok_or_else(fail)?.value = Some(value);
                Ok(())
            }
            Expr::Index { base, index, .. } => {
                let index = self.expression(index, None, depth + 1)?;
                let whole = self.expression(base, None, depth + 1)?;
                let (whole, elements) = self.elements(base, whole, depth)?;
                let (
                    Some(index),
                    Value::Array {
                        element,
                        values,
                        left,
                        descending,
                    },
                ) = (index.integer(), whole)
                else {
                    return Err(fail());
                };
                let offset = array_offset(index, left, descending).ok_or_else(fail)?;
                let mut values = values.to_vec();
                *values.get_mut(offset).ok_or_else(fail)? = value;
                let whole = Value::Array {
                    element,
                    values: values.into(),
                    left,
                    descending,
                };
                let number = matches!(elements, Elements::Number);
                let mut whole = self.rejoin_elements(elements, whole, expr_span(base))?;
                if let (true, Some(ty)) = (number, self.declared_type(base)) {
                    let word = self.word_of(&ty, depth + 1, expr_span(base))?;
                    if let Some((number, word)) = whole.exact().zip(word) {
                        whole = Value::from_exact(wrap_word(&number, word));
                    }
                }
                self.write_part(base, whole, depth + 1)
            }
            Expr::Field { base, field, .. } => {
                let whole = self.expression(base, None, depth + 1)?;
                let Value::Record { owner, fields } = whole else {
                    return Err(fail());
                };
                let source = self.environment.source().ok_or_else(fail)?;
                let structure = source.structure(owner).ok_or_else(fail)?;
                let mut declared = structure.fields.iter();
                let position = declared.position(|declared| declared.name.text == field.text);
                let mut fields = fields.to_vec();
                *position
                    .and_then(|position| fields.get_mut(position))
                    .ok_or_else(fail)? = value;
                let whole = Value::Record {
                    owner,
                    fields: fields.into(),
                };
                self.write_part(base, whole, depth + 1)
            }
            _ => Err(fail()),
        }
    }

    pub(super) fn project_field(&self, value: Value, field: &Ident) -> Option<Value> {
        let mut value = &value;
        loop {
            match value {
                Value::Tuple(values) => {
                    return values.get(field.text.parse::<usize>().ok()?).cloned()
                }
                Value::Record { owner, fields } => {
                    let source = self.environment.source()?;
                    if let Some(base) = source.derived_base(*owner) {
                        let parent = source.type_id(base, None)?;
                        let [base] = fields.as_ref() else {
                            return None;
                        };
                        if source.value_type(base) != Some(parent) {
                            return None;
                        }
                        value = base;
                        continue;
                    }
                    let position = source
                        .structure(*owner)?
                        .fields
                        .iter()
                        .position(|f| f.name.text == field.text)?;
                    return fields.get(position).cloned();
                }
                _ => return None,
            }
        }
    }
}

/// A string or bit-string literal's element characters, MSB first: a plain
/// string per character, a radix one its digits' bits (`x"A"` is `1010`).
pub(crate) fn literal_bits(expression: &Expr) -> Option<String> {
    match expression {
        Expr::StrLit { text, .. } => Some(text.clone()),
        Expr::BitStrLit { base, digits, .. } if crate::syntax::is_radix_prefix(*base) => {
            let bits = crate::syntax::bits_per_digit(*base) as usize;
            crate::syntax::radix_digits(digits)
                .map(|digit| {
                    let digit = digit.to_digit(crate::syntax::radix_of(*base))?;
                    Some(format!("{digit:0bits$b}"))
                })
                .collect()
        }
        Expr::BitStrLit { digits, .. } => Some(digits.clone()),
        _ => None,
    }
}

/// A bit pattern's characters at `width`: a literal as written, or a family
/// constructor's argument resized (language §3.28): a number's low bits, a
/// string zero-extended or truncated at the left.
fn bits_text(expression: &Expr, width: u32) -> Option<String> {
    let width = width as usize;
    let Expr::Call { args, .. } = expression else {
        return literal_bits(expression).filter(|text| text.chars().count() == width);
    };
    let [argument] = args.as_slice() else {
        return None;
    };
    if let Some(text) = literal_bits(argument) {
        let count = text.chars().count();
        return Some(if count >= width {
            text.chars().skip(count - width).collect()
        } else {
            "0".repeat(width - count) + &text
        });
    }
    let number = match argument {
        Expr::Int { text, .. } => Wide::parse_literal(text)?,
        Expr::Unary { rhs, .. } => match rhs.as_ref() {
            Expr::Int { text, .. } => Wide::parse_literal(text)?.neg(),
            _ => return None,
        },
        _ => return None,
    };
    let words = number.words(u32::try_from(width).ok()?);
    Some(
        (0..width)
            .rev()
            .map(|bit| {
                if words[bit / 64] >> (bit % 64) & 1 == 1 {
                    '1'
                } else {
                    '0'
                }
            })
            .collect(),
    )
}

/// What an indexed value's elements came from (`Interpreter::elements`).
pub(super) enum Elements {
    Array,
    /// A vector family's bit pattern.
    Pattern(DefId),
    /// A packed word's exact number.
    Number,
}

/// A packed word's format: its width and whether it is two's complement.
#[derive(Clone, Copy)]
pub(super) struct Word {
    pub(super) width: u32,
    pub(super) signed: bool,
}

/// The number the bits `"1011"` or `x"FB"` spell beside a value of `peer`'s
/// format: a vector of its kind, as long as the literal.
fn literal_word(literal: &Expr, value: &Wide, peer: Word) -> Option<Wide> {
    let width = u32::try_from(literal_bits(literal)?.chars().count()).ok()?;
    Some(wrap_word(value, Word { width, ..peer }))
}

/// The value of a word's low `width` bits: unsigned, or two's complement.
fn wrap_word(value: &Wide, word: Word) -> Wide {
    value.wrap(word.width, word.signed)
}

/// One operation at a packed format (wrapping; logical shifts, arithmetic
/// for a signed word, that run out at the width) or, with no format, on
/// exact integers. Signed `/` truncates and `%` takes the dividend's sign,
/// as std::bits does.
/// A binary bit string's number (`x"A5"`, `"1010"`), as an unsigned
/// literal. `None` with a metavalue or a don't-care, which no exact integer
/// holds, and for anything that is not a bit string.
pub(super) fn bit_string_number(expression: &Expr) -> Option<Wide> {
    let (prefix, digits) = match expression {
        Expr::BitStrLit { base, digits, .. } => (base.to_string(), digits.as_str()),
        // A plain string is per character, and `_` is a character there.
        Expr::StrLit { text, .. } if !text.contains('_') => (String::new(), text.as_str()),
        _ => return None,
    };
    if digits.is_empty() || digits.contains(['?', '-']) {
        return None;
    }
    let (_, mut words) = crate::syntax::bit_pattern_mask(&format!("{prefix}\"{digits}\""))?;
    // Unsigned: a clear top word above the digits.
    words.push(0);
    Some(Wide::from_words(&words))
}

pub(super) fn word_operation(
    op: &BinOp,
    left: &Wide,
    right: &Wide,
    word: Option<Word>,
) -> Result<Wide, Reason> {
    let value = match op {
        BinOp::Add => left.add(right),
        BinOp::Sub => left.sub(right),
        BinOp::Mul => left.mul(right),
        BinOp::Div | BinOp::Rem => match left.div_rem(right) {
            Some((quotient, remainder)) => {
                if matches!(op, BinOp::Div) {
                    quotient
                } else {
                    remainder
                }
            }
            None => return Err(Reason::DivisionByZero),
        },
        BinOp::Shl | BinOp::Shr => {
            let shift = right
                .to_i128()
                .and_then(|shift| u32::try_from(shift).ok())
                // Total for a word, as `std::bits` has it: a negative count
                // shifts everything out, as one past the width does.
                .or(word.map(|word| word.width))
                .ok_or(Reason::InvalidShift)?;
            match (op, word) {
                // Shifted out entirely: zero, or a signed word's sign.
                (BinOp::Shl, Some(word)) if shift >= word.width => Wide::zero(),
                (BinOp::Shr, Some(word)) => left.shr(shift.min(word.width)),
                (BinOp::Shl, _) if shift > MAX_BITS => return Err(Reason::Overflow),
                (BinOp::Shl, _) => left.shl(shift),
                _ => left.shr(shift),
            }
        }
        BinOp::And => left.and(right),
        BinOp::Or => left.or(right),
        _ => return Err(Reason::Unsupported),
    };
    match word {
        Some(word) => Ok(wrap_word(&value, word)),
        None if value.bits() > MAX_BITS => Err(Reason::Overflow),
        None => Ok(value),
    }
}

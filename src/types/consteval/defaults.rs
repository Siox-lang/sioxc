//! Typed defaults reuse ordinary source calls and aggregate value contracts.

use super::*;

impl<'a> Interpreter<'a> {
    pub(super) fn default_value(
        &mut self,
        ty: &Type,
        receiver: Option<DefId>,
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = |reason| NotConstant { span, reason };
        if depth > 64 {
            return Err(fail(Reason::RecursionLimit));
        }
        let source = self
            .environment
            .source()
            .ok_or_else(|| fail(Reason::Unsupported))?;
        let ty = self
            .instantiated_type(ty)
            .ok_or_else(|| fail(Reason::Unsupported))?;
        let normalized = source
            .normalized_type(&ty)
            .ok_or_else(|| fail(Reason::Unsupported))?;
        if let Some(value) = self.vector_default(&normalized, receiver, depth, span)? {
            return Ok(value);
        }
        if let Some(base) = source.ranged_base(&normalized) {
            return match self.range_start(&normalized, depth)? {
                Some(start) => Ok(Value::Integer(start)),
                None => self.default_value(&base, receiver, depth + 1, span),
            };
        }
        match normalized.as_ref() {
            Type::Indexed {
                base,
                index,
                vector,
                ..
            } => {
                let (len, left, descending) =
                    self.array_bounds(index.as_deref(), Some(0), *vector, depth + 1, span)?;
                let element = Arc::new(self.contract(base, receiver, depth + 1)?);
                let mut values = Vec::new();
                if len != 0 {
                    let len = usize::try_from(len).map_err(|_| fail(Reason::Unsupported))?;
                    let value = self.default_value(base, receiver, depth + 1, span)?;
                    values
                        .try_reserve_exact(len)
                        .map_err(|_| fail(Reason::Unsupported))?;
                    // shortcut: constant arrays are dense; add shared repeat storage for large defaults.
                    values.resize(len, value);
                }
                return Ok(Value::Array {
                    element,
                    values: values.into(),
                    left,
                    descending,
                });
            }
            Type::Tuple { elems, .. } => {
                return Ok(Value::Tuple(
                    elems
                        .iter()
                        .map(|ty| self.default_value(ty, receiver, depth + 1, span))
                        .collect::<Result<Vec<_>, _>>()?
                        .into(),
                ));
            }
            _ => {}
        }
        // `Option<unsigned<8>>`, or a tuple's struct, by the type applied.
        let applied = match normalized.as_ref() {
            Type::Generic { base, .. } => base.as_ref(),
            plain => plain,
        };
        let owner = source
            .type_id(applied, receiver)
            .ok_or_else(|| fail(Reason::Unsupported))?;
        if let Some(selected) = source.default_function(owner).map_err(fail)? {
            return self.invoke_selected(selected, vec![], depth + 1, span);
        }
        if Some(owner) == source.primitive_id("integer") {
            return Ok(Value::Integer(0));
        }
        if Some(owner) == source.primitive_id("natural") {
            return Ok(Value::Natural(0));
        }
        if Some(owner) == source.primitive_id("real") {
            return Ok(Value::Real(0.0));
        }
        if Some(owner) == source.primitive_id("Char") {
            return Ok(Value::Character('\0'));
        }
        if let Some(value) = source.first_variant(owner) {
            return Ok(value);
        }
        if let Some(base) = source.derived_base(owner) {
            let value = self.default_value(base, Some(owner), depth + 1, span)?;
            return Ok(Value::Record {
                owner,
                fields: Arc::from([value]),
            });
        }
        let (owner, types) = source
            .structure_fields(&normalized, receiver)
            .ok_or_else(|| fail(Reason::Unsupported))?;
        let fields = types
            .iter()
            .map(|ty| self.default_value(ty, Some(owner), depth + 1, span))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Value::Record {
            owner,
            fields: fields.into(),
        })
    }

    /// What a signal of a sized vector type starts at when nothing
    /// initializes it: zero, or the element's default where an element has no
    /// `'0'`. `None` for any other type.
    fn vector_default(
        &mut self,
        ty: &Type,
        receiver: Option<DefId>,
        depth: u32,
        span: Span,
    ) -> Result<Option<Value>, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let source = self.environment.source().ok_or_else(fail)?;
        if matches!(source.packed_word_index(ty), Some((Some(_), _))) {
            return Ok(Some(Value::Integer(0)));
        }
        let Some((family, index)) = source.vector_family_index(ty) else {
            return Ok(None);
        };
        let element = source.family_element_type(family).ok_or_else(fail)?;
        let zero = source
            .family_element(family)
            .and_then(|element| self.environment.enum_literal('0', element));
        let value = match zero {
            Some(zero) => zero,
            None => self.default_value(&element, receiver, depth + 1, span)?,
        };
        let (len, left, descending) =
            self.array_bounds(Some(&index), None, true, depth + 1, span)?;
        let element = Arc::new(self.contract(&element, receiver, depth + 1)?);
        let values = vec![value; usize::try_from(len).map_err(|_| fail())?];
        Ok(Some(Value::Record {
            owner: family,
            fields: Arc::from([Value::Array {
                element,
                values: values.into(),
                left,
                descending,
            }]),
        }))
    }

    /// The value nearest zero of a ranged `integer` that leaves zero out, as
    /// [`crate::ir::range_start`] gives a signal.
    fn range_start(&mut self, ty: &Type, depth: u32) -> Result<Option<i128>, NotConstant> {
        let Type::Generic { args, .. } = ty else {
            return Ok(None);
        };
        let [GenericArg::Positional(Expr::Range { lo, hi, .. })] = args.as_slice() else {
            return Ok(None);
        };
        let mut bound = |bound: &Expr| {
            let value = self.expression(bound, None, depth + 1)?;
            Ok(match value {
                Value::Integer(value) => Some(value),
                Value::Natural(value) => Some(i128::from(value)),
                _ => None,
            })
        };
        let (Some(left), Some(right)) = (bound(lo)?, bound(hi)?) else {
            return Ok(None);
        };
        let (low, high) = (left.min(right), left.max(right));
        Ok(Some(if low > 0 { low } else { high.min(0) }))
    }
}

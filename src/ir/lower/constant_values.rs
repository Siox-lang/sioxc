//! Borrow identity-selected phase facts for the shared typed interpreter.

use super::*;
use crate::resolve::DefKind;
use crate::types::consteval::{self, Environment, Value};

impl Lowering<'_> {
    /// Consume the interpreter's checked value, rather than re-lowering its AST.
    pub(super) fn fold_typed_constant(
        &mut self,
        owner: DefId,
        declaration: &ast::ConstDecl,
        scope: &HashMap<String, i64>,
    ) -> bool {
        let Some(value) = eval_declared_const(declaration, scope, &self.free_fns) else {
            return false;
        };
        // A table of constants keeps the elements of a packed array apart.
        let stored = self.source_layout(&declaration.ty, scope);
        let mut layout = stored.spread();
        // A bit pattern only from a written one (`"10XZ"`, `Word<4>(10)`): a
        // family value a conversion body built (`ufixed(3)`) is not the
        // declared format's (#706).
        let bits = self.free_fns.constant_source().bits_constant(declaration);
        let Some(materialized) = self.materialize_constant(&value, &mut layout, bits) else {
            return false;
        };
        let mut words = Vec::new();
        match &materialized {
            Val::Scalar(materialized) => match materialized {
                // A signed word's narrow value is its number, not its bits.
                Expr::Const(_)
                    if matches!(layout.kind, LayoutKind::Packed { signed: true, .. }) =>
                {
                    if let Some(word) = value.integer().and_then(|v| i64::try_from(v).ok()) {
                        words.push((String::new(), word));
                    }
                }
                Expr::Const(word) => {
                    // An enum's word is the number its source gives it.
                    let enumeration = self.constant_enum(&value);
                    let signed = enumeration.is_some()
                        || matches!(
                            layout.kind,
                            LayoutKind::Scalar {
                                domain: ScalarDomain::Integer,
                                ..
                            }
                        );
                    let word = enumeration.map_or(*word, |owner| self.number_of(owner, *word));
                    if signed {
                        words.push((String::new(), word as i64));
                    } else if let Ok(word) = i64::try_from(word) {
                        words.push((String::new(), word));
                    }
                }
                // A bit pattern carrying metavalues has no word.
                Expr::Real(_) | Expr::WideConst(_) | Expr::Canonical { .. } => {}
                _ => return false,
            },
            // `insert_const_leaves` records each leaf's word.
            Val::Fields(_) => {}
        }
        for (member, word) in words {
            self.free_fns.constant_words.insert((owner, member), word);
        }
        let span = ast::expr_span(&declaration.value);
        let value = self.bind_value_layout(materialized, layout, span);
        match value {
            Val::Scalar(value) => {
                self.const_values.insert((owner, String::new()), value);
                true
            }
            Val::Fields(fields) => {
                let inserted = self.insert_const_leaves(owner, fields);
                self.insert_const_composites(owner, stored, span);
                inserted
            }
        }
    }

    /// A hardware `let` initializer's power-on planes, low word first, from
    /// the shared evaluator: at the signal's declared type when it has one,
    /// else the bare value (a number sign-extended; the caller truncates).
    /// The second is a bit pattern's codes, the lowest element first (`= M`,
    /// `M` a constant `"10XZ"`), empty when it holds no metavalue.
    pub(super) fn evaluated_init_words(
        &self,
        expression: &ast::Expr,
        ty: Option<&ast::Type>,
    ) -> Option<(Vec<u64>, Vec<u64>)> {
        let typed = ty.and_then(|ty| {
            let value =
                eval_applied_constant(expression, Some(ty), &self.cur_env, &self.free_fns, &[])?;
            let mut layout = self.source_layout(ty, &self.cur_env);
            // Its elements are codes: `evaluated_element_codes`.
            if layout.is_packed_array() {
                return None;
            }
            let bits = self.free_fns.constant_source().written_bits(ty, expression);
            match self.materialize_constant(&value, &mut layout, bits)? {
                Val::Scalar(Expr::Const(word)) => Some(vec![word]),
                Val::Scalar(Expr::WideConst(words)) => Some(words),
                Val::Scalar(Expr::Real(value)) => Some(vec![value.to_bits()]),
                Val::Scalar(pattern) => return self.pattern_planes(&pattern),
                _ => None,
            }
            .map(|words| (words, Vec::new()))
        });
        if typed.is_some() {
            return typed;
        }
        let value = eval_applied_constant(expression, None, &self.cur_env, &self.free_fns, &[])?;
        let words = match value {
            Value::Integer(_) | Value::Wide(_) => value.exact()?.words(64 * 64),
            Value::Natural(value) => vec![value],
            Value::Real(value) => vec![value.to_bits()],
            value => {
                let enumeration = self.constant_enum(&value);
                let word = self.free_fns.constant_source().word(value)? as u64;
                vec![match enumeration {
                    Some(owner) => self.code_of(owner, word)?,
                    None => word,
                }]
            }
        };
        Some((words, Vec::new()))
    }

    /// The value `expression` has as an initializer of type `ty`, a leaf for
    /// each scalar or vector in it.
    pub(super) fn evaluated_initializer(
        &self,
        expression: &ast::Expr,
        ty: &ast::Type,
    ) -> Option<Val> {
        let value =
            eval_applied_constant(expression, Some(ty), &self.cur_env, &self.free_fns, &[])?;
        let mut layout = self.source_layout(ty, &self.cur_env).spread();
        let bits = self.free_fns.constant_source().written_bits(ty, expression);
        self.materialize_constant(&value, &mut layout, bits)
    }

    /// The enum that bounds parameter `name` of the entity being lowered, as
    /// the entity or one of its implementations calls it.
    pub(super) fn parameter_enum(&self, name: &str) -> Option<DefId> {
        let entity = self.lower_stack.last()?;
        let declared = self.free_fns.entity(*entity)?.params.params.iter();
        let implementations = self.impls.get(entity).into_iter().flatten();
        let bound = declared
            .chain(implementations.flat_map(|implementation| &implementation.params.params))
            .find(|parameter| parameter.name.text == name)?
            .bound
            .as_ref()?;
        self.free_fns.constant_source().enum_type(bound, None)
    }

    /// The enum an evaluated scalar is of, through the newtypes around it.
    fn constant_enum(&self, value: &Value) -> Option<DefId> {
        let mut value = value;
        while let Value::Record { owner, fields } = value {
            self.free_fns
                .declarations()
                .structure(*owner)?
                .base
                .as_ref()?;
            let [base] = fields.as_ref() else { return None };
            value = base;
        }
        value.enum_owner()
    }

    /// A materialized bit pattern's planes: its value words and its explicit
    /// companion's codes, lowest first (`LoweredConstant::bits`), through the
    /// layout boundary and low-aligned slice a bound constant leaf adds (the
    /// caller cuts both planes to the leaf's width). `None` for anything else.
    pub(super) fn pattern_planes(&self, value: &Expr) -> Option<(Vec<u64>, Vec<u64>)> {
        let Expr::Canonical { value: id, .. } = value else {
            return None;
        };
        let (mut node, mut explicit) = (*id, None);
        let words = {
            let arena = self.source_values.borrow();
            loop {
                explicit = explicit.or_else(|| arena.explicit_meta.get(&node).cloned());
                node = match arena.ir.values[node.0 as usize].kind {
                    ProcessValueKind::RawResize { operand } => operand,
                    ProcessValueKind::BitSlice { base, low: 0, .. } => base,
                    _ => break,
                };
            }
            match &arena.ir.values[node.0 as usize].kind {
                ProcessValueKind::Number(ProcessNumber::Integer(words)) => words.clone(),
                _ => return None,
            }
        };
        let explicit = explicit?;
        let codes = self.element_codes(&explicit.meta, explicit.elements)?;
        Some((words, codes))
    }

    pub(super) fn materialize_constant(
        &self,
        value: &Value,
        layout: &mut SourceLayout,
        bits: bool,
    ) -> Option<Val> {
        materialize_value(
            value,
            layout,
            &self.free_fns,
            &mut LoweredConstant(self, bits),
        )
    }
}

/// Two consumers share checked source shapes, not independent AST evaluators.
pub(super) trait ConstantTarget {
    type Output;

    fn scalar(
        &mut self,
        value: &Value,
        layout: &SourceLayout,
        number: ProcessNumber,
    ) -> Option<Self::Output>;

    fn aggregate(
        &mut self,
        value: &Value,
        layout: &SourceLayout,
        fields: Vec<Self::Output>,
    ) -> Option<Self::Output>;

    /// A vector family's bit pattern by its element characters, MSB first
    /// (`"10XZ"`): metavalues keep their discriminants.
    fn bits(
        &mut self,
        _value: &Value,
        _layout: &SourceLayout,
        _text: &str,
    ) -> Option<Self::Output> {
        None
    }

    /// A vector family's value by its elements' codes, MSB first, where they
    /// have no characters (`States([State::Idle, State::Run])`).
    fn codes(&mut self, _layout: &SourceLayout, _codes: Vec<u64>) -> Option<Self::Output> {
        None
    }
}

pub(super) fn materialize_value<T: ConstantTarget>(
    value: &Value,
    layout: &mut SourceLayout,
    functions: &FunctionIndex<'_>,
    target: &mut T,
) -> Option<T::Output> {
    let original = value;
    let mut value = value;
    // A newtype changes identity, not its base's physical representation.
    while let Value::Record { owner, fields } = value {
        let declaration = functions.declarations().structure(*owner)?;
        if declaration.base.is_none() {
            break;
        }
        if !declaration.fields.is_empty() {
            return None;
        }
        let [base] = fields.as_ref() else { return None };
        value = base;
    }
    let number = match (value, &mut layout.kind) {
        (
            Value::Integer(value),
            LayoutKind::Scalar {
                domain: ScalarDomain::Integer,
                ..
            },
        ) => ProcessNumber::Integer(vec![i64::try_from(*value).ok()? as u64]),
        (
            Value::Natural(value),
            LayoutKind::Scalar {
                domain: ScalarDomain::Natural,
                ..
            },
        ) => ProcessNumber::Integer(vec![*value]),
        (
            Value::Real(value),
            LayoutKind::Scalar {
                domain: ScalarDomain::Real,
                ..
            },
        ) => ProcessNumber::Real(value.to_bits()),
        // A packed word's bits, low word first, already wrapped at its width:
        // a signed word's negative value is its two's complement.
        (Value::Integer(_) | Value::Wide(_), LayoutKind::Packed { width, signed, .. }) => {
            let value = value.exact()?;
            // The interpreter already wrapped it: a value that does not
            // round-trip through the word is not this word's.
            if value.wrap(*width, *signed) != value {
                return None;
            }
            ProcessNumber::Integer(value.words(*width))
        }
        (
            Value::Character(value),
            LayoutKind::Scalar {
                domain: ScalarDomain::Character,
                ..
            },
        ) => ProcessNumber::Integer(vec![u64::from(u32::from(*value))]),
        (
            Value::Enum { .. } | Value::Variant { .. },
            LayoutKind::Scalar {
                domain: ScalarDomain::Enum(_),
                ..
            },
        ) => {
            // An enum is stored as its code, not as the source's number.
            let number = functions.constant_source().word(value.clone())? as u64;
            ProcessNumber::Integer(vec![functions.enum_code(value.enum_owner()?, number)?])
        }
        (
            Value::Record {
                owner,
                fields: values,
            },
            LayoutKind::Struct { fields, .. },
        ) => {
            let declaration = functions.declarations().structure(*owner)?;
            if declaration.fields.len() != values.len() || fields.len() != values.len() {
                return None;
            }
            let values = declaration
                .fields
                .iter()
                .zip(values.iter())
                .zip(fields)
                .map(|((declaration, value), field)| {
                    if declaration.name.text != field.name {
                        return None;
                    }
                    materialize_value(value, &mut field.layout, functions, target)
                })
                .collect::<Option<Vec<_>>>()?;
            return target.aggregate(original, layout, values);
        }
        (Value::Tuple(values), LayoutKind::Struct { fields, .. }) => {
            if values.len() != fields.len() {
                return None;
            }
            let values = values
                .iter()
                .zip(fields)
                .enumerate()
                .map(|(index, (value, field))| {
                    if field.name != index.to_string() {
                        return None;
                    }
                    materialize_value(value, &mut field.layout, functions, target)
                })
                .collect::<Option<Vec<_>>>()?;
            return target.aggregate(original, layout, values);
        }
        (
            Value::Array {
                values,
                left,
                descending,
                ..
            },
            LayoutKind::Array { range, element },
        ) => {
            if range.is_none() {
                let extent = i64::try_from(values.len().checked_sub(1)?).ok()?;
                *range = Some(LayoutRange {
                    left: *left,
                    right: if *descending {
                        left.checked_sub(extent)?
                    } else {
                        left.checked_add(extent)?
                    },
                });
            }
            let range = range.as_ref()?;
            if range.left != *left
                || range.ascending() == *descending
                || range.len()? != u64::try_from(values.len()).ok()?
            {
                return None;
            }
            let values = values
                .iter()
                .map(|value| materialize_value(value, element, functions, target))
                .collect::<Option<Vec<_>>>()?;
            return target.aggregate(original, layout, values);
        }
        // A plain array whose elements share a register: whole codes.
        (Value::Array { .. }, LayoutKind::Packed { family, .. }) if family.is_empty() => {
            let mut spread = layout.spread();
            let LayoutKind::Array { range, element } = &mut spread.kind else {
                return None;
            };
            // An element that is a struct keeps its own arrays joined, as it
            // is stored.
            if let Some(stored) = layout.composite_element() {
                **element = stored.clone();
            }
            let Value::Array {
                values,
                left,
                descending,
                ..
            } = value
            else {
                return None;
            };
            let range = range.as_ref()?;
            if range.left != *left
                || values.len() > 1 && range.ascending() == *descending
                || range.len()? != u64::try_from(values.len()).ok()?
            {
                return None;
            }
            let values = values
                .iter()
                .map(|value| materialize_value(value, element, functions, target))
                .collect::<Option<Vec<_>>>()?;
            return target.aggregate(original, layout, values);
        }
        // A vector family's bit pattern (`Word<4> = "10XZ"`): one element
        // per bit, by its character.
        (Value::Array { values, .. }, LayoutKind::Packed { width, .. }) => {
            if u32::try_from(values.len()).ok()? != *width {
                return None;
            }
            let source = functions.constant_source();
            let text = values
                .iter()
                .map(|element| source.element_character(element))
                .collect::<Option<String>>();
            if let Some(text) = text {
                return target.bits(original, layout, &text);
            }
            let codes = values
                .iter()
                .map(|element| {
                    let number = source.word(element.clone())? as u64;
                    functions.enum_code(element.enum_owner()?, number)
                })
                .collect::<Option<Vec<_>>>()?;
            return target.codes(layout, codes);
        }
        // Packed/open/generic representations retain their existing consumers.
        _ => return None,
    };
    target.scalar(original, layout, number)
}

struct FlatConstant;

impl ConstantTarget for FlatConstant {
    type Output = Val;

    fn scalar(
        &mut self,
        _value: &Value,
        _layout: &SourceLayout,
        number: ProcessNumber,
    ) -> Option<Val> {
        Some(Val::Scalar(match number {
            ProcessNumber::Integer(words) => words_const(words),
            ProcessNumber::Real(bits) => Expr::Real(f64::from_bits(bits)),
        }))
    }

    fn aggregate(
        &mut self,
        _value: &Value,
        layout: &SourceLayout,
        values: Vec<Val>,
    ) -> Option<Val> {
        let mut leaves = Vec::new();
        match &layout.kind {
            LayoutKind::Struct { fields, .. } => {
                for (field, value) in fields.iter().zip(values) {
                    Lowering::prefix_block_value(&field.name, value, &mut leaves);
                }
            }
            LayoutKind::Array {
                range: Some(range), ..
            } => {
                for (offset, value) in values.into_iter().enumerate() {
                    let label = range.label_at(offset)?;
                    Lowering::prefix_block_value(&format!("[{label}]"), value, &mut leaves);
                }
            }
            _ => return None,
        }
        Some(Val::Fields(leaves))
    }
}

/// Hardware constants: a bit pattern's value plane, its metavalues as the
/// value's explicit companion, as a literal's (`literal_with_metavalues`).
struct LoweredConstant<'l, 'a>(&'l Lowering<'a>, bool);

impl ConstantTarget for LoweredConstant<'_, '_> {
    type Output = Val;

    fn scalar(
        &mut self,
        value: &Value,
        layout: &SourceLayout,
        number: ProcessNumber,
    ) -> Option<Val> {
        FlatConstant.scalar(value, layout, number)
    }

    fn aggregate(&mut self, value: &Value, layout: &SourceLayout, values: Vec<Val>) -> Option<Val> {
        FlatConstant.aggregate(value, layout, values)
    }

    fn bits(&mut self, _value: &Value, layout: &SourceLayout, text: &str) -> Option<Val> {
        let element = (self.0.element_owner(layout)).or_else(|| self.0.default_logic());
        let words = self.0.logic_string_words(text, element);
        if !self.1 {
            // A vector nobody wrote is one left at its default.
            let LayoutKind::Packed {
                element_enum: Some(name),
                ..
            } = &layout.kind
            else {
                return None;
            };
            let default = self.0.out.new_defaults.get(name).copied();
            let unset = vec![default.unwrap_or(0); text.chars().count()];
            if words != self.0.element_code_words(unset, element) {
                return None;
            }
        }
        self.planes(layout, words)
    }

    fn codes(&mut self, layout: &SourceLayout, mut codes: Vec<u64>) -> Option<Val> {
        codes.reverse();
        let element = self.0.element_owner(layout);
        self.planes(layout, self.0.element_code_words(codes, element))
    }
}

impl LoweredConstant<'_, '_> {
    /// A vector of these value bits and, where they do not tell its elements,
    /// their codes, the lowest first.
    fn planes(
        &self,
        layout: &SourceLayout,
        (value, codes): (Vec<u64>, Option<Vec<u64>>),
    ) -> Option<Val> {
        let value = words_const(value);
        Some(Val::Scalar(match codes {
            Some(codes) => {
                // As wide as the vector, not as its number (`"X1"` is 1), so
                // that a leaf bound to the vector keeps the codes.
                let explicit = source_values::ExplicitMeta::of(&codes);
                let value =
                    match self
                        .0
                        .bind_value_layout(Val::Scalar(value), layout.clone(), layout.span)
                    {
                        Val::Scalar(value) => value,
                        Val::Fields(_) => return None,
                    };
                self.0.with_metavalues(&value, explicit, layout.span)
            }
            None => value,
        }))
    }
}

pub(super) struct EnumConstants<'l, 'a> {
    lowering: &'l Lowering<'a>,
    results: consteval::OperatorResults,
}

impl<'l, 'a> EnumConstants<'l, 'a> {
    pub(super) fn new(lowering: &'l Lowering<'a>) -> Self {
        Self {
            lowering,
            results: Default::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn owner(&self, key: &str) -> Option<DefId> {
        let owner = self.lowering.free_fns.enum_key_id(key)?;
        self.lowering.free_fns.enum_members(owner)?;
        Some(owner)
    }

    pub(super) fn predicate(
        &self,
        function: &ast::FnDecl,
        owner: DefId,
        value: u64,
    ) -> Option<bool> {
        self.evaluate(function, owner, value, None)
            .and_then(|result| self.condition_value(&result))
    }

    pub(super) fn enumeration(
        &self,
        function: &ast::FnDecl,
        owner: DefId,
        left: u64,
        right: Option<u64>,
    ) -> Option<u64> {
        match self.evaluate(function, owner, left, right) {
            Some(Value::Enum {
                owner: actual,
                discriminant,
            }) if owner == actual => Some(discriminant),
            _ => None,
        }
    }

    pub(super) fn binary(
        &self,
        functions: &[(
            &ast::FnDecl,
            Option<crate::ir::OperatorInput>,
            &ast::ImplDecl,
        )],
        owner: DefId,
        left: u64,
        right: u64,
    ) -> Option<u64> {
        let values = [
            Value::Enum {
                owner,
                discriminant: left,
            },
            Value::Enum {
                owner,
                discriminant: right,
            },
        ];
        let mut matching = functions
            .iter()
            .filter_map(|(function, _, _)| self.matches(function, &values).then_some(*function));
        let function = matching.next()?;
        if matching.next().is_some() {
            return None;
        }
        self.enumeration(function, owner, left, Some(right))
    }

    fn evaluate(
        &self,
        function: &ast::FnDecl,
        owner: DefId,
        left: u64,
        right: Option<u64>,
    ) -> Option<Value> {
        let mut values = vec![Value::Enum {
            owner,
            discriminant: left,
        }];
        values.extend(right.map(|discriminant| Value::Enum {
            owner,
            discriminant,
        }));
        if !self.matches(function, &values) {
            return None;
        }
        let value = consteval::evaluate_function(function, values, self, 0);
        self.stored(value.ok()?)
    }

    fn stored(&self, value: Value) -> Option<Value> {
        if let Value::Variant { owner, .. } = value {
            Some(Value::Enum {
                owner,
                discriminant: self.lowering.free_fns.constant_source().word(value)? as u64,
            })
        } else {
            Some(value)
        }
    }

    fn primitive_type(&self, ty: &ast::Type, name: &str) -> bool {
        let Some(ty) = self.lowering.free_fns.declarations().normalize_type(ty) else {
            return false;
        };
        let ast::Type::Path(path) = ty.as_ref() else {
            return false;
        };
        self.lowering
            .resolved
            .resolved(path.span)
            .and_then(|id| self.lowering.resolved.def(id))
            .is_some_and(|definition| {
                definition.kind == DefKind::Builtin && definition.name == name
            })
    }

    fn supported_type(&self, ty: &ast::Type, receiver: Option<DefId>) -> bool {
        self.enum_type(ty, receiver).is_some()
            || self.primitive_type(ty, "integer")
            || self.primitive_type(ty, "Char")
    }

    fn supported_function(&self, function: &ast::FnDecl, receiver: Option<DefId>) -> bool {
        function.generics.params.is_empty()
            && function
                .ret
                .as_ref()
                .is_some_and(|ty| self.supported_type(ty, receiver))
            && function.params.iter().all(|parameter| {
                parameter.is_self
                    || parameter
                        .ty
                        .as_ref()
                        .is_some_and(|ty| self.supported_type(ty, receiver))
            })
    }

    fn matches(&self, function: &ast::FnDecl, values: &[Value]) -> bool {
        let receiver = values.first().and_then(|value| value.enum_owner());
        self.supported_function(function, receiver)
            && function.params.len() == values.len()
            && function
                .params
                .iter()
                .zip(values)
                .all(|(parameter, value)| {
                    if parameter.is_self {
                        return true;
                    }
                    let Some(ty) = &parameter.ty else {
                        return false;
                    };
                    match value {
                        Value::Enum { owner, .. } | Value::Variant { owner, .. } => {
                            self.enum_type(ty, receiver) == Some(*owner)
                        }
                        Value::Integer(_) => self.primitive_type(ty, "integer"),
                        Value::Character(_) => self.primitive_type(ty, "Char"),
                        Value::Natural(_)
                        | Value::Wide(_)
                        | Value::Real(_)
                        | Value::Array { .. }
                        | Value::Record { .. }
                        | Value::Tuple(_) => false,
                    }
                })
    }
}

impl Environment for EnumConstants<'_, '_> {
    fn operator_results(&self) -> Option<&consteval::OperatorResults> {
        Some(&self.results)
    }

    fn source(&self) -> Option<consteval::Source<'_, '_>> {
        Some(self.lowering.free_fns.constant_source())
    }

    fn domain(&self) -> consteval::IntegerDomain {
        consteval::IntegerDomain::NativeWord
    }

    fn function(&self, callee: &ast::Expr) -> Option<&ast::FnDecl> {
        let function = self.lowering.free_fns.get(callee)?;
        self.supported_function(function, None).then_some(function)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_constant_materialization_keeps_written_ranges_and_real_bits() {
        let resolved = Resolved::default();
        let functions = FunctionIndex::new(&resolved);
        let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
        let element = SourceLayout {
            span,
            kind: LayoutKind::Scalar {
                width: 64,
                domain: ScalarDomain::Integer,
                nominal: None,
                owner: None,
                value_range: None,
            },
        };
        let value = Value::Array {
            element: std::sync::Arc::new(crate::types::Ty::Integer),
            values: std::sync::Arc::from([Value::Integer(3), Value::Integer(5)]),
            left: 1,
            descending: true,
        };
        let mut layout = SourceLayout {
            span,
            kind: LayoutKind::Array {
                range: Some(LayoutRange { left: 1, right: 0 }),
                element: Box::new(element),
            },
        };
        let Some(Val::Fields(fields)) =
            materialize_value(&value, &mut layout, &functions, &mut FlatConstant)
        else {
            panic!("constant leaves");
        };
        assert_eq!(fields[0].0, "[1]");
        assert_eq!(fields[1].0, "[0]");
        assert!(matches!(&fields[0].1, Expr::Const(3)));
        assert!(matches!(&fields[1].1, Expr::Const(5)));
        let LayoutKind::Array { range, .. } = &mut layout.kind else {
            unreachable!()
        };
        *range = Some(LayoutRange { left: 0, right: 1 });
        assert!(
            materialize_value(&value, &mut layout, &functions, &mut FlatConstant).is_none(),
            "equal widths do not make different labels/directions the same layout"
        );

        let bits = 0x7ff8_0000_0000_0007;
        let mut layout = SourceLayout {
            span,
            kind: LayoutKind::Scalar {
                width: 64,
                domain: ScalarDomain::Real,
                nominal: None,
                owner: None,
                value_range: None,
            },
        };
        let Some(Val::Scalar(Expr::Real(value))) = materialize_value(
            &Value::Real(f64::from_bits(bits)),
            &mut layout,
            &functions,
            &mut FlatConstant,
        ) else {
            panic!("real constant");
        };
        assert_eq!(value.to_bits(), bits);
    }
}

//! Shared constant expression and pure-function interpreter.
//!
//! Bindings and non-integer operators belong to the caller's semantic context;
//! traversal, checked arithmetic and control flow have one implementation.

use crate::diag::Span;
use crate::syntax::ast::{
    expr_span, pattern_span, stmt_span, BinOp, ConstDecl, ElseBranch, Expr, FnDecl, FnParam,
    GenericArg, Ident, IfStmt, ImplDecl, MatchArm, Path, Pattern, Stmt, Type, UnOp,
};

use super::helpers::{unsigned_lit_magnitude, unsigned_lit_text};
use super::Ty;
use crate::resolve::declarations::{AppliedArguments, DeclarationIndex};
use crate::resolve::DefId;
use std::borrow::Cow;
use std::sync::Arc;

mod aggregates;
pub(crate) use aggregates::literal_bits;
mod defaults;
mod source;
mod wide;
mod words;
pub(crate) use source::Source;
pub(crate) use wide::Wide;

/// Width-only packed vectors start at the MSB; ordinary array counts start
/// at zero. Explicit ranges are evaluated separately, in their written order.
pub(crate) fn width_array_labels(count: i64, packed: bool) -> (i64, i64) {
    let last = count.saturating_sub(1).max(0);
    if packed {
        (last, 0)
    } else {
        (0, last)
    }
}

fn array_offset(label: i128, left: i64, descending: bool) -> Option<usize> {
    let left = i128::from(left);
    let offset = if descending {
        left.checked_sub(label)?
    } else {
        label.checked_sub(left)?
    };
    usize::try_from(offset).ok()
}

/// A constant `for` runs at most this many passes, as many as hardware
/// lowering unrolls (`ir::lower::calls`).
const MAX_LOOP_ITERATIONS: u128 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    Unsupported,
    UnknownConstant,
    Overflow,
    DivisionByZero,
    InvalidShift,
    RecursionLimit,
    ArityMismatch,
    /// A check in it fails (`error!("..")`), with its message.
    Stopped(&'static str),
}

impl Reason {
    /// Why a value is not constant, as the end of a sentence about it.
    pub(crate) fn problem(self) -> std::borrow::Cow<'static, str> {
        let problem = match self {
            Self::Stopped(message) => return format!("stops: {message}").into(),
            Self::Overflow => "leaves the range of its number",
            Self::DivisionByZero => "divides by zero",
            Self::InvalidShift => "shifts by its number's width or more",
            Self::RecursionLimit => "calls a function that does not return in time",
            Self::Unsupported | Self::UnknownConstant | Self::ArityMismatch => {
                "is known only when the design runs"
            }
        };
        problem.into()
    }

    /// What stops the test that computes the value, where that is why it has
    /// none.
    pub(crate) fn failure(self) -> Option<&'static str> {
        match self {
            Self::DivisionByZero => Some("division by zero"),
            Self::Stopped(message) => Some(message),
            _ => None,
        }
    }

    /// The failure of `assert(condition, message, ..)`. A reason is copied
    /// about while values are tried, so each message of the source is kept,
    /// once.
    fn stopped(arguments: &[Expr]) -> Self {
        Self::stopped_by(match arguments {
            [_, Expr::StrLit { text, .. }] => text.as_str(),
            _ => "a check fails",
        })
    }

    fn stopped_by(message: &str) -> Self {
        thread_local! {
            static MESSAGES: std::cell::RefCell<std::collections::HashSet<&'static str>> =
                std::cell::RefCell::default();
        }
        Self::Stopped(MESSAGES.with_borrow_mut(|known| match known.get(message) {
            Some(known) => known,
            None => {
                let kept: &'static str = Box::leak(message.into());
                known.insert(kept);
                kept
            }
        }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NotConstant {
    pub span: Span,
    pub reason: Reason,
}

/// The checker's wider analysis domain is not a packed-value width limit.
/// NativeWord retains the existing kernel integer ABI's checked intermediates.
#[derive(Clone, Copy)]
pub(crate) enum IntegerDomain {
    Analysis,
    NativeWord,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RangeOrder {
    Forward,
    Reversed,
    Unordered,
}

impl IntegerDomain {
    fn check(self, value: i128) -> Option<i128> {
        match self {
            Self::Analysis => Some(value),
            Self::NativeWord => i64::try_from(value).ok().map(i128::from),
        }
    }

    fn bits(self) -> u32 {
        match self {
            Self::Analysis => i128::BITS,
            Self::NativeWord => i64::BITS,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Integer(i128),
    /// An exact integer outside `i128`, such as a wide packed word's number.
    /// A number that fits is always an `Integer`.
    Wide(Wide),
    Natural(u64),
    Real(f64),
    Character(char),
    Enum {
        owner: DefId,
        discriminant: u64,
    },
    /// Source member identity is usable before its physical encoding is known.
    Variant {
        owner: DefId,
        variant: DefId,
    },
    Array {
        element: Arc<Ty>,
        values: Arc<[Value]>,
        left: i64,
        descending: bool,
    },
    Record {
        owner: DefId,
        /// Declaration order plus the nominal owner identifies a field.
        fields: Arc<[Value]>,
    },
    Tuple(Arc<[Value]>),
}

impl Value {
    pub(crate) fn ty(&self) -> Option<Ty> {
        Some(match self {
            Value::Integer(_) | Value::Wide(_) => Ty::Integer,
            Value::Natural(_) => Ty::Natural,
            Value::Real(_) => Ty::Real,
            Value::Character(_) => Ty::Char,
            Value::Enum { owner, .. }
            | Value::Variant { owner, .. }
            | Value::Record { owner, .. } => Ty::named(*owner),
            Value::Tuple(values) => Ty::Tuple(values.iter().map(Value::ty).collect::<Option<_>>()?),
            Value::Array {
                element,
                values,
                left,
                descending,
            } => Ty::Array {
                elem: Box::new(element.as_ref().clone()),
                len: u32::try_from(values.len()).ok()?,
                family: None,
                low: if *descending {
                    left.checked_sub(i64::try_from(values.len().checked_sub(1)?).ok()?)?
                } else {
                    *left
                },
            },
        })
    }

    pub(crate) fn integer(&self) -> Option<i128> {
        match self {
            Self::Integer(value) => Some(*value),
            _ => None,
        }
    }

    /// An integer's exact number, whatever its size.
    pub(crate) fn exact(&self) -> Option<Wide> {
        match self {
            Self::Integer(value) => Some(Wide::from_i128(*value)),
            Self::Wide(value) => Some(value.clone()),
            _ => None,
        }
    }

    /// The integer holding an exact number.
    pub(crate) fn from_exact(value: Wide) -> Self {
        match value.to_i128() {
            Some(value) => Self::Integer(value),
            None => Self::Wide(value),
        }
    }

    pub(crate) fn enum_owner(&self) -> Option<DefId> {
        match self {
            Self::Enum { owner, .. } | Self::Variant { owner, .. } => Some(*owner),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LocalKey<'a> {
    Definition(DefId),
    Name(&'a str),
}

pub(crate) enum Binding<'a> {
    Value(Value),
    Expression(&'a Expr),
    TypedExpression { value: &'a Expr, ty: &'a Type },
}

pub(crate) struct SelectedFunction<'a> {
    function: &'a FnDecl,
    implementation: Option<&'a ImplDecl>,
    applied: Option<AppliedArguments<'a>>,
}

impl<'a> SelectedFunction<'a> {
    pub(crate) fn is_function(&self, function: &FnDecl) -> bool {
        std::ptr::eq(self.function, function)
    }

    /// An ordinary body is usable only when no source application would be lost.
    pub(crate) fn closed_body(&self) -> Option<(&'a FnDecl, Option<&'a ImplDecl>)> {
        if self
            .applied
            .as_ref()
            .is_some_and(|applied| !applied.is_empty())
        {
            return None;
        }
        Some((self.function, self.implementation))
    }
}

/// An integer literal's exact value, as every stage reads a number.
pub(crate) fn literal_number(text: &str) -> Option<i128> {
    i128::try_from(unsigned_lit_magnitude(text)?).ok()
}

/// What operators on two enum values gave, for an environment that evaluates
/// many expressions over the same few values (`Environment::operator_results`):
/// by operator and operands.
pub(crate) type OperatorResults =
    std::cell::RefCell<crate::diag::FastMap<(std::mem::Discriminant<BinOp>, [EnumKey; 2]), Value>>;

/// An enum value by its owner, and its variant or its number.
type EnumKey = (DefId, Result<DefId, u64>);

fn enum_key(value: &Value) -> Option<EnumKey> {
    match value {
        Value::Enum {
            owner,
            discriminant,
        } => Some((*owner, Err(*discriminant))),
        Value::Variant { owner, variant } => Some((*owner, Ok(*variant))),
        _ => None,
    }
}

/// A stage supplies declaration identities and bound values without upward
/// dependencies. Unsupported operations remain unknown, never fabricated.
pub(crate) trait Environment {
    fn source(&self) -> Option<Source<'_, '_>> {
        None
    }

    fn operator_results(&self) -> Option<&OperatorResults> {
        None
    }

    fn binding(&self, path: &Path) -> Option<Binding<'_>> {
        self.source()?.binding(path)
    }

    fn domain(&self) -> IntegerDomain {
        IntegerDomain::Analysis
    }

    fn literal(&self, text: &str) -> Option<i128> {
        literal_number(text)
    }

    fn literal_value(&self, text: &str) -> Option<Value> {
        if text.contains('.') {
            text.replace('_', "").parse().ok().map(Value::Real)
        } else if let Some(value) = self.literal(text) {
            Some(Value::Integer(value))
        } else {
            // A literal past `i128` is a number too, beyond the native word.
            matches!(self.domain(), IntegerDomain::Analysis)
                .then(|| Wide::parse_literal(text))
                .flatten()
                .map(Value::Wide)
        }
    }

    /// A module constant must not be captured by a caller's same-named local.
    fn local_name<'p>(&self, path: &'p Path) -> Option<&'p str> {
        match path.segments.as_slice() {
            [name] => Some(&name.text),
            _ => None,
        }
    }

    fn local_key<'p>(&self, path: &'p Path) -> Option<LocalKey<'p>> {
        if let Some(source) = self.source() {
            return source.local_key(path);
        }
        self.local_name(path).map(LocalKey::Name)
    }

    fn parameter_key<'p>(&self, parameter: &'p FnParam) -> Option<LocalKey<'p>> {
        if let Some(source) = self.source() {
            return source.parameter_key(parameter);
        }
        if parameter.is_self {
            Some(LocalKey::Name("self"))
        } else {
            parameter
                .name
                .as_ref()
                .map(|name| LocalKey::Name(&name.text))
        }
    }

    fn enum_type(&self, ty: &Type, receiver: Option<DefId>) -> Option<DefId> {
        self.source()?.enum_type(ty, receiver)
    }

    fn declaration_key<'d>(&self, name: &'d Ident) -> Option<LocalKey<'d>> {
        match self.source() {
            Some(source) => source.declaration_key(name),
            None => Some(LocalKey::Name(&name.text)),
        }
    }

    fn enum_literal(&self, ch: char, owner: DefId) -> Option<Value> {
        self.source()?.enum_literal(ch, owner)
    }

    fn unary_value(&self, expression: &Expr, value: &Value) -> Option<Value> {
        if self.source().is_some() {
            return None;
        }
        self.unary(expression, value.integer()?).map(Value::Integer)
    }

    fn binary_value(&self, expression: &Expr, left: &Value, right: &Value) -> Option<Value> {
        if let Some(source) = self.source() {
            return source.binary_value(expression, left, right, false);
        }
        self.binary(expression, left.integer()?, right.integer()?)
            .map(Value::Integer)
    }

    fn condition_value(&self, value: &Value) -> Option<bool> {
        if let Some(source) = self.source() {
            return source.condition_value(value);
        }
        self.condition(value.integer()?)
    }

    fn operator_function(
        &self,
        expression: &Expr,
        left: &Value,
        right: Option<&Value>,
    ) -> Option<SelectedFunction<'_>> {
        self.source()?.operator_function(expression, left, right)
    }

    fn intrinsic_binary_value(
        &self,
        expression: &Expr,
        left: &Value,
        right: &Value,
    ) -> Option<Value> {
        if let Some(source) = self.source() {
            source.binary_value(expression, left, right, true)
        } else {
            self.binary_value(expression, left, right)
        }
    }

    fn condition_function(&self, value: &Value) -> Option<SelectedFunction<'_>> {
        self.source()?.condition_function(value)
    }

    fn method_function(&self, method: &Ident, receiver: &Value) -> Option<SelectedFunction<'_>> {
        self.source()?.method_function(method, receiver)
    }

    fn attribute(&self, _base: &Expr, _attr: &Ident) -> Option<i128> {
        None
    }

    fn function(&self, callee: &Expr) -> Option<&FnDecl> {
        self.source()?.function(callee)
    }

    fn transparent_conversion(&self, callee: &Expr) -> bool {
        self.source()
            .is_some_and(|source| source.transparent_conversion(callee))
    }

    fn convert_value(&self, callee: &Expr, value: Value) -> Option<Value> {
        match self.source() {
            Some(source) => source.convert_value(callee, value),
            None => Some(value),
        }
    }

    fn unary(&self, _expression: &Expr, _value: i128) -> Option<i128> {
        None
    }

    fn binary(&self, _expression: &Expr, _left: i128, _right: i128) -> Option<i128> {
        None
    }

    fn condition(&self, _value: i128) -> Option<bool> {
        None
    }
}

impl Environment for DeclarationIndex<'_> {
    fn source(&self) -> Option<Source<'_, '_>> {
        Some(Source::new(self))
    }

    fn local_name<'p>(&self, path: &'p Path) -> Option<&'p str> {
        DeclarationIndex::local_name(self, path)
    }

    fn local_key<'p>(&self, path: &'p Path) -> Option<LocalKey<'p>> {
        self.local_id(path).map(LocalKey::Definition)
    }

    fn parameter_key<'p>(&self, parameter: &'p FnParam) -> Option<LocalKey<'p>> {
        self.parameter_id(parameter).map(LocalKey::Definition)
    }
}

struct ConstantExpressions<'a, F>(F, std::marker::PhantomData<&'a Expr>);

impl<'a, F: Fn(&Path) -> Option<&'a Expr>> Environment for ConstantExpressions<'a, F> {
    fn binding(&self, path: &Path) -> Option<Binding<'_>> {
        (self.0)(path).map(Binding::Expression)
    }
}

/// Integer analysis with resolver-selected constant declarations. Narrow only
/// at the consumer boundary, retaining the pattern checker's wider domain.
pub(crate) fn integer<'a>(
    expression: &Expr,
    constant: impl Fn(&Path) -> Option<&'a Expr>,
) -> Result<i128, NotConstant> {
    evaluate(
        expression,
        &ConstantExpressions(constant, std::marker::PhantomData),
        0,
    )
}

/// The exact number of closed integer arithmetic, past `i128` too.
/// The `real` a number's literal is, `0x10` too.
pub(crate) fn real_literal(text: &str) -> Option<f64> {
    let digits = text.trim().replace('_', "");
    digits
        .parse::<f64>()
        .ok()
        .or_else(|| unsigned_lit_magnitude(&digits).map(|value| value as f64))
}

pub(crate) fn exact_integer(expression: &Expr) -> Option<Wide> {
    let environment = ConstantExpressions(|_: &Path| None, std::marker::PhantomData);
    evaluate_value(expression, &environment, None, 0)
        .ok()?
        .exact()
}

pub(crate) fn evaluate(
    expression: &Expr,
    environment: &dyn Environment,
    depth: u32,
) -> Result<i128, NotConstant> {
    let value = evaluate_value(expression, environment, None, depth)?;
    value.integer().ok_or(NotConstant {
        span: expr_span(expression),
        reason: if matches!(value, Value::Wide(_)) {
            Reason::Overflow
        } else {
            Reason::Unsupported
        },
    })
}

pub(crate) fn evaluate_value(
    expression: &Expr,
    environment: &dyn Environment,
    expected_enum: Option<DefId>,
    depth: u32,
) -> Result<Value, NotConstant> {
    Interpreter {
        environment,
        locals: Vec::new(),
        operators: Vec::new(),
        returned: None,
        wordless: None,
    }
    .expression(expression, expected_enum, depth)
}

/// Evaluate a packed word written anywhere (`unsigned<8>(0)`), at its format.
pub(crate) fn evaluate_word(
    expression: &Expr,
    environment: &dyn Environment,
) -> Result<Value, NotConstant> {
    Interpreter {
        environment,
        locals: Vec::new(),
        operators: Vec::new(),
        returned: None,
        wordless: None,
    }
    .word_expression(expression, 0)
}

/// Evaluate a constant at its declared type boundary, before physical projection.
pub(crate) fn evaluate_constant(
    declaration: &ConstDecl,
    environment: &dyn Environment,
    depth: u32,
) -> Result<Value, NotConstant> {
    evaluate_typed(&declaration.value, &declaration.ty, environment, depth)
}

pub(crate) fn evaluate_typed(
    expression: &Expr,
    ty: &Type,
    environment: &dyn Environment,
    depth: u32,
) -> Result<Value, NotConstant> {
    Interpreter {
        environment,
        locals: Vec::new(),
        operators: Vec::new(),
        returned: None,
        wordless: None,
    }
    .declared_expression(expression, ty, None, depth)
}

/// Query a type's source-defined default without constructing a synthetic call.
pub(crate) fn evaluate_default(
    ty: &Type,
    environment: &dyn Environment,
    depth: u32,
) -> Result<Value, NotConstant> {
    Interpreter {
        environment,
        locals: Vec::new(),
        operators: Vec::new(),
        returned: None,
        wordless: None,
    }
    .default_value(ty, None, depth, crate::syntax::ast::type_span(ty))
}

/// Evaluate control flow without projecting a source Boolean into an integer.
pub(crate) fn evaluate_condition(
    expression: &Expr,
    environment: &dyn Environment,
    depth: u32,
) -> Result<bool, NotConstant> {
    let mut interpreter = Interpreter {
        environment,
        locals: Vec::new(),
        operators: Vec::new(),
        returned: None,
        wordless: None,
    };
    let value = interpreter.expression(expression, None, depth)?;
    interpreter.condition(value, depth, expr_span(expression))
}

/// Compare borrowed bounds through the same source order as a match pattern.
pub(crate) fn evaluate_range_order(
    left: &Expr,
    right: &Expr,
    environment: &dyn Environment,
    expected_enum: Option<DefId>,
    depth: u32,
) -> Result<RangeOrder, NotConstant> {
    let mut interpreter = Interpreter {
        environment,
        locals: Vec::new(),
        operators: Vec::new(),
        returned: None,
        wordless: None,
    };
    let a = interpreter.expression(left, expected_enum, depth)?;
    let b = interpreter.expression(right, expected_enum.or(a.enum_owner()), depth)?;
    interpreter.range_order(&a, &b, expr_span(left).to(expr_span(right)), depth)
}

pub(crate) fn evaluate_value_statements(
    statements: &[Stmt],
    environment: &dyn Environment,
    expected_enum: Option<DefId>,
    depth: u32,
) -> Result<Option<Value>, NotConstant> {
    Interpreter {
        environment,
        locals: Vec::new(),
        operators: Vec::new(),
        returned: None,
        wordless: None,
    }
    .statements(statements, expected_enum, depth)
}

pub(crate) fn evaluate_function(
    function: &FnDecl,
    arguments: Vec<Value>,
    environment: &dyn Environment,
    depth: u32,
) -> Result<Value, NotConstant> {
    Interpreter {
        environment,
        locals: Vec::new(),
        operators: Vec::new(),
        returned: None,
        wordless: None,
    }
    .invoke(function, arguments, depth, function.name.span)
}

/// `text` with the suffix that `function` of `implementation` gives: `4kB`
/// runs its body on `4`, `1.5ns` scales its unit exactly.
pub(crate) fn evaluate_suffix(
    text: &str,
    function: &FnDecl,
    implementation: &ImplDecl,
    environment: &dyn Environment,
    span: Span,
) -> Result<Value, NotConstant> {
    let selected = environment
        .source()
        .and_then(|source| source.selected_impl_function(function, implementation))
        .ok_or(NotConstant {
            span,
            reason: Reason::Unsupported,
        })?;
    Interpreter {
        environment,
        locals: Vec::new(),
        operators: Vec::new(),
        returned: None,
        wordless: None,
    }
    .selected_suffix(text, selected, 0, span)
}

/// The least `time`, where `literal` is the number of it without its minus:
/// one more than the greatest, as `9223372036854775808` is to an `integer`.
pub(crate) fn least_time(literal: &Expr, environment: &dyn Environment) -> Option<Value> {
    let Expr::SuffixLit { text, suffix, span } = literal else {
        return None;
    };
    let source = environment.source()?.on_timeline();
    let selected = source.suffix_function(&suffix.text)?;
    let implementation = selected.implementation?;
    let value = evaluate_suffix(text, selected.function, implementation, &source, *span).ok()?;
    let Value::Record { owner, fields } = value else {
        return None;
    };
    let least = i128::from(i64::MIN);
    (source.resolved().lang_of(owner) == Some("time")
        && matches!(fields.as_ref(), [Value::Integer(count)] if *count == -least))
    .then(|| Value::Record {
        owner,
        fields: Arc::from([Value::Integer(least)]),
    })
}

/// Execute a selected source implementation, retaining Self and trait arguments.
#[cfg(test)]
fn evaluate_impl_function(
    function: &FnDecl,
    implementation: &crate::syntax::ast::ImplDecl,
    arguments: Vec<Value>,
    environment: &dyn Environment,
    depth: u32,
) -> Result<Value, NotConstant> {
    let selected = environment
        .source()
        .and_then(|source| source.selected_impl_function(function, implementation))
        .ok_or(NotConstant {
            span: function.name.span,
            reason: Reason::Unsupported,
        })?;
    Interpreter {
        environment,
        locals: Vec::new(),
        operators: Vec::new(),
        returned: None,
        wordless: None,
    }
    .invoke_selected(selected, arguments, depth, function.name.span)
}

struct LocalBinding<'a> {
    key: LocalKey<'a>,
    value: Option<Value>,
    ty: Option<Cow<'a, Type>>,
}

struct LocalFrame<'a> {
    // A hoisted but uninitialized local must not fall through to a caller binding.
    bindings: Vec<LocalBinding<'a>>,
    receiver: Option<DefId>,
    return_type: Option<&'a Type>,
    applied: Option<AppliedArguments<'a>>,
}

struct Interpreter<'a> {
    environment: &'a dyn Environment,
    locals: Vec<LocalFrame<'a>>,
    operators: Vec<(&'a FnDecl, Option<&'a ImplDecl>)>,
    /// The format of what the last function returned, where its type does not
    /// say it (`-> unsigned`).
    returned: Option<aggregates::Word>,
    /// The operand that is known to hold no packed word, since what it is in
    /// has none: a chain of operators asked it anew at each level.
    wordless: Option<*const Expr>,
}

impl<'a> Interpreter<'a> {
    fn active_operator(&self, selected: &SelectedFunction<'_>) -> bool {
        self.operators.iter().any(|(function, implementation)| {
            std::ptr::eq(*function, selected.function)
                && match (implementation, selected.implementation) {
                    (Some(active), Some(selected)) => std::ptr::eq(*active, selected),
                    (None, None) => true,
                    _ => false,
                }
        })
    }

    fn expression(
        &mut self,
        expression: &Expr,
        expected_enum: Option<DefId>,
        depth: u32,
    ) -> Result<Value, NotConstant> {
        let fail = |reason| NotConstant {
            span: expr_span(expression),
            reason,
        };
        if depth > 64 {
            return Err(fail(Reason::RecursionLimit));
        }
        let environment = self.environment;
        let value = match expression {
            Expr::Int { text, .. } => environment
                .literal_value(text)
                .ok_or_else(|| fail(Reason::Overflow))?,
            Expr::CharLit { ch, .. } => match expected_enum {
                Some(owner) => environment
                    .enum_literal(*ch, owner)
                    .ok_or_else(|| fail(Reason::Unsupported))?,
                None => Value::Character(*ch),
            },
            Expr::Path(path) => match self.path_value(path, depth)? {
                // A packed word already holds its declared width, which is
                // no native integer word: a `signed<65>` reads in full.
                (value, true) => return Ok(value),
                (value, false) => value,
            },
            Expr::Range { lo, hi, .. } => {
                let left = self.expression(lo, None, depth + 1)?;
                let right = self.expression(hi, None, depth + 1)?;
                environment
                    .source()
                    .and_then(|source| source.range_value(left, right))
                    .ok_or_else(|| fail(Reason::Unsupported))?
            }
            Expr::StrLit { .. }
            | Expr::Array { .. }
            | Expr::Repeat { .. }
            | Expr::Tuple { .. }
            | Expr::Construct { .. } => self.aggregate_expression(expression, None, None, depth)?,
            Expr::Field { base, field, .. } => {
                let value = self.expression(base, None, depth + 1)?;
                self.project_field(value, field)
                    .ok_or_else(|| fail(Reason::Unsupported))?
            }
            // A slice of a named table, family pattern or packed word, or of
            // an element or field of one (`TABLE[1..2]`, `W[2..1]`,
            // `T[1][2..1]`, `P.a[2..1]`, `wd()[2..1]`), as IR's constant
            // tables are sliced.
            Expr::Index { base, index, .. }
                if matches!(
                    base.as_ref(),
                    Expr::Path(_) | Expr::Index { .. } | Expr::Field { .. } | Expr::Call { .. }
                ) && matches!(
                    index.as_ref(),
                    Expr::Range { .. } | Expr::PartialRange { .. }
                ) =>
            {
                let value = self.expression(base, None, depth + 1)?;
                let (value, elements) = self.elements(base, value, depth)?;
                let value = self.slice(value, index, depth + 1)?;
                self.rejoin_elements(elements, value, expr_span(expression))?
            }
            Expr::Index { base, index, .. } => {
                let value = self.expression(base, None, depth + 1)?;
                let (value, _) = self.elements(base, value, depth)?;
                let index = self
                    .expression(index, None, depth + 1)?
                    .integer()
                    .ok_or_else(|| fail(Reason::Unsupported))?;
                let Value::Array {
                    values,
                    left,
                    descending,
                    ..
                } = value
                else {
                    return Err(fail(Reason::Unsupported));
                };
                let offset = array_offset(index, left, descending)
                    .ok_or_else(|| fail(Reason::Unsupported))?;
                values
                    .get(offset)
                    .cloned()
                    .ok_or_else(|| fail(Reason::Unsupported))?
            }
            Expr::SysAttr { base, attr, span } => match environment.attribute(base, attr) {
                Some(value) => Value::Integer(value),
                None => self.aggregate_attribute(base, attr, *span, depth + 1)?,
            },
            Expr::Unary {
                op: UnOp::Neg | UnOp::Not,
                rhs,
                ..
            } if self.has_word(rhs) => self.word_expression(expression, depth)?,
            Expr::Binary { lhs, rhs, .. }
                if self.wordless != Some(std::ptr::from_ref(expression))
                    && (self.has_word(lhs) || self.has_word(rhs)) =>
            {
                self.word_expression(expression, depth)?
            }
            // `integer(unsigned<13>(n))`.
            Expr::Call {
                callee,
                type_args,
                args,
                ..
            } if self.constructs_word(callee, type_args, args) => {
                self.word_expression(expression, depth)?
            }
            Expr::Unary { op, rhs, .. } => {
                if matches!(op, UnOp::Neg)
                    && matches!(environment.domain(), IntegerDomain::Analysis)
                    && depth < 64
                    && matches!(rhs.as_ref(), Expr::Int { text, .. }
                        if unsigned_lit_magnitude(text) == Some(i128::MIN.unsigned_abs()))
                {
                    return Ok(Value::Integer(i128::MIN));
                }
                if matches!(op, UnOp::Neg)
                    && matches!(environment.domain(), IntegerDomain::NativeWord)
                    && depth < 64
                    && matches!(rhs.as_ref(), Expr::Int { text, .. }
                        if unsigned_lit_text(text) == Some(i64::MIN.unsigned_abs()))
                {
                    return Ok(Value::Integer(i128::from(i64::MIN)));
                }
                if let (UnOp::Neg, Some(least)) = (op, least_time(rhs, environment)) {
                    return Ok(least);
                }
                let value = self.expression(rhs, None, depth + 1)?;
                if let Some(function) = environment.operator_function(expression, &value, None) {
                    if self.active_operator(&function) {
                        return Err(fail(Reason::Unsupported));
                    }
                    self.operators
                        .push((function.function, function.implementation));
                    let result = self.invoke_selected(
                        function,
                        vec![value],
                        depth + 1,
                        expr_span(expression),
                    );
                    self.operators.pop();
                    result?
                } else {
                    match (op, value) {
                        (UnOp::Neg, Value::Integer(value)) => match value.checked_neg() {
                            Some(value) => Value::Integer(value),
                            None => Value::from_exact(Wide::from_i128(value).neg()),
                        },
                        (UnOp::Neg, Value::Wide(value)) => Value::from_exact(value.neg()),
                        (UnOp::Neg, Value::Real(value)) => Value::Real(-value),
                        (_, value) => environment
                            .unary_value(expression, &value)
                            .ok_or_else(|| fail(Reason::Unsupported))?,
                    }
                }
            }
            Expr::Binary { op, lhs, rhs, .. } => {
                // The typed operand, not the enclosing Bool result, supplies enum literal context.
                let (left, right) = if matches!(
                    lhs.as_ref(),
                    Expr::CharLit { .. } | Expr::StrLit { .. } | Expr::BitStrLit { .. }
                ) || Self::numeric_literal_parts(lhs).is_some()
                {
                    let right = self.expression(rhs, None, depth + 1)?;
                    (self.contextual_expression(lhs, &right, depth + 1)?, right)
                } else {
                    // `lhs` has no word, so neither have its own operands,
                    // unless it compares them.
                    let inner = matches!(lhs.as_ref(), Expr::Binary { op, .. } if !matches!(
                        op,
                        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                    ));
                    self.wordless = inner.then(|| std::ptr::from_ref(lhs.as_ref()));
                    let left = self.expression(lhs, None, depth + 1)?;
                    let right = match self.contextual_expression(rhs, &left, depth + 1) {
                        // `Z != 0 and 4 / Z > 1` does not divide by a zero `Z`.
                        Err(error)
                            if error.reason.failure().is_some()
                                && matches!(op, BinOp::And | BinOp::Or)
                                && (environment.source())
                                    .and_then(|source| source.boolean(matches!(op, BinOp::Or)))
                                    .is_some_and(|decides| decides == left) =>
                        {
                            return Ok(left)
                        }
                        right => right?,
                    };
                    (left, right)
                };
                self.binary(expression, op, left, right, depth)?
            }
            Expr::IfExpr {
                cond, then, els, ..
            } => {
                let value = self.expression(cond, None, depth + 1)?;
                let selected = self.condition(value, depth + 1, expr_span(cond))?;
                self.expression(if selected { then } else { els }, expected_enum, depth + 1)?
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                let value = self.expression(scrutinee, None, depth + 1)?;
                let arm = self
                    .select_arm(arms, &value, expr_span(expression), depth + 1)?
                    .ok_or_else(|| fail(Reason::Unsupported))?;
                self.expression(
                    arm.value_expr().ok_or_else(|| fail(Reason::Unsupported))?,
                    expected_enum,
                    depth + 1,
                )?
            }
            // `assert!` and `error!`, which is one of `false`.
            Expr::Call {
                callee,
                args,
                bang: true,
                ..
            } if matches!(callee.as_ref(), Expr::Path(path) if path.is_name("assert")) => {
                let condition = args.first().ok_or_else(|| fail(Reason::ArityMismatch))?;
                let value = self.expression(condition, None, depth + 1)?;
                if !self.condition(value.clone(), depth + 1, expr_span(condition))? {
                    return Err(fail(Reason::stopped(args)));
                }
                value
            }
            Expr::Call {
                callee,
                type_args,
                args,
                ..
            } => self.call(callee, type_args, args, depth, expr_span(expression))?,
            Expr::SuffixLit {
                text, suffix, span, ..
            } => self.suffix_literal(text, &suffix.text, depth, *span)?,
            _ => return Err(fail(Reason::Unsupported)),
        };
        // A packed word a function returns, an element or a field holds is
        // within its own width, whatever the native word.
        let holds_word = match expression {
            Expr::Call { .. } => self.has_word(expression),
            Expr::Index { .. } | Expr::Field { .. } => self
                .declared_type(expression)
                .is_some_and(|ty| self.is_word_type(&ty)),
            _ => false,
        };
        if holds_word {
            return Ok(value);
        }
        self.checked_value(value, expr_span(expression))
    }

    /// A table's elements from one label to another, in that order and
    /// labelled from the first (`TABLE[1..2]`); an open end is the table's
    /// own (`DOWN[2..]`).
    fn slice(&mut self, value: Value, range: &Expr, depth: u32) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span: expr_span(range),
            reason: Reason::Unsupported,
        };
        let Value::Array {
            element,
            values,
            left,
            descending,
        } = value
        else {
            return Err(fail());
        };
        let last =
            i64::try_from(values.len().checked_sub(1).ok_or_else(fail)?).map_err(|_| fail())?;
        let right = if descending {
            left.checked_sub(last)
        } else {
            left.checked_add(last)
        }
        .ok_or_else(fail)?;
        let (lo, hi) = match range {
            Expr::Range { lo, hi, .. } => (Some(lo.as_ref()), Some(hi.as_ref())),
            Expr::PartialRange { lo, hi, .. } => (lo.as_deref(), hi.as_deref()),
            _ => return Err(fail()),
        };
        let mut bound = |bound: Option<&Expr>, open: i64| match bound {
            Some(bound) => self
                .expression(bound, None, depth)?
                .integer()
                .and_then(|label| i64::try_from(label).ok())
                .ok_or_else(fail),
            None => Ok(open),
        };
        let (first, end) = (bound(lo, left)?, bound(hi, right)?);
        // Both ends inside the table before any label between them is made.
        if [first, end].into_iter().any(|label| {
            array_offset(i128::from(label), left, descending).is_none_or(|at| at >= values.len())
        }) {
            return Err(fail());
        }
        let labels: Vec<i64> = if first <= end {
            (first..=end).collect()
        } else {
            (end..=first).rev().collect()
        };
        let selected = labels
            .into_iter()
            .map(|label| {
                values
                    .get(array_offset(i128::from(label), left, descending)?)
                    .cloned()
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(fail)?;
        Ok(Value::Array {
            element,
            values: selected.into(),
            left: first,
            descending: first > end,
        })
    }

    fn numeric_literal_parts(expression: &Expr) -> Option<(&str, bool)> {
        match expression {
            Expr::Int { text, .. } => Some((text, false)),
            Expr::Unary {
                op: UnOp::Neg, rhs, ..
            } => match rhs.as_ref() {
                Expr::Int { text, .. } => Some((text, true)),
                _ => None,
            },
            _ => None,
        }
    }

    /// A contextual literal is not a signed ABI word before its type is known.
    fn numeric_literal(
        &self,
        expression: &Expr,
        expected: &Ty,
    ) -> Option<Result<Value, NotConstant>> {
        let (text, negative) = Self::numeric_literal_parts(expression)?;
        let value = match expected {
            Ty::Natural => unsigned_lit_magnitude(text)
                .and_then(|value| u64::try_from(value).ok())
                .filter(|value| !negative || *value == 0)
                .map(Value::Natural),
            Ty::Real => {
                real_literal(text).map(|value| Value::Real(if negative { -value } else { value }))
            }
            _ => return None,
        };
        Some(value.ok_or(NotConstant {
            span: expr_span(expression),
            reason: Reason::Unsupported,
        }))
    }

    fn contextual_expression(
        &mut self,
        expression: &Expr,
        peer: &Value,
        depth: u32,
    ) -> Result<Value, NotConstant> {
        let expected = match peer {
            Value::Natural(_) => Some(Ty::Natural),
            Value::Real(_) => Some(Ty::Real),
            _ => None,
        };
        if let Some(value) = expected.and_then(|ty| self.numeric_literal(expression, &ty)) {
            return value;
        }
        if let Some(value) = self.peer_bits(expression, peer) {
            return value;
        }
        // Beside a packed word a literal is the number it spells.
        if let (Value::Wide(_), Some((text, negative))) =
            (peer, Self::numeric_literal_parts(expression))
        {
            if let Some(value) = Wide::parse_literal(text) {
                let value = if negative { value.neg() } else { value };
                return Ok(Value::from_exact(value));
            }
        }
        self.expression(expression, peer.enum_owner(), depth)
    }

    /// A named value, and whether it is a constant packed word.
    fn path_value(&mut self, path: &Path, depth: u32) -> Result<(Value, bool), NotConstant> {
        let fail = || NotConstant {
            span: path.span,
            reason: Reason::UnknownConstant,
        };
        let environment = self.environment;
        let local = environment.local_key(path).and_then(|key| {
            self.locals
                .last()?
                .bindings
                .iter()
                .rev()
                .find(|binding| binding.key == key)
                .map(|binding| (binding.value.clone(), binding.ty.clone()))
        });
        if let Some((value, ty)) = local {
            let packed = ty.is_some_and(|ty| self.is_word_type(&ty));
            return Ok((value.ok_or_else(fail)?, packed));
        }
        Ok(match environment.binding(path).ok_or_else(fail)? {
            Binding::Value(value) => (value, false),
            Binding::Expression(value) => (self.expression(value, None, depth + 1)?, false),
            Binding::TypedExpression { value, ty } => {
                let packed = environment
                    .source()
                    .is_some_and(|source| source.packed_word_index(ty).is_some());
                (
                    self.declared_expression(value, ty, None, depth + 1)?,
                    packed,
                )
            }
        })
    }

    fn select_arm<'m>(
        &mut self,
        arms: &'m [MatchArm],
        value: &Value,
        span: Span,
        depth: u32,
    ) -> Result<Option<&'m MatchArm>, NotConstant> {
        for arm in arms {
            if self.pattern(&arm.pattern, value, span, depth)? {
                return Ok(Some(arm));
            }
        }
        Ok(None)
    }

    fn pattern(
        &mut self,
        pattern: &Pattern,
        value: &Value,
        span: Span,
        depth: u32,
    ) -> Result<bool, NotConstant> {
        let span = pattern_span(pattern).unwrap_or(span);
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
        let equivalent = |other| match environment.source() {
            Some(source) => source.equivalent(value, other),
            None => Some(value == other),
        };
        match pattern {
            Pattern::Wildcard => Ok(true),
            Pattern::Or { alts, .. } => {
                for alternative in alts {
                    if self.pattern(alternative, value, span, depth + 1)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Pattern::Path(path) => {
                // A packed word holds its declared width, as an operand does.
                let other = match self.path_value(path, depth + 1)? {
                    (other, true) => other,
                    (other, false) => self.checked_value(other, path.span)?,
                };
                equivalent(&other).ok_or_else(fail)
            }
            Pattern::CharLit { ch, .. } => {
                let other = match value.enum_owner() {
                    Some(owner) => self.environment.enum_literal(*ch, owner).ok_or_else(fail)?,
                    None => Value::Character(*ch),
                };
                equivalent(&other).ok_or_else(fail)
            }
            Pattern::Range { lo, hi, .. } => {
                let bound = |bound: i64| match value {
                    Value::Integer(_) | Value::Wide(_) => Some(Value::Integer(i128::from(bound))),
                    Value::Natural(_) => u64::try_from(bound).ok().map(Value::Natural),
                    _ => None,
                };
                let (low, high) = bound(*lo).zip(bound(*hi)).ok_or_else(fail)?;
                self.matches_bounds(value, Some(low), Some(high), span, depth + 1)
            }
            Pattern::Bounds { lo, hi, .. } => {
                let named = value.enum_owner().is_some() || matches!(value, Value::Character(_));
                if let (Some(constant), true) = (pattern.constant(), named) {
                    let other = self.contextual_expression(constant, value, depth + 1)?;
                    return equivalent(&other).ok_or_else(fail);
                }
                let low = lo
                    .as_deref()
                    .map(|bound| self.contextual_expression(bound, value, depth + 1))
                    .transpose()?;
                let high = hi
                    .as_deref()
                    .map(|bound| self.contextual_expression(bound, value, depth + 1))
                    .transpose()?;
                self.matches_bounds(value, low, high, span, depth + 1)
            }
            Pattern::BitPattern { .. } | Pattern::Tuple { .. } | Pattern::Variant { .. } => {
                Err(fail())
            }
        }
    }

    fn matches_bounds(
        &mut self,
        value: &Value,
        mut low: Option<Value>,
        mut high: Option<Value>,
        span: Span,
        depth: u32,
    ) -> Result<bool, NotConstant> {
        if let (Some(left), Some(right)) = (&low, &high) {
            match self.range_order(left, right, span, depth)? {
                RangeOrder::Forward => {}
                RangeOrder::Reversed => std::mem::swap(&mut low, &mut high),
                RangeOrder::Unordered => return Ok(false),
            }
        }
        if let Some(low) = low {
            if !self.less_equal(&low, value, span, depth)? {
                return Ok(false);
            }
        }
        match high {
            Some(high) => self.less_equal(value, &high, span, depth),
            None => Ok(true),
        }
    }

    fn range_order(
        &mut self,
        left: &Value,
        right: &Value,
        span: Span,
        depth: u32,
    ) -> Result<RangeOrder, NotConstant> {
        if self.less_equal(left, right, span, depth)? {
            Ok(RangeOrder::Forward)
        } else if self.less_equal(right, left, span, depth)? {
            Ok(RangeOrder::Reversed)
        } else {
            Ok(RangeOrder::Unordered)
        }
    }

    fn less_equal(
        &mut self,
        left: &Value,
        right: &Value,
        span: Span,
        depth: u32,
    ) -> Result<bool, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let source = self.environment.source();
        let value = if let Some(function) =
            source.and_then(|source| source.binary_function(&BinOp::Le, left, right))
        {
            if self.active_operator(&function) {
                source
                    .unwrap()
                    .binary_values(&BinOp::Le, left, right, true)
                    .ok_or_else(fail)?
            } else {
                self.operators
                    .push((function.function, function.implementation));
                let result = self.invoke_selected(
                    function,
                    vec![left.clone(), right.clone()],
                    depth + 1,
                    span,
                );
                self.operators.pop();
                result?
            }
        } else {
            match (left, right) {
                (Value::Integer(left), Value::Integer(right)) => return Ok(left <= right),
                (Value::Integer(_) | Value::Wide(_), Value::Integer(_) | Value::Wide(_)) => {
                    return Ok(left.exact() <= right.exact())
                }
                (Value::Character(left), Value::Character(right)) => return Ok(left <= right),
                _ => {}
            }
            source
                .ok_or_else(fail)?
                .binary_values(&BinOp::Le, left, right, false)
                .ok_or_else(fail)?
        };
        self.condition(value, depth + 1, span)
    }

    fn call(
        &mut self,
        callee: &Expr,
        type_args: &[GenericArg],
        args: &[Expr],
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = |reason| NotConstant { span, reason };
        if depth > 64 {
            return Err(fail(Reason::RecursionLimit));
        }
        let environment = self.environment;
        if let Some(source) = environment.source() {
            let receiver = self.locals.last().and_then(|frame| frame.receiver);
            if args.is_empty() {
                if let Some(ty) = source.default_target(callee, type_args) {
                    return self.default_value(&ty, receiver, depth + 1, span);
                }
            }
            if let Some(target) = source.nominal_constructor(callee, receiver) {
                let [argument] = args else {
                    return Err(fail(Reason::ArityMismatch));
                };
                let value = self.expression(argument, None, depth + 1)?;
                if let Some(selected) = source.conversion_function(target, &value).map_err(fail)? {
                    if !self.active_operator(&selected) {
                        self.operators
                            .push((selected.function, selected.implementation));
                        let result = self.invoke_selected(selected, vec![value], depth + 1, span);
                        self.operators.pop();
                        return result;
                    }
                }
                return self
                    .derived_conversion(target, value, depth + 1, span)
                    .or_else(|error| match argument {
                        Expr::Int { .. }
                        | Expr::Unary { .. }
                        | Expr::Array { .. }
                        | Expr::Repeat { .. } => {
                            self.wrapped_literal(target, argument, depth + 1, span)
                        }
                        _ => Err(error),
                    });
            }
        }
        if environment.transparent_conversion(callee) {
            if args.len() != 1 {
                return Err(fail(Reason::ArityMismatch));
            }
            let value = self.expression(&args[0], None, depth + 1)?;
            let value = environment
                .convert_value(callee, value)
                .ok_or_else(|| fail(Reason::Unsupported))?;
            // `integer<0..15>(x)` is one of the range.
            if let [GenericArg::Positional(Expr::Range { lo, hi, .. })] = type_args {
                let mut bound = |bound: &Expr| {
                    let bound = self.expression(bound, None, depth + 1)?;
                    bound.exact().ok_or_else(|| fail(Reason::Unsupported))
                };
                let (one, other) = (bound(lo)?, bound(hi)?);
                let number = match &value {
                    Value::Natural(value) => Some(Wide::from_i128(i128::from(*value))),
                    value => value.exact(),
                };
                let number = number.ok_or_else(|| fail(Reason::Unsupported))?;
                if number < one.clone().min(other.clone()) || number > one.max(other) {
                    return Err(fail(Reason::Overflow));
                }
            }
            return self.checked_value(value, span);
        }
        let (selected, receiver) = if let Expr::Field { base, field, .. } = callee {
            // A packed word's number is no `integer` receiver.
            if self.has_word(base) {
                return self.word_method(base, field, args, depth + 1, span);
            }
            let receiver = self.expression(base, None, depth + 1)?;
            (
                environment.method_function(field, &receiver),
                Some(receiver),
            )
        } else {
            (
                environment
                    .function(callee)
                    .map(|function| SelectedFunction {
                        function,
                        implementation: None,
                        applied: None,
                    }),
                None,
            )
        };
        let Some(selected) = selected else {
            return self.open_function(callee, args, depth + 1, span);
        };
        let function = selected.function;
        let parameters = function
            .params
            .iter()
            .filter(|parameter| !parameter.is_self);
        if parameters.clone().count() != args.len()
            || function.params.iter().any(|parameter| parameter.is_self) != receiver.is_some()
        {
            return Err(fail(Reason::ArityMismatch));
        }
        let mut values = Vec::with_capacity(function.params.len());
        let receiver_owner = receiver
            .as_ref()
            .and_then(|value| environment.source()?.value_type(value));
        values.extend(receiver);
        for (parameter, argument) in parameters.zip(args) {
            values.push(match parameter.ty.as_ref() {
                Some(ty) => {
                    let ty = match &selected.applied {
                        Some(applied) => environment
                            .source()
                            .and_then(|source| source.instantiated_type(applied, ty))
                            .ok_or_else(|| fail(Reason::Unsupported))?,
                        None => std::borrow::Cow::Borrowed(ty),
                    };
                    let value =
                        self.declared_expression(argument, &ty, receiver_owner, depth + 1)?;
                    // A packed word's arithmetic needs its number: a bit
                    // pattern holding metavalues (`"0000X001"`) has none.
                    if self.is_word_type(&ty) && value.exact().is_none() {
                        return Err(fail(Reason::Unsupported));
                    }
                    value
                }
                None => self.expression(argument, None, depth + 1)?,
            });
        }
        self.invoke_selected(selected, values, depth + 1, span)
    }

    fn checked_value(&self, value: Value, span: Span) -> Result<Value, NotConstant> {
        match value {
            Value::Integer(value) => self
                .environment
                .domain()
                .check(value)
                .map(Value::Integer)
                .ok_or(NotConstant {
                    span,
                    reason: Reason::Overflow,
                }),
            Value::Wide(_) if matches!(self.environment.domain(), IntegerDomain::NativeWord) => {
                Err(NotConstant {
                    span,
                    reason: Reason::Overflow,
                })
            }
            _ => Ok(value),
        }
    }

    fn binary(
        &mut self,
        expression: &Expr,
        op: &BinOp,
        left: Value,
        right: Value,
        depth: u32,
    ) -> Result<Value, NotConstant> {
        let fail = |reason| NotConstant {
            span: expr_span(expression),
            reason,
        };
        let exact = |op| match (left.exact(), right.exact()) {
            (Some(a), Some(b)) => aggregates::word_operation(op, &a, &b, None)
                .map(Value::from_exact)
                .map_err(fail),
            _ => Err(fail(Reason::Unsupported)),
        };
        // A wide number (a packed word past `i128`) computes exactly.
        if (matches!(left, Value::Wide(_)) || matches!(right, Value::Wide(_)))
            && matches!(
                op,
                BinOp::Add
                    | BinOp::Sub
                    | BinOp::Mul
                    | BinOp::Div
                    | BinOp::Rem
                    | BinOp::Shl
                    | BinOp::Shr
            )
        {
            return exact(op);
        }
        if let (Value::Integer(a), Value::Integer(b)) = (&left, &right) {
            let (a, b) = (*a, *b);
            // Past `i128` the number carries on exactly; a consumer's
            // native word rejects it.
            let value = match op {
                BinOp::Add => match a.checked_add(b) {
                    Some(value) => value,
                    None => return exact(op),
                },
                BinOp::Sub => match a.checked_sub(b) {
                    Some(value) => value,
                    None => return exact(op),
                },
                BinOp::Mul => match a.checked_mul(b) {
                    Some(value) => value,
                    None => return exact(op),
                },
                BinOp::Div | BinOp::Rem if b == 0 => return Err(fail(Reason::DivisionByZero)),
                BinOp::Div
                    if matches!(self.environment.domain(), IntegerDomain::NativeWord)
                        && a == i128::from(i64::MIN)
                        && b == -1 =>
                {
                    return Err(fail(Reason::Overflow))
                }
                BinOp::Div => match a.checked_div(b) {
                    Some(value) => value,
                    None => return exact(op),
                },
                BinOp::Rem => a.checked_rem(b).ok_or_else(|| fail(Reason::Overflow))?,
                BinOp::Shl | BinOp::Shr => {
                    let shift = u32::try_from(b)
                        .ok()
                        .filter(|shift| *shift < self.environment.domain().bits())
                        .ok_or_else(|| fail(Reason::InvalidShift))?;
                    let value = if matches!(op, BinOp::Shl) {
                        a.checked_shl(shift)
                    } else {
                        a.checked_shr(shift)
                    }
                    .ok_or_else(|| fail(Reason::Overflow))?;
                    match self.environment.domain() {
                        IntegerDomain::Analysis => value,
                        IntegerDomain::NativeWord => i128::from(value as i64),
                    }
                }
                _ => return self.semantic_binary(expression, left, right, depth),
            };
            return Ok(Value::Integer(value));
        }
        if let (Value::Natural(a), Value::Natural(b)) = (&left, &right) {
            let (a, b) = (*a, *b);
            let value = match op {
                BinOp::Add => a.checked_add(b),
                BinOp::Sub => a.checked_sub(b),
                BinOp::Mul => a.checked_mul(b),
                BinOp::Div | BinOp::Rem if b == 0 => return Err(fail(Reason::DivisionByZero)),
                BinOp::Div => a.checked_div(b),
                BinOp::Rem => a.checked_rem(b),
                BinOp::Shl | BinOp::Shr => {
                    let shift = u32::try_from(b)
                        .ok()
                        .filter(|shift| *shift < u64::BITS)
                        .ok_or_else(|| fail(Reason::InvalidShift))?;
                    if matches!(op, BinOp::Shl) {
                        a.checked_shl(shift)
                    } else {
                        a.checked_shr(shift)
                    }
                }
                _ => return self.semantic_binary(expression, left, right, depth),
            }
            .ok_or_else(|| fail(Reason::Overflow))?;
            return Ok(Value::Natural(value));
        }
        if let (Value::Real(a), Value::Real(b)) = (&left, &right) {
            let value = match op {
                BinOp::Add => a + b,
                BinOp::Sub => a - b,
                BinOp::Mul => a * b,
                BinOp::Div => a / b,
                BinOp::Rem => a % b,
                _ => return self.semantic_binary(expression, left, right, depth),
            };
            return Ok(Value::Real(value));
        }
        self.semantic_binary(expression, left, right, depth)
    }

    fn semantic_binary(
        &mut self,
        expression: &Expr,
        left: Value,
        right: Value,
        depth: u32,
    ) -> Result<Value, NotConstant> {
        // Inside an operator's own body the operator is the kernel's, so only
        // a result found outside of every operator is the general one.
        let known = match (self.environment.operator_results(), expression) {
            (Some(results), Expr::Binary { op, .. })
                if self.operators.is_empty() && !matches!(op, BinOp::Custom { .. }) =>
            {
                enum_key(&left)
                    .zip(enum_key(&right))
                    .map(|(left, right)| (results, (std::mem::discriminant(op), [left, right])))
            }
            _ => None,
        };
        if let Some((results, key)) = &known {
            if let Some(value) = results.borrow().get(key) {
                return Ok(value.clone());
            }
        }
        let value = self.applied_binary(expression, left, right, depth)?;
        if let Some((results, key)) = known {
            results.borrow_mut().insert(key, value.clone());
        }
        Ok(value)
    }

    fn applied_binary(
        &mut self,
        expression: &Expr,
        left: Value,
        right: Value,
        depth: u32,
    ) -> Result<Value, NotConstant> {
        if let Some(function) = self
            .environment
            .operator_function(expression, &left, Some(&right))
        {
            if self.active_operator(&function) {
                return self
                    .environment
                    .intrinsic_binary_value(expression, &left, &right)
                    .ok_or(NotConstant {
                        span: expr_span(expression),
                        reason: Reason::Unsupported,
                    });
            }
            self.operators
                .push((function.function, function.implementation));
            let result = self.invoke_selected(
                function,
                vec![left, right],
                depth + 1,
                expr_span(expression),
            );
            self.operators.pop();
            result
        } else {
            self.environment
                .binary_value(expression, &left, &right)
                .ok_or(NotConstant {
                    span: expr_span(expression),
                    reason: Reason::Unsupported,
                })
        }
    }

    fn invoke(
        &mut self,
        function: &'a FnDecl,
        arguments: Vec<Value>,
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        self.invoke_selected(
            SelectedFunction {
                function,
                implementation: None,
                applied: None,
            },
            arguments,
            depth,
            span,
        )
    }

    fn invoke_selected(
        &mut self,
        selected: SelectedFunction<'a>,
        arguments: Vec<Value>,
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let function = selected.function;
        let fail = |reason| NotConstant { span, reason };
        if depth > 64 {
            return Err(fail(Reason::RecursionLimit));
        }
        if function.params.len() != arguments.len() {
            return Err(fail(Reason::ArityMismatch));
        }
        let body = function
            .body
            .as_ref()
            .ok_or_else(|| fail(Reason::Unsupported))?;
        let receiver = function
            .params
            .iter()
            .zip(&arguments)
            .find_map(|(parameter, value)| {
                parameter
                    .is_self
                    .then(|| self.environment.source()?.value_type(value))
                    .flatten()
            })
            .or_else(|| {
                self.environment
                    .source()?
                    .type_id(&selected.implementation?.target, None)
            });
        let expected = function
            .ret
            .as_ref()
            .and_then(|ty| self.environment.enum_type(ty, receiver));
        let bindings = function
            .params
            .iter()
            .zip(arguments)
            .map(|(parameter, value)| {
                let value = match parameter.ty.as_ref() {
                    Some(ty) => {
                        let ty = match &selected.applied {
                            Some(applied) => self
                                .environment
                                .source()
                                .and_then(|source| source.instantiated_type(applied, ty))
                                .ok_or_else(|| fail(Reason::Unsupported))?,
                            None => std::borrow::Cow::Borrowed(ty),
                        };
                        self.bind_concrete(&ty, value, receiver, depth, span)?
                    }
                    None => value,
                };
                Ok(LocalBinding {
                    key: self
                        .environment
                        .parameter_key(parameter)
                        .ok_or_else(|| fail(Reason::Unsupported))?,
                    value: Some(value),
                    ty: parameter.ty.as_ref().map(Cow::Borrowed),
                })
            })
            .collect::<Result<Vec<_>, NotConstant>>()?;
        self.locals.push(LocalFrame {
            bindings,
            receiver,
            return_type: function.ret.as_ref(),
            applied: selected.applied,
        });
        let result = self.statements(&body.stmts, expected, depth);
        self.locals.pop();
        result?.ok_or_else(|| fail(Reason::Unsupported))
    }

    fn condition(&mut self, value: Value, depth: u32, span: Span) -> Result<bool, NotConstant> {
        if depth > 64 {
            return Err(NotConstant {
                span,
                reason: Reason::RecursionLimit,
            });
        }
        if let Some(condition) = self.environment.condition_value(&value) {
            return Ok(condition);
        }
        if let Some(function) = self.environment.condition_function(&value) {
            let converted = self.invoke_selected(function, vec![value], depth + 1, span)?;
            return self.condition(converted, depth + 1, span);
        }
        Err(NotConstant {
            span,
            reason: Reason::Unsupported,
        })
    }

    fn statements(
        &mut self,
        statements: &'a [Stmt],
        expected_enum: Option<DefId>,
        depth: u32,
    ) -> Result<Option<Value>, NotConstant> {
        let root = self.locals.is_empty();
        if root {
            self.locals.push(LocalFrame {
                bindings: Vec::new(),
                receiver: None,
                return_type: None,
                applied: None,
            });
        }
        let start = self.locals.last().unwrap().bindings.len();
        let result = self.run_statements(statements, expected_enum, depth);
        self.locals.last_mut().unwrap().bindings.truncate(start);
        if root {
            self.locals.pop();
        }
        result
    }

    fn run_statements(
        &mut self,
        statements: &'a [Stmt],
        expected_enum: Option<DefId>,
        depth: u32,
    ) -> Result<Option<Value>, NotConstant> {
        for statement in statements {
            if let Stmt::Let(declaration) = statement {
                let key =
                    self.environment
                        .declaration_key(&declaration.name)
                        .ok_or(NotConstant {
                            span: declaration.name.span,
                            reason: Reason::Unsupported,
                        })?;
                self.locals.last_mut().unwrap().bindings.push(LocalBinding {
                    key,
                    value: None,
                    ty: declaration.ty.as_ref().map(Cow::Borrowed),
                });
            }
        }
        for statement in statements {
            let fail = |reason| NotConstant {
                span: stmt_span(statement),
                reason,
            };
            if depth > 64 {
                return Err(fail(Reason::RecursionLimit));
            }
            match statement {
                Stmt::Use(_) => {}
                // Its value is what an earlier call left there.
                Stmt::Let(declaration) if declaration.is_static => {
                    return Err(fail(Reason::Unsupported));
                }
                Stmt::Let(declaration) => {
                    let key = self
                        .environment
                        .declaration_key(&declaration.name)
                        .ok_or_else(|| fail(Reason::Unsupported))?;
                    let receiver = self.locals.last().unwrap().receiver;
                    let mut sized = None;
                    let value = match (declaration.ty.as_ref(), declaration.value.as_ref()) {
                        // `let sum: unsigned = self;` is as long as its value.
                        (Some(ty), Some(expression)) if self.is_open_word(ty) => {
                            let (value, _, ty) = self.open_word(expression, ty, depth)?;
                            sized = Some(ty);
                            value
                        }
                        (Some(ty), Some(expression)) => {
                            self.declared_expression(expression, ty, receiver, depth)?
                        }
                        (None, Some(expression)) => self.expression(expression, None, depth)?,
                        (Some(ty), None) => {
                            self.default_value(ty, receiver, depth, declaration.name.span)?
                        }
                        (None, None) => return Err(fail(Reason::Unsupported)),
                    };
                    let bindings = &mut self.locals.last_mut().unwrap().bindings;
                    let binding = (bindings.iter_mut().rev()).find(|binding| binding.key == key);
                    let binding = binding.unwrap();
                    binding.value = Some(value);
                    if let Some(ty) = sized {
                        binding.ty = Some(Cow::Owned(ty));
                    }
                }
                Stmt::Assign {
                    target: Expr::Path(path),
                    value,
                    after: None,
                    ..
                } => {
                    let key = self
                        .environment
                        .local_key(path)
                        .ok_or_else(|| fail(Reason::Unsupported))?;
                    let binding = self
                        .locals
                        .last()
                        .unwrap()
                        .bindings
                        .iter()
                        .rev()
                        .find(|binding| binding.key == key)
                        .ok_or_else(|| fail(Reason::Unsupported))?;
                    let previous = binding
                        .value
                        .as_ref()
                        .ok_or_else(|| fail(Reason::Unsupported))?;
                    let value = match binding.ty.clone() {
                        Some(ty) => self.declared_expression(
                            value,
                            &ty,
                            self.locals.last().unwrap().receiver,
                            depth,
                        )?,
                        None => {
                            let previous = previous.clone();
                            self.contextual_expression(value, &previous, depth)?
                        }
                    };
                    self.locals
                        .last_mut()
                        .unwrap()
                        .bindings
                        .iter_mut()
                        .rev()
                        .find(|binding| binding.key == key)
                        .unwrap()
                        .value = Some(value);
                }
                // `r[k] = v`, `r.f = v`: the local with that part replaced.
                Stmt::Assign {
                    target: target @ (Expr::Index { .. } | Expr::Field { .. }),
                    value,
                    after: None,
                    ..
                } => {
                    let previous = self.expression(target, None, depth)?;
                    let receiver = self.locals.last().unwrap().receiver;
                    let value = match self.declared_type(target) {
                        Some(ty) => self.declared_expression(value, &ty, receiver, depth)?,
                        None => self.contextual_expression(value, &previous, depth)?,
                    };
                    self.write_part(target, value, depth)?;
                }
                Stmt::Return { value, .. } => {
                    let value = value.as_ref().ok_or_else(|| fail(Reason::Unsupported))?;
                    self.returned = None;
                    return match self.locals.last().unwrap().return_type {
                        Some(ty) if self.is_open_word(ty) => {
                            let (value, word, _) = self.open_word(value, ty, depth)?;
                            self.returned = Some(word);
                            Ok(value)
                        }
                        Some(ty) => self.declared_expression(
                            value,
                            ty,
                            self.locals.last().unwrap().receiver,
                            depth,
                        ),
                        None => self.expression(value, expected_enum, depth),
                    }
                    .map(Some);
                }
                Stmt::If(branch) => {
                    if let Some(value) = self.branch(branch, expected_enum, depth)? {
                        return Ok(Some(value));
                    }
                }
                Stmt::Match(branch) => {
                    let value = self.expression(&branch.scrutinee, None, depth + 1)?;
                    if let Some(arm) =
                        self.select_arm(&branch.arms, &value, branch.span, depth + 1)?
                    {
                        if let Some(value) =
                            self.statements(&arm.body.stmts, expected_enum, depth)?
                        {
                            return Ok(Some(value));
                        }
                    }
                }
                Stmt::Expr(expression) => {
                    self.expression(expression, None, depth)?;
                }
                // `for i in lo..hi`: inclusive, in the bounds' direction, as
                // hardware unrolls it, and bounded like that unrolling.
                Stmt::For {
                    var,
                    range: Expr::Range { lo, hi, .. },
                    body,
                    ..
                } => {
                    let key = self
                        .environment
                        .declaration_key(var)
                        .ok_or_else(|| fail(Reason::Unsupported))?;
                    let mut bound = |e: &'a Expr| {
                        self.expression(e, None, depth + 1)?
                            .integer()
                            .ok_or_else(|| fail(Reason::Unsupported))
                    };
                    let (first, last) = (bound(lo)?, bound(hi)?);
                    if first.abs_diff(last) >= MAX_LOOP_ITERATIONS {
                        return Err(fail(Reason::RecursionLimit));
                    }
                    let step = if first <= last { 1 } else { -1 };
                    let mut index = first;
                    loop {
                        let frame = self.locals.last_mut().unwrap();
                        let start = frame.bindings.len();
                        frame.bindings.push(LocalBinding {
                            key,
                            value: Some(Value::Integer(index)),
                            ty: None,
                        });
                        let result = self.statements(&body.stmts, expected_enum, depth + 1);
                        self.locals.last_mut().unwrap().bindings.truncate(start);
                        if let Some(value) = result? {
                            return Ok(Some(value));
                        }
                        if index == last {
                            break;
                        }
                        index += step;
                    }
                }
                _ => return Err(fail(Reason::Unsupported)),
            }
        }
        Ok(None)
    }

    fn branch(
        &mut self,
        branch: &'a IfStmt,
        expected_enum: Option<DefId>,
        depth: u32,
    ) -> Result<Option<Value>, NotConstant> {
        if depth > 64 {
            return Err(NotConstant {
                span: expr_span(&branch.cond),
                reason: Reason::RecursionLimit,
            });
        }
        let mut branch = branch;
        loop {
            let value = self.expression(&branch.cond, None, depth)?;
            if self.condition(value, depth, expr_span(&branch.cond))? {
                return self.statements(&branch.then.stmts, expected_enum, depth);
            }
            match branch.else_.as_deref() {
                Some(ElseBranch::Block(block)) => {
                    return self.statements(&block.stmts, expected_enum, depth)
                }
                Some(ElseBranch::If(nested)) => branch = nested,
                None => return Ok(None),
            }
        }
    }
}

#[cfg(test)]
mod tests;

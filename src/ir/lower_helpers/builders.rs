//! IR expression builders, widths, and constant evaluation.

use super::*;
use crate::types::consteval::{self, Binding, Environment, IntegerDomain};

/// Whether a pattern matches everything, including a `_` written inside an
/// alternation (`A | _`).
pub(in crate::ir) fn pattern_has_wildcard(p: &ast::Pattern) -> bool {
    match p {
        ast::Pattern::Wildcard => true,
        ast::Pattern::Or { alts, .. } => alts.iter().any(pattern_has_wildcard),
        _ => false,
    }
}

// --- helpers ----------------------------------------------------------------

/// Whether an expression depends on a `::event`-family system attribute, which
/// makes an enclosing `if` an event-controlled block (spec 3.11).
pub(in crate::ir) fn expr_is_event(e: &ast::Expr) -> bool {
    match e {
        ast::Expr::SysAttr { base, attr, .. } => {
            // `::event` is the primitive that makes an `if` sequential; the edge
            // helpers are the `ClockLike` methods (handled by the Call arm).
            attr.text == "event" || expr_is_event(base)
        }
        // A `ClockLike` edge method (`clk.rising()`, `clk.falling()`,
        // `clk.edge()`) depends on `::event`, so it makes an `if` sequential.
        ast::Expr::Call { callee, .. } => match callee.as_ref() {
            ast::Expr::Field { field, .. } => {
                matches!(field.text.as_str(), "rising" | "falling" | "edge")
            }
            _ => false,
        },
        ast::Expr::Unary { rhs, .. } => expr_is_event(rhs),
        ast::Expr::Binary { lhs, rhs, .. } => expr_is_event(lhs) || expr_is_event(rhs),
        ast::Expr::Field { base, .. } | ast::Expr::Index { base, .. } => expr_is_event(base),
        _ => false,
    }
}

/// Convert an AST infix operator into its IR form, or `None` when it is
/// library-defined and must be inlined instead.
pub(in crate::ir) fn lower_binop(op: AstBinOp) -> Option<BinOp> {
    Some(match op {
        AstBinOp::Add => BinOp::Add,
        AstBinOp::Sub => BinOp::Sub,
        AstBinOp::Mul => BinOp::Mul,
        AstBinOp::Div => BinOp::Div,
        AstBinOp::Rem => BinOp::Rem,
        AstBinOp::And => BinOp::And,
        AstBinOp::Or => BinOp::Or,
        AstBinOp::Custom { .. } => return None,
        AstBinOp::Shl => BinOp::Shl,
        AstBinOp::Shr => BinOp::Shr,
        AstBinOp::Eq => BinOp::Eq,
        AstBinOp::Ne => BinOp::Ne,
        AstBinOp::Lt => BinOp::Lt,
        AstBinOp::Le => BinOp::Le,
        AstBinOp::Gt => BinOp::Gt,
        AstBinOp::Ge => BinOp::Ge,
    })
}

/// Parse an integer literal that fits one word, honouring radix prefixes.
pub(in crate::ir) fn parse_int(text: &str) -> Option<u64> {
    let normalized = text.trim().replace('_', "");
    let t = normalized.as_str();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u64::from_str_radix(h, 16).ok()
    } else if let Some(b) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        u64::from_str_radix(b, 2).ok()
    } else {
        t.parse().ok()
    }
}

/// An integer literal as a constant expression, widening to a multi-word
/// constant when it does not fit one word.
pub(in crate::ir) fn integer_const(text: &str) -> Option<Expr> {
    let text = text.trim().replace('_', "");
    let (radix, digits) =
        if let Some(digits) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
            (16, digits)
        } else if let Some(digits) = text.strip_prefix("0b").or_else(|| text.strip_prefix("0B")) {
            (2, digits)
        } else {
            (10, text.as_str())
        };
    let mut words = Vec::<u64>::new();
    for digit in digits.chars() {
        let digit = digit.to_digit(radix)? as u64;
        let mut carry = digit as u128;
        for word in &mut words {
            let next = (*word as u128) * radix as u128 + carry;
            *word = next as u64;
            carry = next >> 64;
        }
        if carry != 0 || words.is_empty() {
            words.push(carry as u64);
        }
    }
    while words.last() == Some(&0) && words.len() > 1 {
        words.pop();
    }
    Some(words_const(words))
}

/// `value` as a word of `width` bits holds it.
pub(in crate::ir) fn const_of_width(value: i64, width: u32) -> Expr {
    if width < 64 {
        return Expr::Const(value as u64 & ((1 << width) - 1));
    }
    if width == 64 || value >= 0 {
        return Expr::Const(value as u64);
    }
    // Sign-extended through every word, the top one cut to the width.
    let mut words = vec![u64::MAX; width.div_ceil(64) as usize];
    words[0] = value as u64;
    if !width.is_multiple_of(64) {
        *words.last_mut().expect("over one word") &= (1 << (width % 64)) - 1;
    }
    Expr::WideConst(words)
}

/// A constant from low-word-first words, narrowing to [`Expr::Const`] when
/// one word suffices.
pub(in crate::ir) fn words_const(mut words: Vec<u64>) -> Expr {
    while words.last() == Some(&0) && words.len() > 1 {
        words.pop();
    }
    match words.as_slice() {
        [] => Expr::Const(0),
        [word] => Expr::Const(*word),
        _ => Expr::WideConst(words),
    }
}

/// Bit width from a type annotation, substituting parameters from `env` (so
/// `unsigned<W>` with `W=8` is width 8). `0` means parametric / not yet known.
pub(in crate::ir) fn source_type_span(ty: &ast::Type) -> crate::diag::Span {
    match ty {
        ast::Type::Path(path) => path.span,
        ast::Type::Indexed { span, .. }
        | ast::Type::Generic { span, .. }
        | ast::Type::View { span, .. }
        | ast::Type::Tuple { span, .. } => *span,
    }
}

/// The bit width of a declared type in `env`.
pub(in crate::ir) fn type_width(
    t: &ast::Type,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
) -> u32 {
    type_width_with_declarations(t, env, fns, fns.declarations())
}

pub(in crate::ir) fn type_width_with_declarations(
    t: &ast::Type,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
    declarations: &crate::resolve::declarations::DeclarationIndex<'_>,
) -> u32 {
    type_width_at(t, env, fns, declarations, &mut HashSet::new())
}

/// `type_width` with cycle detection. A cyclic derivation
/// (`struct A : B` / `struct B : A`) is reported by resolve, but lowering runs
/// anyway best-effort.
pub(in crate::ir) fn type_width_at(
    t: &ast::Type,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
    declarations: &crate::resolve::declarations::DeclarationIndex<'_>,
    seen: &mut HashSet<crate::resolve::DefId>,
) -> u32 {
    let Some(normalized) = declarations.normalize_type(t) else {
        return 0;
    };
    let t = normalized.as_ref();
    match t {
        ast::Type::Tuple { elems, .. } => elems.iter().fold(0u32, |total, elem| {
            total.saturating_add(type_width_at(elem, env, fns, declarations, seen))
        }),
        // The kernel the head resolves to, never a type spelled like one.
        ast::Type::Path(_) => match fns
            .type_head_id(t)
            .and_then(|head| fns.resolved().builtin_name(head))
        {
            Some("integer") | Some("natural") | Some("real") => 64, // native kernel word / f64 bits
            Some("Char") => 32, // symbol storage (implementation detail)
            // A derived type inherits its base array's size/range: `struct Byte
            // : [Logic; 8]` is 8 bits, `struct Word : unsigned<16>` is 16 (spec:
            // nominal derivation reuses the base representation).
            _ if fns.type_head_key(t).is_some() => {
                let Some((owner, declaration)) = declarations.structure_for_type(t) else {
                    return 0;
                };
                if !seen.insert(owner) {
                    return 0;
                }
                let width = declaration
                    .base
                    .as_ref()
                    .map(|b| type_width_at(b, env, fns, declarations, seen))
                    .unwrap_or(0);
                seen.remove(&owner);
                width
            }
            _ => 0,
        },
        // For `unsigned<8>` the index is the width; for `[Logic; 31..0]` it is the
        // span; unconstrained `[T]` stays width 0 ("set at use").
        ast::Type::Indexed { index: None, .. } => 0,
        ast::Type::Indexed {
            index: Some(index), ..
        } => match eval_index_fns(index, env, fns) {
            Some(EvaluatedIndex::Scalar(n)) => u32::try_from(n).unwrap_or(0),
            Some(EvaluatedIndex::Range(left, right)) => u32::try_from(left.abs_diff(right))
                .ok()
                .and_then(|width| width.checked_add(1))
                .unwrap_or(0),
            None => 0,
        },
        // `uf<8>` for `struct uf<N: integer>([Logic; N])`: the struct's base is
        // sized by its own parameters, so bind them to the arguments first.
        ast::Type::Generic { base, args, .. } => match declarations.structure_for_type(base) {
            Some((owner, declaration))
                if !declaration.params.params.is_empty() && declaration.base.is_some() =>
            {
                if !seen.insert(owner) {
                    return 0;
                }
                let inner = bind_generic_values(&declaration.params, args, env, fns);
                let width = declaration
                    .base
                    .as_ref()
                    .map(|b| type_width_at(b, &inner, fns, declarations, seen))
                    .unwrap_or(0);
                seen.remove(&owner);
                width
            }
            _ => type_width_at(base, env, fns, declarations, seen),
        },
        ast::Type::View { target: base, .. } => type_width_at(base, env, fns, declarations, seen),
    }
}

/// `env` extended with a generic declaration's value parameters bound to the
/// constant arguments of one application (`<8>`, `<N = 8>`).
fn bind_generic_values(
    params: &ast::Params,
    args: &[ast::GenericArg],
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
) -> HashMap<String, i64> {
    let mut inner = env.clone();
    for (index, arg) in args.iter().enumerate() {
        let (name, value) = match arg {
            ast::GenericArg::Positional(value) => match params.params.get(index) {
                Some(param) => (param.name.text.as_str(), value),
                None => continue,
            },
            ast::GenericArg::Named { name, value } => (name.text.as_str(), value),
            _ => continue,
        };
        if let Some(value) = eval_const_fns(value, env, fns, 0) {
            inner.insert(name.to_string(), value);
        }
    }
    inner
}

/// Whether a field-less nominal struct ultimately derives from `kernel`.
/// Representation follows the declared base chain; names such as `time` and
/// `frequency` are not special to the compiler.
pub(in crate::ir) fn struct_derives_kernel(
    owner: DefId,
    kernel: &str,
    fns: &FunctionIndex<'_>,
) -> bool {
    let Some(kernel) = fns.resolved().builtin(kernel) else {
        return false;
    };
    if owner == kernel {
        return true;
    }
    let Some(mut current) = fns.declarations().structure(owner) else {
        return false;
    };
    let declarations = fns.declarations();
    let mut seen = HashSet::new();
    loop {
        let Some(owner) = fns.resolved().declared(current.name.span) else {
            return false;
        };
        if !seen.insert(owner) || !current.fields.is_empty() {
            return false;
        }
        let Some(base) = current
            .base
            .as_ref()
            .and_then(|ty| declarations.normalize_type(ty))
        else {
            return false;
        };
        let head = match base.as_ref() {
            path @ ast::Type::Path(_) => path,
            ast::Type::Generic { base, .. } => base,
            _ => return false,
        };
        if declarations.scalar_type_id(head) == Some(kernel) {
            return true;
        }
        let Some((_, declaration)) = declarations.structure_for_type(&base) else {
            return false;
        };
        current = declaration;
    }
}

/// Substitution has no declaration context: fold only closed integer arithmetic.
pub(in crate::ir) fn eval_integer_literal(e: &ast::Expr) -> Option<i64> {
    consteval::evaluate(e, &IntegerLiterals, 0)
        .ok()
        .and_then(|value| i64::try_from(value).ok())
}

struct IntegerLiterals;

impl Environment for IntegerLiterals {
    fn domain(&self) -> IntegerDomain {
        IntegerDomain::NativeWord
    }

    fn literal(&self, text: &str) -> Option<i128> {
        parse_int(text).map(|value| i128::from(value as i64))
    }
}

/// Widths, constants and const-fn calls use the shared interpreter.
pub fn eval_const_fns(
    e: &ast::Expr,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
    depth: u32,
) -> Option<i64> {
    let environment = WordConstants::words(env, fns);
    let value = consteval::evaluate_value(e, &environment, None, depth);
    fns.constant_source().word(value.ok()?)
}

pub(in crate::ir) fn eval_declared_const(
    declaration: &ast::ConstDecl,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
) -> Option<consteval::Value> {
    consteval::evaluate_constant(declaration, &WordConstants::words(env, fns), 0).ok()
}

/// Whether a constant's value overflows its declared type (`1 << 64` shifts
/// out of an `integer`): a kernel number is exact, and past its range is an
/// error, never a wrapped word.
pub(in crate::ir) fn declared_const_overflows(
    declaration: &ast::ConstDecl,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
) -> bool {
    consteval::evaluate_constant(declaration, &WordConstants::words(env, fns), 0).is_err_and(
        |error| {
            matches!(
                error.reason,
                consteval::Reason::Overflow | consteval::Reason::InvalidShift
            )
        },
    )
}

/// Type arguments keep semantic literal rules, not native-word wrapping.
pub(in crate::ir) fn eval_type_argument(
    expression: &ast::Expr,
    ty: &ast::Type,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
) -> Option<consteval::Value> {
    eval_applied_constant(expression, Some(ty), env, fns, &[])
}

pub(in crate::ir) fn eval_applied_constant(
    expression: &ast::Expr,
    ty: Option<&ast::Type>,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
    arguments: &[(DefId, crate::types::TypeArgument)],
) -> Option<consteval::Value> {
    let environment = TypeConstants(WordConstants::words(env, fns), arguments);
    match ty {
        Some(ty) => consteval::evaluate_typed(expression, ty, &environment, 0),
        None => consteval::evaluate_value(expression, &environment, None, 0),
    }
    .ok()
}

/// Source defaults use semantic constants, not the native-word literal adapter.
pub(in crate::ir) fn eval_default_value(
    ty: &ast::Type,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
) -> Result<consteval::Value, consteval::NotConstant> {
    consteval::evaluate_default(ty, &TypeConstants(WordConstants::words(env, fns), &[]), 0)
}

/// A checked index may be either a scalar or an inclusive ordered range.
pub(in crate::ir) enum EvaluatedIndex {
    Scalar(i64),
    Range(i64, i64),
}

pub(in crate::ir) fn eval_index_fns(
    expression: &ast::Expr,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
) -> Option<EvaluatedIndex> {
    if let ast::Expr::Range { lo, hi, .. } = expression {
        return Some(EvaluatedIndex::Range(
            eval_const_fns(lo, env, fns, 0)?,
            eval_const_fns(hi, env, fns, 0)?,
        ));
    }
    let value =
        consteval::evaluate_value(expression, &WordConstants::words(env, fns), None, 0).ok()?;
    let source = fns.constant_source();
    if let Some((left, right)) = source.range_bounds(&value) {
        return Some(EvaluatedIndex::Range(
            i64::try_from(left).ok()?,
            i64::try_from(right).ok()?,
        ));
    }
    source.word(value).map(EvaluatedIndex::Scalar)
}

pub(in crate::ir) fn eval_range_fns(
    expression: &ast::Expr,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
) -> Option<(i64, i64)> {
    match eval_index_fns(expression, env, fns)? {
        EvaluatedIndex::Range(left, right) => Some((left, right)),
        EvaluatedIndex::Scalar(_) => None,
    }
}

pub(in crate::ir) fn eval_condition_fns(
    expression: &ast::Expr,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
    depth: u32,
) -> Option<bool> {
    consteval::evaluate_condition(expression, &WordConstants::numbers(env, fns), depth).ok()
}

pub(in crate::ir) fn eval_range_order_fns(
    left: &ast::Expr,
    right: &ast::Expr,
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
    expected_enum: Option<DefId>,
) -> Option<consteval::RangeOrder> {
    consteval::evaluate_range_order(
        left,
        right,
        &WordConstants::numbers(env, fns),
        expected_enum,
        0,
    )
    .ok()
}

/// A constant call's value as it is stored: an enum's as its code.
pub(in crate::ir) fn eval_call_fns(
    callee: &ast::Expr,
    arguments: &[ast::Expr],
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
    depth: u32,
) -> Option<i64> {
    let value =
        consteval::evaluate_call(callee, arguments, &WordConstants::words(env, fns), depth).ok()?;
    let owner = value.enum_owner();
    let word = fns.constant_source().word(value)?;
    match owner {
        Some(owner) => fns.enum_code(owner, word as u64).map(|code| code as i64),
        None => Some(word),
    }
}

/// Evaluate a pure function body through the shared constant interpreter.
pub fn eval_const_stmts(
    stmts: &[ast::Stmt],
    env: &HashMap<String, i64>,
    fns: &FunctionIndex<'_>,
    depth: u32,
) -> Option<i64> {
    consteval::evaluate_value_statements(stmts, &WordConstants::words(env, fns), None, depth)
        .ok()
        .flatten()
        .and_then(|value| fns.constant_source().word(value))
}

struct WordConstants<'a, 'r> {
    env: &'a HashMap<String, i64>,
    fns: &'a FunctionIndex<'r>,
    domain: IntegerDomain,
}

impl<'a, 'r> WordConstants<'a, 'r> {
    /// Narrow words, in the kernel integer ABI.
    fn words(env: &'a HashMap<String, i64>, fns: &'a FunctionIndex<'r>) -> Self {
        let domain = IntegerDomain::NativeWord;
        Self { env, fns, domain }
    }

    /// Exact numbers, as elaboration evaluates the same conditions.
    fn numbers(env: &'a HashMap<String, i64>, fns: &'a FunctionIndex<'r>) -> Self {
        let domain = IntegerDomain::Analysis;
        Self { env, fns, domain }
    }
}

struct TypeConstants<'a, 'r>(
    WordConstants<'a, 'r>,
    &'a [(DefId, crate::types::TypeArgument)],
);

impl Environment for TypeConstants<'_, '_> {
    fn source(&self) -> Option<consteval::Source<'_, '_>> {
        self.0.source()
    }
    fn binding(&self, path: &ast::Path) -> Option<Binding<'_>> {
        if let Some(id) = self.0.fns.resolved().resolved(path.span) {
            if let Some((_, crate::types::TypeArgument::Value(value))) =
                self.1.iter().find(|(parameter, _)| *parameter == id)
            {
                return Some(Binding::Value(value.as_ref()?.value().clone()));
            }
        }
        self.0.binding(path)
    }
    fn attribute(&self, base: &ast::Expr, attr: &ast::Ident) -> Option<i128> {
        self.0.attribute(base, attr)
    }
    fn function(&self, callee: &ast::Expr) -> Option<&ast::FnDecl> {
        self.0.function(callee)
    }
}

impl Environment for WordConstants<'_, '_> {
    fn source(&self) -> Option<consteval::Source<'_, '_>> {
        Some(self.fns.constant_source())
    }

    fn domain(&self) -> IntegerDomain {
        self.domain
    }

    /// A narrow word reads a literal as its ABI word (`u64::MAX` is -1); a
    /// condition reads it as the number elaboration reads.
    fn literal(&self, text: &str) -> Option<i128> {
        match self.domain {
            IntegerDomain::NativeWord => parse_int(text).map(|value| i128::from(value as i64)),
            IntegerDomain::Analysis => consteval::literal_number(text),
        }
    }

    fn binding(&self, path: &ast::Path) -> Option<Binding<'_>> {
        // A packed word built by a call: lowering folded it, through the
        // interpreter first, and its fallback when the interpreter could not.
        if let Some(owner) = self.fns.constant_owner(path) {
            if let (Some(constant), Some(word)) = (
                self.fns.declarations().constant(owner),
                self.fns.constant_word(owner, ""),
            ) {
                if self.fns.constant_source().shares_word(constant) {
                    return Some(Binding::Value(consteval::Value::Integer(i128::from(word))));
                }
            }
        }
        self.fns.constant_source().binding(path).or_else(|| {
            let value = match self.fns.constant_owner(path) {
                // A constant the interpreter cannot type, by its identity.
                Some(owner) => self.fns.constant_word(owner, "")?,
                None => match path.segments.as_slice() {
                    [name] => *self.env.get(&name.text)?,
                    _ => return None,
                },
            };
            Some(Binding::Value(consteval::Value::Integer(i128::from(value))))
        })
    }

    fn attribute(&self, base: &ast::Expr, attr: &ast::Ident) -> Option<i128> {
        let name = expr_path(base)?;
        self.env
            .get(&format!("{name}::{}", attr.text))
            .copied()
            .map(i128::from)
    }

    fn function(&self, callee: &ast::Expr) -> Option<&ast::FnDecl> {
        let function = self.fns.get(callee)?;
        self.fns
            .constant_source()
            .supports_function(function)
            .then_some(function)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_widths_keep_original_structs_aliases_and_applied_values() {
        let mut sources = [
            "module left;
             pub enum Digit { Zero, One }
             #[vector] pub struct Word([Digit; 7]); pub struct Wrapped(Word);
             pub type Alias = Wrapped;
             #[vector] pub struct Sized<N: integer>([Digit; N]);
             pub type Generic<M: integer> = Sized<M>;
             fn probe(a: Alias, b: Generic<11>, c: (Alias, Generic<9>), d: [Digit; 5..2]) {}",
            "module right;
             pub enum Digit { Zero, One }
             #[vector] pub struct Word([Digit; 13]); pub struct Wrapped(Word);
             pub type Alias = Wrapped;
             #[vector] pub struct Sized<N: integer>([Digit; N]);
             pub type Generic<M: integer> = Sized<M>;
             fn probe(a: Alias, b: Generic<17>, c: (Alias, Generic<19>), d: [Digit; -2..1]) {}",
            "module client; use A = left::Alias; use B = right::Alias;
             fn probe(a: A, b: B, c: left::Generic<8>, d: right::Generic<10>) {}",
        ];
        for _ in 0..2 {
            let mut sink = crate::diag::DiagnosticSink::new();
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
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let mut functions = FunctionIndex::new(&resolved);
            for item in modules.iter().flat_map(|module| &module.items) {
                functions.insert_declaration(item);
            }
            let env = HashMap::new();
            for module in &modules {
                let function = module
                    .items
                    .iter()
                    .find_map(|item| match item {
                        ast::Item::Fn(function) => Some(function),
                        _ => None,
                    })
                    .unwrap();
                let expected = match module.path.segments[0].text.as_str() {
                    "left" => [7, 11, 16, 4],
                    "right" => [13, 17, 32, 4],
                    "client" => [7, 13, 8, 10],
                    _ => unreachable!(),
                };
                for (parameter, expected) in function.params.iter().zip(expected) {
                    assert_eq!(
                        type_width(parameter.ty.as_ref().unwrap(), &env, &functions),
                        expected,
                        "{}::{}",
                        module.path.segments[0].text,
                        parameter.name.as_ref().unwrap().text
                    );
                }
                if module.path.segments[0].text != "client" {
                    let original = module
                        .items
                        .iter()
                        .find_map(|item| match item {
                            ast::Item::Struct(declaration)
                                if declaration.name.text == "Wrapped" =>
                            {
                                Some(declaration)
                            }
                            _ => None,
                        })
                        .unwrap();
                    let ty = function.params[0].ty.as_ref().unwrap();
                    let (owner, borrowed) =
                        functions.declarations().structure_for_type(ty).unwrap();
                    assert_eq!(Some(owner), resolved.declared(original.name.span));
                    assert!(std::ptr::eq(borrowed, original));
                    assert_eq!(functions.declarations().view_target_id(ty), Some(owner));
                    assert!(functions
                        .declarations()
                        .structure_for_type(function.params[3].ty.as_ref().unwrap())
                        .is_none());
                }
            }
            let widths = derived_widths(&modules, &functions);
            // This public helper historically accepts an index with no declarations.
            assert_eq!(
                derived_widths(&modules, &FunctionIndex::new(&resolved)),
                widths
            );
            for (name, expected) in [
                ("left::Word", 7),
                ("left::Wrapped", 7),
                ("right::Word", 13),
                ("right::Wrapped", 13),
            ] {
                assert_eq!(widths.get(name), Some(&expected), "{name}");
            }
            assert!(widths.keys().all(|name| !name.ends_with("Sized")));
            sources.reverse();
        }
    }

    #[test]
    fn declared_width_cycles_do_not_hide_unrelated_or_repeated_types() {
        let mut sink = crate::diag::DiagnosticSink::new();
        let mut modules = [crate::syntax::parse_module(
            crate::diag::FileId(0),
            "module cycles;
             struct A<N: integer>(B<N>); struct B<N: integer>(A<N>);
             struct Good(integer); type Alias = Good;
             fn probe(cycle: A<2>, healthy: Alias, pair: (Good, Good), mixed: (A<3>, Good)) {}",
            &mut sink,
        )];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let mut functions = FunctionIndex::new(&resolved);
        for item in &modules[0].items {
            functions.insert_declaration(item);
        }
        let function = modules[0]
            .items
            .iter()
            .find_map(|item| match item {
                ast::Item::Fn(function) => Some(function),
                _ => None,
            })
            .unwrap();
        for (parameter, expected) in function.params.iter().zip([0, 64, 128, 64]) {
            assert_eq!(
                type_width(parameter.ty.as_ref().unwrap(), &HashMap::new(), &functions),
                expected
            );
        }
    }

    #[test]
    fn type_argument_constants_preserve_semantic_values_without_word_wrapping() {
        let mut sink = crate::diag::DiagnosticSink::new();
        let module = crate::syntax::parse_module(
            crate::diag::FileId(0),
            "module arguments;
             const INVALID: integer = 18446744073709551615;
             const VALID: natural = 18446744073709551615;
             const NEGATIVE: integer = -1;
             const FRACTION: real = 1.5;
             const COUNT: integer = 7;
             const COPY: integer = COUNT;
             entity Carrier<N: integer> { data: [integer; N] in }",
            &mut sink,
        );
        let mut modules = [module];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let mut functions = FunctionIndex::new(&resolved);
        for item in &modules[0].items {
            functions.insert_declaration(item);
        }
        let env = HashMap::from([("COUNT".to_string(), 99), ("N".to_string(), 3)]);
        for item in &modules[0].items {
            match item {
                ast::Item::Const(declaration) => {
                    let expected = match declaration.name.text.as_str() {
                        "INVALID" => None,
                        "VALID" => Some(consteval::Value::Natural(u64::MAX)),
                        "NEGATIVE" => Some(consteval::Value::Integer(-1)),
                        "FRACTION" => Some(consteval::Value::Real(1.5)),
                        "COUNT" | "COPY" => Some(consteval::Value::Integer(7)),
                        _ => unreachable!(),
                    };
                    assert_eq!(
                        eval_type_argument(&declaration.value, &declaration.ty, &env, &functions),
                        expected,
                        "{}",
                        declaration.name.text
                    );
                    if declaration.name.text == "INVALID" {
                        assert_eq!(
                            eval_const_fns(&declaration.value, &env, &functions, 0),
                            Some(-1),
                            "legacy word evaluation keeps its existing wrapping domain"
                        );
                    }
                }
                ast::Item::Entity(declaration) => {
                    let ast::Type::Indexed {
                        index: Some(index), ..
                    } = &declaration.ports[0].ty
                    else {
                        panic!("parameter-sized port");
                    };
                    assert_eq!(
                        eval_type_argument(
                            index,
                            declaration.params.params[0].bound.as_ref().unwrap(),
                            &env,
                            &functions
                        ),
                        Some(consteval::Value::Integer(3))
                    );
                }
                _ => {}
            }
        }
    }
}

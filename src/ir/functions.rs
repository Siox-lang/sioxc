//! Resolved function and nominal-owner index used by IR lowering.

use std::collections::HashMap;

use crate::resolve::{is_compiler_trait, DefId, Resolved};
use crate::syntax::ast;

use super::OperatorImpls;

/// A built-in function of `core::intrinsics`, by what it computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intrinsic {
    /// A one-argument `real` function.
    Real(crate::ir::RealFunction),
    /// `pow(x, y)`.
    Pow,
    /// `to_bits(x)`: a real's IEEE-754 bit pattern, as a `natural`.
    ToBits,
}

/// Functions available to lowering and constant evaluation.
///
/// Module-level and foreign functions use the resolver's stable declaration
/// identity, so equal leaf names in different modules cannot overwrite one
/// another. Static associated functions do not yet receive their own `DefId`;
/// they remain in a deliberately separate `Type::name` registry whose owner
/// is still the resolver-selected nominal type or entity identity.
pub struct FunctionIndex<'a> {
    /// Resolution this index was built over, for definition lookup.
    resolved: &'a Resolved,
    /// Module-level and foreign functions, by declaration identity.
    free: HashMap<DefId, &'a ast::FnDecl>,
    /// Static associated functions, keyed by `Type::name` because they do
    /// not yet receive a `DefId` of their own.
    /// Keyed owner first, then name, so a lookup borrows both.
    associated: HashMap<String, HashMap<String, &'a ast::FnDecl>>,
    /// The impl declaring each static associated function, by the
    /// function's span: its parameters bind from a call's applied type.
    owners: HashMap<crate::diag::Span, &'a ast::ImplDecl>,
    /// Concrete operator implementations, keyed by source symbol and resolved
    /// owner type. Each candidate retains the impl's declared input type for
    /// overload selection; the function body remains ordinary Siox source and
    /// is inlined by the IR consumer that selected it.
    operators: OperatorImpls<'a>,
    /// Source-declared operator implementations over unconstrained `[T]`.
    /// Their loop-shaped bodies are expanded by Process lowering, while each
    /// element still dispatches through its concrete source implementation.
    blanket_array_operators: HashMap<String, &'a ast::FnDecl>,
    /// Exact `impl From<Source> for Target` bodies, keyed by both nominal
    /// identities so equal leaves in different modules cannot collide.
    conversions: HashMap<(String, String), &'a ast::FnDecl>,
    /// `impl Into<T> for S` bodies by the checker's `(T, S)` keys.
    intos: HashMap<(String, String), &'a ast::FnDecl>,
    /// Functions of an `extern "intrinsic"` block (`core::intrinsics`): the
    /// compiler emits them natively instead of calling a foreign symbol.
    intrinsics: std::collections::HashSet<DefId>,
    /// The modules declaring each enum (`true`) or struct (`false`) name,
    /// built on first use: a nominal key looked for namesakes by scanning
    /// every definition, std's included, on each call.
    /// Owned, so the index stays covariant in its borrow.
    namesakes: std::sync::OnceLock<[HashMap<String, Vec<Option<String>>>; 2]>,
    /// The newtypes over arrays (`unsigned`), by nominal key.
    vectors: std::collections::HashSet<String>,
    /// Each enum's variants by name, as the numbers the source gives them.
    enum_numbers: HashMap<String, HashMap<String, u64>>,
}

impl<'a> FunctionIndex<'a> {
    /// Record the newtypes over arrays, as `array_families` finds them.
    pub fn set_vectors(&mut self, vectors: std::collections::HashSet<String>) {
        self.vectors = vectors;
    }

    /// Record the numbers of the enums, as `enum_discriminants` finds them.
    pub fn set_enum_numbers(&mut self, numbers: HashMap<String, HashMap<String, u64>>) {
        self.enum_numbers = numbers;
    }

    /// The number the source gives the variant `path` names, unless an
    /// `impl From` of its enum says what `integer(path)` is.
    pub fn variant_number(&self, path: &ast::Path) -> Option<i64> {
        let (enumeration, variant) = self.enum_variant_key(path)?;
        if self.get_conversion("integer", &enumeration).is_some() {
            return None;
        }
        Some(*self.enum_numbers.get(&enumeration)?.get(&variant)? as i64)
    }

    /// Whether running `function` on plain integers gives what it declares:
    /// not for a vector, whose `not x` complements a width and whose `x - 1`
    /// wraps, nor for a `real`.
    pub(in crate::ir) fn runs_on_integers(&self, function: &ast::FnDecl) -> bool {
        let parameters = function.params.iter().filter_map(|p| p.ty.as_ref());
        !parameters.chain(&function.ret).any(|ty| {
            matches!(ty, ast::Type::Indexed { .. })
                || self
                    .type_head_key(ty)
                    .is_some_and(|key| key == "real" || self.vectors.contains(&key))
        })
    }

    /// Build the index over one resolution's definitions.
    pub fn new(resolved: &'a Resolved) -> Self {
        Self {
            resolved,
            free: HashMap::new(),
            associated: HashMap::new(),
            owners: HashMap::new(),
            operators: OperatorImpls::default(),
            blanket_array_operators: HashMap::new(),
            conversions: HashMap::new(),
            intos: HashMap::new(),
            intrinsics: std::collections::HashSet::new(),
            namesakes: std::sync::OnceLock::new(),
            vectors: Default::default(),
            enum_numbers: HashMap::new(),
        }
    }

    /// Register the executable body of an exact `From<Source>` conversion.
    pub fn insert_conversion_impl(&mut self, implementation: &'a ast::ImplDecl) {
        let Some(trait_path) = implementation.trait_.as_ref() else {
            return;
        };
        if self.trait_path_key(trait_path).as_deref() == Some("Into") {
            self.insert_into_impl(implementation);
            return;
        }
        if self.trait_path_key(trait_path).as_deref() != Some("From") {
            return;
        }
        let Some(target) = self.type_head_key(&implementation.target) else {
            return;
        };
        // `impl<T> From<T> for Box<T>` converts any source (#608), and
        // `From<[T; N]>` any array.
        let array_source = implementation
            .trait_args
            .first()
            .and_then(ast::GenericArg::as_type)
            .is_some_and(|ty| generic_array_type(&ty, implementation));
        let Some(source) = implementation
            .trait_args
            .first()
            .and_then(|argument| match argument {
                _ if array_source => Some("*[]".to_string()),
                ast::GenericArg::Positional(ast::Expr::Path(path))
                    if impl_type_parameter(implementation, path) =>
                {
                    Some("*".to_string())
                }
                ast::GenericArg::PositionalType(ast::Type::Path(path))
                    if impl_type_parameter(implementation, path) =>
                {
                    Some("*".to_string())
                }
                ast::GenericArg::Positional(ast::Expr::Path(path)) => self.type_path_key(path),
                ast::GenericArg::PositionalType(ty) => self.trait_arg_key(ty),
                _ => None,
            })
        else {
            return;
        };
        if let Some(function) = implementation.items.iter().find_map(|item| match item {
            ast::ImplItem::Fn(function) if function.name.text == "from" => Some(function),
            _ => None,
        }) {
            self.conversions.insert((target, source), function);
        }
    }

    /// Register `impl Into<T> for S` under the checker's keys: a head's last
    /// segment, or `[Logic]` for a plain array.
    fn insert_into_impl(&mut self, implementation: &'a ast::ImplDecl) {
        let short = |key: String| key.rsplit("::").next().unwrap_or(&key).to_string();
        let key = |ty: &ast::Type| match ty {
            ast::Type::Indexed {
                base, index: None, ..
            } => Some(format!("{}[]", short(self.type_head_key(base)?))),
            other => self.type_head_key(other).map(short),
        };
        // An array of the impl's own type parameter (`for [T; N]`, `for
        // [[T; C]; R]`): any array, as the checker keys it.
        let source = if generic_array_type(&implementation.target, implementation) {
            Some("*[]".to_string())
        } else {
            key(&implementation.target)
        };
        let Some(source) = source else {
            return;
        };
        let Some(target) = implementation
            .trait_args
            .first()
            .and_then(|argument| match argument {
                // `impl<T> Into<T> for Box<T>`: to whatever `T` binds (#777).
                ast::GenericArg::Positional(ast::Expr::Path(path))
                    if impl_type_parameter(implementation, path) =>
                {
                    Some("*".to_string())
                }
                ast::GenericArg::Positional(ast::Expr::Path(path)) => {
                    self.type_path_key(path).map(short)
                }
                ast::GenericArg::PositionalType(ty) => key(ty),
                _ => None,
            })
        else {
            return;
        };
        if let Some(function) = implementation.items.iter().find_map(|item| match item {
            ast::ImplItem::Fn(function) if function.name.text == "into" => Some(function),
            _ => None,
        }) {
            self.intos.insert((target, source), function);
        }
    }

    /// The `into` body of `impl Into<target> for source`.
    pub fn get_into(&self, target: &str, source: &str) -> Option<&'a ast::FnDecl> {
        self.intos
            .get(&(target.to_string(), source.to_string()))
            .or_else(|| self.intos.get(&("*".to_string(), source.to_string())))
            .copied()
    }

    /// Select the exact source/target conversion body.
    pub fn get_conversion(&self, target: &str, source: &str) -> Option<&'a ast::FnDecl> {
        self.conversions
            .get(&(target.to_string(), source.to_string()))
            .or_else(|| {
                source
                    .ends_with("[]")
                    .then(|| {
                        self.conversions
                            .get(&(target.to_string(), "*[]".to_string()))
                    })
                    .flatten()
            })
            .or_else(|| self.conversions.get(&(target.to_string(), "*".to_string())))
            .copied()
    }

    /// Register an `extern` block's functions; an `"intrinsic"` one's are
    /// the compiler's built-ins.
    pub fn insert_extern(&mut self, abi: &str, functions: &'a [ast::FnDecl]) {
        for function in functions {
            self.insert_free(function);
            if abi == "intrinsic" {
                if let Some(id) = self.resolved.declared(function.name.span) {
                    self.intrinsics.insert(id);
                }
            }
        }
    }

    /// The built-in operation `function` is, when it is an intrinsic.
    pub fn intrinsic(&self, function: &ast::FnDecl) -> Option<Intrinsic> {
        let id = self.resolved.declared(function.name.span)?;
        if !self.intrinsics.contains(&id) {
            return None;
        }
        match function.name.text.as_str() {
            "pow" => Some(Intrinsic::Pow),
            "to_bits" => Some(Intrinsic::ToBits),
            name => crate::ir::RealFunction::from_name(name).map(Intrinsic::Real),
        }
    }

    /// Register a module-level or foreign function declaration.
    pub fn insert_free(&mut self, function: &'a ast::FnDecl) {
        if let Some(id) = self.resolved.declared(function.name.span) {
            self.free.insert(id, function);
        }
    }

    /// Register a static associated function, replacing an inherited default.
    pub fn insert_associated(&mut self, key: String, function: &'a ast::FnDecl) {
        let (owner, name) = split_associated_key(&key);
        self.associated
            .entry(owner.to_owned())
            .or_default()
            .insert(name.to_owned(), function);
    }

    /// Record the impl declaring `function`.
    pub fn insert_owner(&mut self, function: &'a ast::FnDecl, owner: &'a ast::ImplDecl) {
        self.owners.insert(function.span, owner);
    }

    /// The impl declaring `function`, when it is a static associated one.
    pub fn owner(&self, function: &ast::FnDecl) -> Option<&'a ast::ImplDecl> {
        self.owners.get(&function.span).copied()
    }

    /// Register an inherited static default unless the impl overrides it.
    pub fn insert_associated_default(&mut self, key: String, function: &'a ast::FnDecl) {
        let (owner, name) = split_associated_key(&key);
        self.associated
            .entry(owner.to_owned())
            .or_default()
            .entry(name.to_owned())
            .or_insert(function);
    }

    /// Register the executable body of one operator impl: a named trait's
    /// method (`Add::add`) or a `BinaryOperator`'s `apply`. Blanket
    /// `[T]` declarations are indexed separately from concrete nominal owners;
    /// Process lowering expands their loop shape before selecting element
    /// implementations.
    pub fn insert_operator_impl(&mut self, implementation: &'a ast::ImplDecl) {
        let Some(trait_path) = implementation.trait_.as_ref() else {
            return;
        };
        let trait_key = self.trait_path_key(trait_path);
        if matches!(trait_key.as_deref(), Some("Eq" | "Ord")) {
            self.insert_comparison_impl(implementation);
            return;
        }
        let Some(trait_key) = trait_key else {
            return;
        };
        // A `UnaryOperator<"op", Out>` files under its symbol as a
        // `BinaryOperator` does; its receiver-only `apply` is told apart by
        // its parameters (`get_unary_operator`).
        let unary_custom = trait_key == "UnaryOperator";
        let custom = trait_key == "BinaryOperator" || unary_custom;
        let (symbol, method) = if custom {
            let Some(symbol) =
                implementation
                    .trait_args
                    .first()
                    .and_then(|argument| match argument {
                        ast::GenericArg::Positional(ast::Expr::StrLit { text, .. }) => {
                            Some(text.clone())
                        }
                        _ => None,
                    })
            else {
                return;
            };
            (symbol, "apply")
        } else if trait_key == "Index" {
            // `value[index]` on a type's own contract, selected by the index's
            // type as an operator by its right operand: `Index<integer, _>`
            // and `Index<Range, _>` may both exist.
            ("[]".to_string(), "index")
        } else {
            match (
                ast::operator_trait_symbol(&trait_key),
                ast::operator_trait_method(&trait_key),
            ) {
                (Some(symbol), Some(method)) => (symbol.to_string(), method),
                _ => return,
            }
        };
        if is_blanket_array_impl(implementation) {
            if let Some(function) = implementation.items.iter().find_map(|item| match item {
                ast::ImplItem::Fn(function) if function.name.text == method => Some(function),
                _ => None,
            }) {
                self.blanket_array_operators.insert(symbol, function);
            }
            return;
        }
        let Some(owner) = self.type_head_key(&implementation.target) else {
            return;
        };
        // `Not<Out>` and `Neg<Out>` have no `Rhs`. A right operand that is
        // the impl's own type parameter (`impl<T> Add<T, ..> for Box<T>`)
        // takes whatever the checker bound it to: `*`, matched after the
        // exact inputs (#608).
        let type_parameter = |path: &ast::Path| impl_type_parameter(implementation, path);
        let input = (!matches!(trait_key.as_str(), "Not" | "Neg") && !unary_custom)
            .then(|| implementation.trait_args.get(usize::from(custom)))
            .flatten()
            .and_then(|argument| match argument {
                ast::GenericArg::Positional(ast::Expr::Path(path)) if type_parameter(path) => {
                    Some("*".to_string())
                }
                ast::GenericArg::PositionalType(ast::Type::Path(path)) if type_parameter(path) => {
                    Some("*".to_string())
                }
                ast::GenericArg::Positional(ast::Expr::Path(path)) => self.type_path_key(path),
                ast::GenericArg::PositionalType(ty) => self.type_head_key(ty),
                _ => None,
            });
        for item in &implementation.items {
            let ast::ImplItem::Fn(function) = item else {
                continue;
            };
            if function.name.text == method {
                self.operators
                    .entry(&symbol, owner.clone())
                    .push((function, input.clone()));
            }
        }
    }

    /// Register an `Eq`/`Ord` impl's methods under the comparison each one
    /// answers (`lt` under `<`), so comparisons select by right operand type
    /// as operators do. Trait defaults the impl omits are added by
    /// [`Self::insert_comparison_default`].
    fn insert_comparison_impl(&mut self, implementation: &'a ast::ImplDecl) {
        let Some(owner) = self.type_head_key(&implementation.target) else {
            return;
        };
        let input = self.comparison_input(implementation);
        for item in &implementation.items {
            let ast::ImplItem::Fn(function) = item else {
                continue;
            };
            if let Some(symbol) = comparison_symbol(&function.name.text) {
                self.operators
                    .entry(symbol, owner.clone())
                    .push((function, input.clone()));
            }
        }
    }

    /// Register a comparison trait's default method (`gt`, `ge`, `ne`) for an
    /// `Eq`/`Ord` impl that does not override it.
    pub fn insert_comparison_default(
        &mut self,
        implementation: &'a ast::ImplDecl,
        function: &'a ast::FnDecl,
    ) {
        let Some(symbol) = comparison_symbol(&function.name.text) else {
            return;
        };
        let overridden = implementation.items.iter().any(
            |item| matches!(item, ast::ImplItem::Fn(own) if own.name.text == function.name.text),
        );
        let Some(owner) = self.type_head_key(&implementation.target) else {
            return;
        };
        if !overridden {
            let input = self.comparison_input(implementation);
            self.operators.entry(symbol, owner).push((function, input));
        }
    }

    /// The right operand type of `impl Eq<Rhs>` / `impl Ord<Rhs>`.
    fn comparison_input(&self, implementation: &ast::ImplDecl) -> Option<String> {
        implementation
            .trait_args
            .first()
            .and_then(|argument| match argument {
                // The impl's own type parameter (`Eq<T>` of `impl<T: Eq<T>>`)
                // takes any operand, as `insert_operator_impl` records it: as
                // `T` it matched none, and `p == 7` compared raw bits (#777).
                ast::GenericArg::Positional(ast::Expr::Path(path))
                    if impl_type_parameter(implementation, path) =>
                {
                    Some("*".to_string())
                }
                ast::GenericArg::Positional(ast::Expr::Path(path)) => self.type_path_key(path),
                ast::GenericArg::PositionalType(ast::Type::Path(path))
                    if impl_type_parameter(implementation, path) =>
                {
                    Some("*".to_string())
                }
                ast::GenericArg::PositionalType(ty) => self.type_head_key(ty),
                _ => None,
            })
    }

    /// Select a binary operator body by exact right-operand type. A kernel
    /// integer literal may adopt the owner type, matching the type checker's
    /// contextual literal rule. A missing actual type is accepted only when
    /// the owner has one candidate, so ambiguity never depends on declaration
    /// order.
    pub fn get_binary_operator(
        &self,
        symbol: &str,
        owner: &str,
        input: Option<&str>,
    ) -> Option<&'a ast::FnDecl> {
        let candidates = self.operators.get(symbol, owner)?;
        // The impl's declared input, else its parameter's type; `Self` is
        // the owner. Borrowed where it can be: this runs per candidate.
        let matches = |function: &ast::FnDecl, declared: &Option<String>, wanted: &str| {
            let from_parameter;
            let input = match declared {
                Some(declared) => declared.as_str(),
                None => {
                    from_parameter = function
                        .params
                        .iter()
                        .find(|parameter| !parameter.is_self)
                        .and_then(|parameter| parameter.ty.as_ref())
                        .and_then(|ty| self.type_head_key(ty));
                    match &from_parameter {
                        Some(input) => input.as_str(),
                        None => return false,
                    }
                }
            };
            (if input == "Self" { owner } else { input }) == wanted
        };
        match input {
            Some(input) => candidates
                .iter()
                .find(|(function, declared)| matches(function, declared, input))
                .or_else(|| {
                    candidates
                        .iter()
                        .find(|(_, declared)| declared.as_deref() == Some("*"))
                })
                .or_else(|| {
                    if input == "integer" {
                        candidates
                            .iter()
                            .find(|(function, declared)| matches(function, declared, owner))
                    } else {
                        None
                    }
                })
                .map(|(function, _)| *function),
            // A kernel owner's operator is chosen by its right operand only:
            // `impl Mul<Complex, Complex> for integer` is no `integer * x` (#530).
            None if candidates.len() == 1 && !matches!(owner, "integer" | "natural" | "real") => {
                candidates.first().map(|(function, _)| *function)
            }
            None => None,
        }
    }

    /// Select the receiver-only `apply(self)` implementation of a unary
    /// operator. Input/output trait parameters describe its contract but do
    /// not add a runtime argument.
    pub fn get_unary_operator(&self, symbol: &str, owner: &str) -> Option<&'a ast::FnDecl> {
        self.operators
            .get(symbol, owner)?
            .iter()
            .find_map(|(function, _)| {
                (function
                    .params
                    .iter()
                    .filter(|parameter| !parameter.is_self)
                    .count()
                    == 0)
                    .then_some(*function)
            })
    }

    /// Whether source declares an unconstrained-array lift with this runtime
    /// arity. The body establishes availability; Process lowering expands its
    /// element loop and then executes concrete element `apply` bodies.
    pub fn has_blanket_array_operator(&self, symbol: &str, argument_count: usize) -> bool {
        self.blanket_array_operators
            .get(symbol)
            .is_some_and(|function| {
                function
                    .params
                    .iter()
                    .filter(|parameter| !parameter.is_self)
                    .count()
                    == argument_count
            })
    }

    /// Look up an associated declaration after the caller has resolved the
    /// receiver/owner type. This is used by Process lowering for ordinary
    /// method syntax, whose callee is a field expression rather than a path.
    pub fn get_associated(&self, owner: &str, name: &str) -> Option<&'a ast::FnDecl> {
        if let Some(function) = self.associated.get(owner).and_then(|f| f.get(name)) {
            return Some(function);
        }
        // A runtime `Char` store is a `String` or a `Vec<Char>`, one type once
        // checked: a method `String` does not declare is `Vec`'s (`pop`,
        // `last`, #773).
        let lang = |item: &str| {
            self.resolved
                .lang(item)
                .and_then(|id| self.nominal_type_key(id))
        };
        if lang("String").as_deref() == Some(owner) {
            if let Some(function) = lang("vec")
                .and_then(|vec| self.associated.get(&vec))
                .and_then(|functions| functions.get(name))
            {
                return Some(function);
            }
        }
        // A testbench local through a view (`let bus: Stream StreamSource`)
        // names its view or its struct, while the view's methods are
        // indexed under `StreamSource@Stream` (#565). The checker allows the
        // call only through a view, so the one view declaring it is meant.
        let leaf = owner.rsplit("::").next().unwrap_or(owner);
        let mut views = self
            .associated
            .iter()
            .filter(|(key, _)| {
                key.split_once('@')
                    .is_some_and(|(view, target)| view == leaf || target == leaf)
            })
            .filter_map(|(_, functions)| functions.get(name));
        let function = views.next();
        if let Some(function) = function {
            if views.next().is_none() {
                return Some(*function);
            }
            return None;
        }
        // A blanket impl's method (`impl<T> ToString for T`): every type's.
        self.associated
            .get("*")
            .and_then(|functions| functions.get(name))
            .copied()
    }

    /// Retrieve a free function using a canonical callee's resolved identity.
    pub(crate) fn get_definition(&self, definition: DefId) -> Option<&'a ast::FnDecl> {
        self.free
            .get(&definition)
            .copied()
            .or_else(|| self.impl_member(definition))
    }

    /// An impl's own function called unqualified from that impl's body
    /// (`double(x)` in `impl Top`): the impl scope binds the name as a local
    /// at the function's declaration (#292, #391).
    fn impl_member(&self, id: DefId) -> Option<&'a ast::FnDecl> {
        if self.resolved.kind_of(id) != Some(crate::resolve::DefKind::Local) {
            return None;
        }
        let span = self.resolved.def(id)?.span?;
        self.associated
            .values()
            .flat_map(|functions| functions.values())
            .find(|function| function.name.span == span)
            .copied()
    }

    /// Stable owner key for an already-resolved nominal type. This is the
    /// typed-expression counterpart of [`Self::type_head_key`].
    pub fn nominal_type_key(&self, id: DefId) -> Option<String> {
        match self.resolved.kind_of(id)? {
            crate::resolve::DefKind::Enum => self.enum_id_key(id),
            crate::resolve::DefKind::Struct => self.struct_id_key(id),
            crate::resolve::DefKind::TypeAlias => self.resolved.qualified_name(id),
            _ => self.resolved.qualified_name(id),
        }
    }

    /// Canonicalize a checked nominal name through the same collision policy
    /// used when implementation declarations enter this index. Checked array
    /// families may retain their fully qualified identity
    /// (`std::bits::unsigned`) while the unique std declaration deliberately
    /// keeps the compact `unsigned` dispatch key; both spellings must select
    /// the same source implementation.
    pub fn canonical_type_key(&self, key: &str) -> String {
        if !key.contains("::") {
            return key.to_string();
        }
        self.resolved
            .defs()
            .iter()
            .enumerate()
            .find_map(|(index, _definition)| {
                let id = DefId(u32::try_from(index).ok()?);
                (self.resolved.qualified_name_str(id) == Some(key))
                    .then(|| self.nominal_type_key(id))
                    .flatten()
            })
            .unwrap_or_else(|| key.to_string())
    }

    /// Resolve a call expression to the declaration selected by name
    /// resolution, falling back to the separate associated-function registry.
    pub fn get(&self, callee: &ast::Expr) -> Option<&'a ast::FnDecl> {
        if let ast::Expr::Path(path) = callee {
            if let Some(id) = self.resolved.resolved(path.span) {
                if self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Fn) {
                    return self.free.get(&id).copied();
                }
                if let Some(function) = self.impl_member(id) {
                    return Some(function);
                }
            }
            if let Some(key) = self.associated_path_key(path) {
                let (owner, name) = split_associated_key(&key);
                return self.associated.get(owner)?.get(name).copied();
            }
        }
        None
    }

    /// Stable table key for a module constant declaration. Implementation
    /// constants have no module-level declaration identity and deliberately
    /// retain their local leaf spelling.
    pub fn constant_decl_key(&self, constant: &ast::ConstDecl) -> String {
        self.resolved
            .declared(constant.name.span)
            .filter(|id| self.resolved.kind_of(*id) == Some(crate::resolve::DefKind::Const))
            .filter(|id| !self.impl_constant(*id))
            .and_then(|id| self.resolved.qualified_name(id))
            .unwrap_or_else(|| constant.name.text.clone())
    }

    /// Resolver-selected key for a constant path. A bare implementation
    /// constant or function parameter is local and falls back to its leaf;
    /// multi-segment non-constant paths (notably enum variants) return `None`.
    pub fn constant_path_key(&self, path: &ast::Path) -> Option<String> {
        if let Some(id) = self.resolved.resolved(path.span) {
            if self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Const)
                && !self.impl_constant(id)
            {
                return self.resolved.qualified_name(id);
            }
        }
        match path.segments.as_slice() {
            [name] => Some(name.text.clone()),
            _ => None,
        }
    }

    /// An impl's own `const`: lowering keys it by leaf, and the resolver now
    /// gives it a `Const` identity where main bound it as a local.
    // stage-1 seam: removed by the checker slice
    fn impl_constant(&self, id: crate::resolve::DefId) -> bool {
        use crate::resolve::DefinitionPath;
        matches!(
            self.resolved.persistent_id(id).map(|id| &id.path),
            Some(DefinitionPath::Named { parent: Some(parent), .. })
                if matches!(**parent, DefinitionPath::Implementation { .. })
        )
    }

    /// Constant key for scalar/struct paths (`N`, `a::N`, `K.field`). Indexing
    /// is handled by the separate constant-array table, whose base uses this
    /// same helper.
    pub fn constant_expr_key(&self, expression: &ast::Expr) -> Option<String> {
        match expression {
            ast::Expr::Path(path) => self.constant_path_key(path),
            ast::Expr::Field { base, field, .. } => {
                Some(format!("{}.{}", self.constant_expr_key(base)?, field.text))
            }
            // An element of a constant struct table, `SA[0].a` (#229).
            ast::Expr::Index { base, index, .. } => match index.as_ref() {
                ast::Expr::Int { text, .. } => Some(format!(
                    "{}[{}]",
                    self.constant_expr_key(base)?,
                    text.replace('_', "").parse::<i64>().ok()?
                )),
                _ => None,
            },
            _ => None,
        }
    }

    /// Stable table key for a module type-alias declaration.
    pub fn type_alias_decl_key(&self, name: &ast::Ident) -> String {
        self.resolved
            .declared(name.span)
            .filter(|id| self.resolved.kind_of(*id) == Some(crate::resolve::DefKind::TypeAlias))
            .and_then(|id| self.resolved.qualified_name(id))
            .unwrap_or_else(|| name.text.clone())
    }

    /// Stable table key for an enum declaration.
    pub fn enum_decl_key(&self, name: &ast::Ident) -> String {
        self.resolved
            .declared(name.span)
            .filter(|id| self.resolved.kind_of(*id) == Some(crate::resolve::DefKind::Enum))
            .and_then(|id| self.enum_id_key(id))
            .unwrap_or_else(|| name.text.clone())
    }

    /// Resolver-selected identity of a path that names an enum.
    pub fn enum_path_key(&self, path: &ast::Path) -> Option<String> {
        let id = self.resolved.resolved(path.span)?;
        (self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Enum))
            .then(|| self.enum_id_key(id))
            .flatten()
    }

    /// Enum named directly by a type/call path, or by the owner portion of
    /// `Enum::new`.
    pub fn enum_owner_key(&self, path: &ast::Path) -> Option<String> {
        self.enum_path_key(path).or_else(|| {
            let owner = path.segments.get(path.segments.len().checked_sub(2)?)?;
            let id = self.resolved.resolved(owner.span)?;
            (self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Enum))
                .then(|| self.enum_id_key(id))
                .flatten()
        })
    }

    /// Stable table key for a struct declaration.
    pub fn struct_decl_key(&self, name: &ast::Ident) -> String {
        self.resolved
            .declared(name.span)
            .filter(|id| self.resolved.kind_of(*id) == Some(crate::resolve::DefKind::Struct))
            .and_then(|id| self.struct_id_key(id))
            .unwrap_or_else(|| name.text.clone())
    }

    /// Resolver-selected identity of a path that names a struct.
    pub fn struct_path_key(&self, path: &ast::Path) -> Option<String> {
        // Internal declaration-layout paths carry the declaration span, not a
        // separate source use. Both identify the same nominal struct; never
        // resolve a missing identity from its leaf spelling.
        let id = self
            .resolved
            .resolved(path.span)
            .or_else(|| self.resolved.declared(path.span))?;
        (self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Struct))
            .then(|| self.struct_id_key(id))
            .flatten()
    }

    /// Resolver-selected identity of a path that names an entity. Entities
    /// are not value constructors, but they may own static associated
    /// functions and therefore need the same stable owner identity as types.
    pub fn entity_path_key(&self, path: &ast::Path) -> Option<String> {
        let id = self.resolved.resolved(path.span)?;
        (self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Entity))
            .then(|| self.resolved.qualified_name(id))
            .flatten()
    }

    /// Stable table key for a view declaration.
    pub fn view_decl_key(&self, name: &ast::Ident) -> String {
        self.resolved
            .declared(name.span)
            .filter(|id| self.resolved.kind_of(*id) == Some(crate::resolve::DefKind::View))
            .and_then(|id| self.view_id_key(id))
            .unwrap_or_else(|| name.text.clone())
    }

    /// Resolver-selected identity of a path that names a view.
    pub fn view_path_key(&self, path: &ast::Path) -> Option<String> {
        let id = self.resolved.resolved(path.span)?;
        (self.resolved.kind_of(id) == Some(crate::resolve::DefKind::View))
            .then(|| self.view_id_key(id))
            .flatten()
    }

    /// Stable table key for a trait declaration. Compiler hook traits retain
    /// their canonical leaf key; ordinary traits use their qualified identity.
    pub fn trait_decl_key(&self, name: &ast::Ident) -> String {
        let Some(id) = self.resolved.declared(name.span) else {
            return name.text.clone();
        };
        if is_compiler_trait(self.resolved, id) {
            name.text.clone()
        } else {
            self.resolved
                .qualified_name(id)
                .unwrap_or_else(|| name.text.clone())
        }
    }

    /// Resolver-selected identity of a path that names a trait.
    pub fn trait_path_key(&self, path: &ast::Path) -> Option<String> {
        self.trait_key(self.resolved.resolved(path.span)?)
    }

    /// The key a trait definition is registered under.
    pub fn trait_key(&self, id: DefId) -> Option<String> {
        if is_compiler_trait(self.resolved, id) {
            self.resolved
                .def(id)
                .map(|definition| definition.name.clone())
        } else {
            (self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Trait))
                .then(|| self.resolved.qualified_name(id))
                .flatten()
        }
    }

    /// Nominal type named directly by a constructor path, or by the owner of
    /// `T::new`. Every declared owner uses its identity-preserving key.
    pub fn type_owner_key(&self, path: &ast::Path) -> Option<String> {
        let type_key = |id: DefId| match self.resolved.kind_of(id)? {
            crate::resolve::DefKind::Enum => self.enum_id_key(id),
            crate::resolve::DefKind::TypeAlias => self.resolved.qualified_name(id),
            crate::resolve::DefKind::Struct => self.struct_id_key(id),
            _ => None,
        };
        self.resolved
            .resolved(path.span)
            .and_then(type_key)
            .or_else(|| {
                matches!(path.segments.last()?.text.as_str(), "default" | "new").then_some(())?;
                let owner = path.segments.get(path.segments.len().checked_sub(2)?)?;
                self.resolved.resolved(owner.span).and_then(type_key)
            })
    }

    /// Stable lookup key for `Type::function`, based on the resolved owner
    /// rather than the spelling at the call site.  Thus an imported
    /// `Pair::tag` and its fully qualified `a::record::Pair::tag` spelling
    /// select the same implementation without conflating another module's
    /// `Pair`.
    pub(crate) fn associated_path_key(&self, path: &ast::Path) -> Option<String> {
        let function = path.segments.last()?;
        let owner = path.segments.get(path.segments.len().checked_sub(2)?)?;
        let id = self.resolved.resolved(owner.span)?;
        let owner = match self.resolved.kind_of(id)? {
            crate::resolve::DefKind::Enum => self.enum_id_key(id),
            crate::resolve::DefKind::TypeAlias => self.resolved.qualified_name(id),
            crate::resolve::DefKind::Struct => self.struct_id_key(id),
            crate::resolve::DefKind::Entity => self.resolved.qualified_name(id),
            _ => None,
        }?;
        Some(format!("{owner}::{}", function.text))
    }

    /// Enum identity and variant leaf selected by a variant expression path.
    pub fn enum_variant_key(&self, path: &ast::Path) -> Option<(String, String)> {
        let variant = self.resolved.resolved(path.span)?;
        let definition = self.resolved.def(variant)?;
        if definition.kind != crate::resolve::DefKind::EnumVariant {
            return None;
        }
        let written_owner = path
            .segments
            .get(path.segments.len().checked_sub(2)?)
            .and_then(|name| self.resolved.resolved(name.span))
            .filter(|id| self.resolved.kind_of(*id) == Some(crate::resolve::DefKind::Enum));
        let owner = self.enum_id_key(written_owner.or(definition.parent)?)?;
        Some((owner, definition.name.clone()))
    }

    /// Preserve the ordinary leaf in the common case and qualify colliding
    /// enum leaves. Output metadata is user-facing, while the qualified form
    /// remains injective when separate modules both declare (for example)
    /// `State`. A canonical standard-library enum retains its historical leaf
    /// key so compiler-known `Bool`, `Logic`, and `Ordering` tables do not move
    /// merely because user code declares a namesake; that user declaration is
    /// the one that receives a qualified key.
    fn enum_id_key(&self, id: DefId) -> Option<String> {
        self.nominal_id_key(id, true)
    }

    /// The key of an enum (`enumerated`) or struct: its name, qualified when
    /// another module declares the same name, unless only this one is std's.
    fn nominal_id_key(&self, id: DefId, enumerated: bool) -> Option<String> {
        let definition = self.resolved.def(id)?;
        let namesakes = self.namesakes.get_or_init(|| {
            let mut index: [HashMap<String, Vec<Option<String>>>; 2] = Default::default();
            for other in self.resolved.defs() {
                let kind = match other.kind {
                    crate::resolve::DefKind::Enum => 1,
                    crate::resolve::DefKind::Struct => 0,
                    _ => continue,
                };
                index[kind]
                    .entry(other.name.clone())
                    .or_default()
                    .push(other.module.clone());
            }
            index
        });
        let mut colliders = namesakes[usize::from(enumerated)]
            .get(definition.name.as_str())
            .into_iter()
            .flatten()
            .filter(|module| **module != definition.module)
            .peekable();
        let collides = colliders.peek().is_some();
        let is_std = definition
            .module
            .as_deref()
            .is_some_and(crate::resolve::is_library_module);
        let other_std = colliders.any(|module| {
            module
                .as_deref()
                .is_some_and(crate::resolve::is_library_module)
        });
        if collides && (!is_std || other_std) {
            self.resolved.qualified_name(id)
        } else {
            Some(definition.name.clone())
        }
    }

    /// Struct counterpart of [`Self::enum_id_key`]. Standard vector/kernel
    /// newtypes retain their historical short keys; a user namesake receives
    /// a qualified key, while unrelated user collisions qualify both sides.
    fn struct_id_key(&self, id: DefId) -> Option<String> {
        self.nominal_id_key(id, false)
    }

    /// View counterpart of [`Self::struct_id_key`]. The common case remains
    /// readable; equal leaves in separate modules qualify both identities.
    fn view_id_key(&self, id: DefId) -> Option<String> {
        let definition = self.resolved.def(id)?;
        let collides = self.resolved.defs().iter().any(|other| {
            other.kind == crate::resolve::DefKind::View
                && other.name == definition.name
                && other.module != definition.module
        });
        if collides {
            self.resolved.qualified_name(id)
        } else {
            Some(definition.name.clone())
        }
    }

    /// Resolver-selected key for a type-alias use. Non-alias single-segment
    /// paths retain their surface spelling so kernel and local types can use
    /// the same callers without entering the module-alias table.
    pub fn type_alias_path_key(&self, path: &ast::Path) -> Option<String> {
        if let Some(id) = self.resolved.resolved(path.span) {
            if self.resolved.kind_of(id) == Some(crate::resolve::DefKind::TypeAlias) {
                return self.resolved.qualified_name(id);
            }
        }
        match path.segments.as_slice() {
            [name] => Some(name.text.clone()),
            _ => None,
        }
    }

    /// Identity-preserving head name for a path used as a type.
    pub fn type_path_key(&self, path: &ast::Path) -> Option<String> {
        self.enum_path_key(path)
            .or_else(|| self.struct_path_key(path))
            .or_else(|| self.entity_path_key(path))
            .or_else(|| self.type_alias_path_key(path))
            .or_else(|| path.segments.last().map(|name| name.text.clone()))
    }

    /// A trait argument's key: an unconstrained array keeps its `[]`, so
    /// `From<[Logic]>` (a vector) is not `From<Logic>` (one element).
    pub fn trait_arg_key(&self, ty: &ast::Type) -> Option<String> {
        match ty {
            ast::Type::Indexed {
                base, index: None, ..
            } => Some(format!("{}[]", self.type_head_key(base)?)),
            other => self.type_head_key(other),
        }
    }

    /// Identity-preserving head name for a declared type. Applied views carry
    /// both the resolved view and backing identities.
    pub fn type_head_key(&self, ty: &ast::Type) -> Option<String> {
        match ty {
            ast::Type::Path(path) => self.type_path_key(path),
            ast::Type::Generic { base, .. } | ast::Type::Indexed { base, .. } => {
                self.type_head_key(base)
            }
            ast::Type::View { view, target, .. } => Some(format!(
                "{}@{}",
                self.view_path_key(view)?,
                self.type_head_key(target)?
            )),
            ast::Type::Tuple { elems, .. } => Some(crate::types::tuple_struct_name(elems.len())),
        }
    }
}

/// Whether an implementation targets an unconstrained array of one of its
/// own type parameters, as in `impl<T: And<T, T>> And<T, T> for [T]`.
fn is_blanket_array_impl(implementation: &ast::ImplDecl) -> bool {
    let ast::Type::Indexed {
        base, index: None, ..
    } = &implementation.target
    else {
        return false;
    };
    let ast::Type::Path(path) = base.as_ref() else {
        return false;
    };
    let [name] = path.segments.as_slice() else {
        return false;
    };
    implementation
        .params
        .params
        .iter()
        .any(|parameter| parameter.name.text == name.text)
}

/// The comparison operator an `Eq`/`Ord` method answers.
fn comparison_symbol(method: &str) -> Option<&'static str> {
    Some(match method {
        "eq" => "==",
        "ne" => "!=",
        "lt" => "<",
        "le" => "<=",
        "gt" => ">",
        "ge" => ">=",
        _ => return None,
    })
}

/// `"owner::name"` split at its last `::`; an owner path keeps its own.
fn split_associated_key(key: &str) -> (&str, &str) {
    key.rsplit_once("::").unwrap_or(("", key))
}

/// Whether `path` names one of `implementation`'s own type parameters
/// (`T` of `impl<T> Add<T, Box<T>> for Box<T>`): an operator input keyed
/// as `*`, matched after the exact ones, in both lowering paths (#608).
/// Whether `ty` is an array, at any depth, of one of `implementation`'s type
/// parameters (`[T; N]`, `[[T; C]; R]`): such an impl converts any array.
pub(crate) fn generic_array_type(ty: &ast::Type, implementation: &ast::ImplDecl) -> bool {
    let mut ty = ty;
    let mut array = false;
    while let ast::Type::Indexed { base, .. } = ty {
        array = true;
        ty = base;
    }
    array && matches!(ty, ast::Type::Path(path) if impl_type_parameter(implementation, path))
}

pub(crate) fn impl_type_parameter(implementation: &ast::ImplDecl, path: &ast::Path) -> bool {
    matches!(path.segments.as_slice(), [only] if implementation
        .params
        .params
        .iter()
        .any(|parameter| parameter.name.text == only.text && !parameter.is_value()))
}

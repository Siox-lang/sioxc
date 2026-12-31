//! Resolved function and nominal-owner index used by IR lowering.

use std::collections::HashMap;

use crate::resolve::declarations::DeclarationIndex;
use crate::resolve::{compiler_trait_key, DefId, Resolved};
use crate::syntax::ast;
use crate::types::{conversion_heads::ConversionHead, Ty};

use super::{ImplOwner, OperatorCandidates, OperatorImpls, OperatorInput};

/// One selected body can belong to several implementations through a default.
#[derive(Clone, Copy)]
pub(crate) struct SelectedOperator<'a> {
    pub(crate) function: &'a ast::FnDecl,
    pub(crate) implementation: &'a ast::ImplDecl,
}

struct BlanketArrayOperator<'a> {
    body: &'a ast::FnDecl,
    required_trait: DefId,
}

impl BlanketArrayOperator<'_> {
    fn arity(&self) -> usize {
        self.body
            .params
            .iter()
            .filter(|parameter| !parameter.is_self)
            .count()
    }
}

/// A built-in function of `core::intrinsics`, by what it computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intrinsic {
    /// A one-argument `real` function.
    Real(crate::ir::RealFunction),
    /// A two-argument one.
    RealPair(crate::ir::RealPairFunction),
    /// `to_bits(x)`: a real's IEEE-754 bit pattern, as a `natural`.
    ToBits,
    /// `array_push(xs, v)`: one more element in a runtime array.
    ArrayPush,
    /// `array_resize(xs, n)`: a runtime array's first `n` elements, those
    /// added being zero bits.
    ArrayResize,
}

/// Functions available to lowering and constant evaluation.
///
/// Module-level and foreign functions use the resolver's stable declaration
/// identity, so equal leaf names in different modules cannot overwrite one
/// another. Static associated functions sit in a separate registry keyed by
/// their resolved owner and member name.
pub struct FunctionIndex<'a> {
    /// Resolution this index was built over, for definition lookup.
    resolved: &'a Resolved,
    /// Borrowed entities, constants, aliases and free/foreign functions by identity.
    declarations: DeclarationIndex<'a>,
    /// The same computed phase facts owned by Typed/Hierarchy, never a second table.
    enum_values: Option<std::sync::Arc<crate::types::enum_values::EnumValues>>,
    /// The specialized impl's member the checker selected for a call, by the
    /// callee's span: `Tag<integer, 3>::id` names one of several impls that
    /// share an owner and a name.
    specialized_calls: Option<&'a HashMap<crate::diag::Span, DefId>>,
    /// Associated functions and methods by resolved owner, then member
    /// name, so a lookup borrows both.
    associated: HashMap<AssociatedOwner, HashMap<String, &'a ast::FnDecl>>,
    /// The static members several impls of one trait give one owner, by the
    /// type of their first parameter (`TryFrom<integer>`, `TryFrom<signed>`).
    static_overloads: HashMap<(AssociatedOwner, String), Vec<(ConversionHead, &'a ast::FnDecl)>>,
    /// Concrete operator implementations, keyed by source symbol and resolved
    /// owner type. Each candidate retains the impl's declared input type for
    /// overload selection; the function body remains ordinary Siox source and
    /// is inlined by the IR consumer that selected it.
    operators: OperatorImpls<'a>,
    /// Source-declared operator implementations over unconstrained `T[]`.
    /// Their loop-shaped bodies are expanded by Process lowering, while each
    /// element still dispatches through its concrete source implementation.
    blanket_array_operators: HashMap<String, Vec<BlanketArrayOperator<'a>>>,
    /// The bodies of `operators`, by the function's span.
    operator_bodies: std::collections::HashSet<crate::diag::Span>,
    /// The operators whose impl binds `short_circuit`, by the function's span.
    short_circuits: std::collections::HashSet<crate::diag::Span>,
    /// Exact `impl From<Source> for Target` bodies, keyed by both nominal
    /// identities so equal leaves in different modules cannot collide.
    conversions: HashMap<ConversionHead, HashMap<ConversionHead, &'a ast::FnDecl>>,
    /// Functions of an `extern "intrinsic"` block (`core::intrinsics`): the
    /// compiler emits them natively instead of calling a foreign symbol.
    intrinsics: std::collections::HashSet<DefId>,
    /// Functions of an `extern "runtime"` block, which the simulation
    /// runtime implements, with their linker symbols.
    runtime: HashMap<DefId, String>,
    /// What [`Self::shrinks_arrays_named`] found, by name.
    shrinking: std::cell::RefCell<HashMap<String, bool>>,
    /// Whether a function or method of a name may wait, once asked.
    waiting: std::cell::RefCell<HashMap<String, bool>>,
    /// The modules declaring each struct, enum and view name, built on first
    /// use: a nominal key looked for namesakes by scanning every definition,
    /// std's included, on each call.
    /// Owned, so the index stays covariant in its borrow.
    namesakes: std::sync::OnceLock<HashMap<String, Vec<Option<String>>>>,
    /// Each enum's stored code by its source number (`ir::storage`), once
    /// lowering has chosen them. The evaluator keeps reading the numbers.
    enum_codes: std::cell::OnceCell<HashMap<DefId, std::collections::BTreeMap<u64, u64>>>,
    /// [`Self::family_element_enum`] of the families asked for: every value of one asks.
    element_enums: std::cell::RefCell<crate::diag::FastMap<DefId, Option<DefId>>>,
    /// Folded constant words by resolved owner and member projection (`""`,
    /// `.a`, `[3]`), an enum's as its source number. Lowering scopes an
    /// implementation's constants to the instance being lowered; every width
    /// environment reads them by identity, never by a declaration's name.
    pub(in crate::ir) constant_words: HashMap<ConstMember, i64>,
}

/// The last name of what a call of `callee` calls.
fn called_name(callee: &ast::Expr) -> Option<String> {
    match callee {
        ast::Expr::Path(path) => path.segments.last().map(|name| name.text.clone()),
        ast::Expr::Field { field, .. } => Some(field.text.clone()),
        _ => None,
    }
}

/// The owner of associated functions: the implementing owner (`None` for a
/// blanket `impl<T> Tr for T`) and, for the trait-qualified entry of a trait
/// impl's member (`Tr::f(x)` on an owner implementing two traits' `f`), the
/// trait.
pub(crate) type AssociatedOwner = (Option<ImplOwner>, Option<DefId>);

/// A resolved constant and a member projection inside it (`""` for the
/// whole value, `.a`, `[3]`, `[0].a`).
pub(crate) type ConstMember = (DefId, String);

impl<'a> FunctionIndex<'a> {
    /// Build the index over one resolution's definitions.
    pub fn new(resolved: &'a Resolved) -> Self {
        Self {
            resolved,
            declarations: DeclarationIndex::new(resolved),
            enum_values: None,
            specialized_calls: None,
            associated: HashMap::new(),
            static_overloads: HashMap::new(),
            operators: OperatorImpls::default(),
            operator_bodies: Default::default(),
            blanket_array_operators: HashMap::new(),
            short_circuits: Default::default(),
            conversions: HashMap::new(),
            intrinsics: std::collections::HashSet::new(),
            runtime: HashMap::new(),
            shrinking: Default::default(),
            waiting: Default::default(),
            namesakes: std::sync::OnceLock::new(),
            enum_codes: std::cell::OnceCell::new(),
            element_enums: Default::default(),
            constant_words: HashMap::new(),
        }
    }

    /// Entity source declarations share the resolved declaration index.
    pub(crate) fn entity(&self, id: DefId) -> Option<&'a ast::EntityDecl> {
        self.declarations.entity(id)
    }

    pub(crate) fn entity_type_id(&self, ty: &ast::Type) -> Option<DefId> {
        self.declarations.entity_type_id(ty)
    }

    pub(crate) fn normalize_type<'t>(
        &self,
        ty: &'t ast::Type,
    ) -> Option<std::borrow::Cow<'t, ast::Type>>
    where
        'a: 't,
    {
        self.declarations.normalize_type(ty)
    }

    /// Register the executable body of an exact `From<Source>` conversion.
    pub fn insert_conversion_impl(&mut self, implementation: &'a ast::ImplDecl) {
        let Some(trait_path) = implementation.trait_.as_ref() else {
            return;
        };
        if self.trait_path_key(trait_path).as_deref() != Some("From") {
            return;
        }
        let Some(function) = implementation.items.iter().find_map(|item| match item {
            ast::ImplItem::Fn(function) if function.name.text == "from" => Some(function),
            _ => None,
        }) else {
            return;
        };
        let Some(target) = ConversionHead::written(&self.declarations, &implementation.target)
        else {
            return;
        };
        // `impl<T> From<T> for Box<T>` converts any source (#608).
        let Some(source) = implementation
            .trait_args
            .first()
            .and_then(ast::GenericArg::as_type)
            .and_then(|ty| ConversionHead::written(&self.declarations, &ty))
        else {
            return;
        };
        self.conversions
            .entry(target)
            .or_default()
            .insert(source, function);
    }

    /// The exact `assign` body selected before lowering.
    pub fn stored_conversion(&self, definition: DefId) -> Option<&'a ast::FnDecl> {
        self.impl_method(definition)
    }

    /// Select the exact source/target conversion body.
    pub(crate) fn get_conversion(&self, target: &Ty, source: &Ty) -> Option<&'a ast::FnDecl> {
        let target = self.source_head(target)?;
        self.lookup_conversion(&target, source)
    }

    pub(crate) fn get_written_conversion(
        &self,
        target: &ast::Type,
        source: &Ty,
    ) -> Option<&'a ast::FnDecl> {
        let target = ConversionHead::written(&self.declarations, target)?;
        self.lookup_conversion(&target, source)
    }

    fn lookup_conversion(&self, target: &ConversionHead, source: &Ty) -> Option<&'a ast::FnDecl> {
        let candidates = self.conversions.get(target)?;
        let source = self.conversion_head(source)?;
        candidates
            .get(&source)
            .or_else(|| candidates.get(&ConversionHead::Any))
            .copied()
    }

    /// [`Self::conversion_head`], where a runtime array is the `String` or
    /// `Vec` it is, not the fixed array of its elements.
    fn source_head(&self, ty: &Ty) -> Option<ConversionHead> {
        let Ty::Array {
            elem,
            len: 0,
            family: None,
            ..
        } = ty
        else {
            return self.conversion_head(ty);
        };
        let role = match elem.as_ref() {
            Ty::Char => "String",
            _ => "vec",
        };
        Some(ConversionHead::Definition(self.resolved.lang(role)?))
    }

    /// The declaration of a kernel, nominal or packed type.
    pub(crate) fn type_definition(&self, ty: &Ty) -> Option<DefId> {
        match self.conversion_head(ty)? {
            ConversionHead::Definition(id) => Some(id),
            _ => None,
        }
    }

    fn conversion_head(&self, ty: &Ty) -> Option<ConversionHead> {
        ConversionHead::checked(self.resolved, ty)
    }

    /// Register an `extern` block's functions; an `"intrinsic"` one's are
    /// the compiler's built-ins.
    pub fn insert_extern(&mut self, abi: &str, functions: &'a [ast::FnDecl]) {
        for function in functions {
            self.insert_free(function);
            let Some(id) = self.resolved.declared(function.name.span) else {
                continue;
            };
            match abi {
                "intrinsic" => {
                    self.intrinsics.insert(id);
                }
                // `std::fs`'s `write` is `sx_runtime_fs_write`.
                "runtime" => {
                    let path = self.resolved.qualified_name(id).unwrap_or_default();
                    let path = path.strip_prefix("std::").unwrap_or(&path);
                    let symbol = format!("sx_runtime_{}", path.replace("::", "_"));
                    self.runtime.insert(id, symbol);
                }
                _ => {}
            }
        }
    }

    /// The runtime's symbol for `function`, declared `extern "runtime"`.
    pub fn runtime_symbol(&self, function: &ast::FnDecl) -> Option<&str> {
        let id = self.resolved.declared(function.name.span)?;
        self.runtime.get(&id).map(String::as_str)
    }

    /// The built-in operation `function` is, when it is an intrinsic.
    pub fn intrinsic(&self, function: &ast::FnDecl) -> Option<Intrinsic> {
        let id = self.resolved.declared(function.name.span)?;
        if !self.intrinsics.contains(&id) {
            return None;
        }
        match function.name.text.as_str() {
            "to_bits" => Some(Intrinsic::ToBits),
            "array_push" => Some(Intrinsic::ArrayPush),
            "array_resize" => Some(Intrinsic::ArrayResize),
            name => crate::ir::RealFunction::from_name(name)
                .map(Intrinsic::Real)
                .or_else(|| crate::ir::RealPairFunction::from_name(name).map(Intrinsic::RealPair)),
        }
    }

    /// Whether a call in `block` may take elements out of the runtime array
    /// `array` where they are (`array_resize`): one that names a variable of
    /// it, or a method of its own.
    pub(crate) fn shrinks_array_of(&self, array: &ast::Expr, block: &ast::Block) -> bool {
        use crate::syntax::visit::read;
        let names = |expression: &ast::Expr| {
            let mut names = Vec::new();
            read::expr(expression, &mut |_| {}, &mut |part| {
                if let ast::Expr::Path(path) = part {
                    names.extend(path.segments.first().map(|name| name.text.clone()));
                }
            });
            names
        };
        let array = names(array);
        let mut called = Vec::new();
        read::block(block, &mut |_| {}, &mut |expression| {
            let ast::Expr::Call { callee, .. } = expression else {
                return;
            };
            let own = matches!(callee.as_ref(), ast::Expr::Path(_)) && self.get(callee).is_none();
            if own || names(expression).iter().any(|name| array.contains(name)) {
                called.extend(called_name(callee));
            }
        });
        self.calls_resize(called)
    }

    /// Whether a call in `block` that names the variable `name` may take
    /// elements out of an array it holds.
    pub(crate) fn shrinks_variable(&self, name: &str, block: &ast::Block) -> bool {
        use crate::syntax::visit::read;
        let mut called = Vec::new();
        read::block(block, &mut |_| {}, &mut |expression| {
            let ast::Expr::Call { callee, .. } = expression else {
                return;
            };
            let mut named = false;
            read::expr(expression, &mut |_| {}, &mut |part| {
                named |= matches!(part, ast::Expr::Path(path)
                    if path.segments.first().is_some_and(|first| first.text == name));
            });
            if named {
                called.extend(called_name(callee));
            }
        });
        self.calls_resize(called)
    }

    /// Whether a function or method `name` may take elements out of an array.
    pub(crate) fn shrinks_arrays_named(&self, name: &str) -> bool {
        if let Some(known) = self.shrinking.borrow().get(name) {
            return *known;
        }
        let shrinks = self.calls_resize(vec![name.to_string()]);
        (self.shrinking.borrow_mut()).insert(name.to_string(), shrinks);
        shrinks
    }

    /// Whether a function or method `name` may wait (`await`), itself or in
    /// what it calls: by name, as [`Self::shrinks_arrays_named`].
    pub(crate) fn waits_named(&self, name: &str) -> bool {
        if let Some(known) = self.waiting.borrow().get(name) {
            return *known;
        }
        let waits = self.calls(vec![name.to_string()], &|name, _| name == "await");
        (self.waiting.borrow_mut()).insert(name.to_string(), waits);
        waits
    }

    fn calls_resize(&self, pending: Vec<String>) -> bool {
        self.calls(pending, &|_, function| {
            function.is_some_and(|it| self.intrinsic(it) == Some(Intrinsic::ArrayResize))
        })
    }

    /// Whether one of the functions and methods named in `pending`, or one
    /// that they call by name, is `found`: asked of each name, and of each
    /// function of that name.
    fn calls(
        &self,
        mut pending: Vec<String>,
        found: &dyn Fn(&str, Option<&ast::FnDecl>) -> bool,
    ) -> bool {
        let mut seen = std::collections::HashSet::new();
        while let Some(name) = pending.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            if found(&name, None) {
                return true;
            }
            let free = self.declarations.functions();
            let associated = self.associated.values().filter_map(|it| it.get(&name));
            let named = free.filter(|it| it.name.text == name);
            for function in named.chain(associated.copied()) {
                if found(&name, Some(function)) {
                    return true;
                }
                crate::syntax::visit::read::function(function, &mut |_| {}, &mut |expression| {
                    if let ast::Expr::Call { callee, .. } = expression {
                        pending.extend(called_name(callee));
                    }
                });
            }
        }
        false
    }

    /// Register a module-level or foreign function declaration.
    pub fn insert_free(&mut self, function: &'a ast::FnDecl) {
        self.declarations.insert_function(function);
    }

    pub(crate) fn insert_declaration(&mut self, item: &'a ast::Item) {
        self.element_enums.get_mut().clear();
        self.declarations.insert_item(item);
    }

    pub(crate) fn declarations(&self) -> &DeclarationIndex<'a> {
        &self.declarations
    }

    /// Whether struct `fields` lay out a payload enum: the first is the tag
    /// `syntax::sum` generated (`EnumDecl::sum_tag`), known by declaration.
    pub(crate) fn is_sum_overlay(&self, fields: &[crate::ir::LayoutField]) -> bool {
        fields.first().is_some_and(|tag| {
            matches!(tag.layout.kind, crate::ir::LayoutKind::Scalar { owner: Some(owner), .. }
                if self.declarations.enumeration(owner).is_some_and(|tag| tag.sum_tag))
        })
    }

    pub(crate) fn set_enum_values(
        &mut self,
        values: std::sync::Arc<crate::types::enum_values::EnumValues>,
    ) {
        self.enum_values = Some(values);
    }

    /// Store each enum's variants as these codes, by their source numbers.
    pub(crate) fn set_enum_codes(
        &self,
        codes: HashMap<DefId, std::collections::BTreeMap<u64, u64>>,
    ) {
        let stored = self.enum_codes.set(codes);
        debug_assert!(stored.is_ok(), "an enum's codes are assigned once");
    }

    /// The code the variant numbered `number` is stored as: the number itself
    /// before [`Self::set_enum_codes`], and for an enum it left out.
    pub(crate) fn enum_code(&self, owner: DefId, number: u64) -> Option<u64> {
        match self.enum_codes.get().and_then(|codes| codes.get(&owner)) {
            Some(codes) => codes.get(&number).copied(),
            None => Some(number),
        }
    }

    /// The source number of the variant stored as `code`; a code no variant
    /// has is given back as it is.
    pub(crate) fn enum_number(&self, owner: DefId, code: u64) -> u64 {
        self.enum_codes
            .get()
            .and_then(|codes| codes.get(&owner))
            .and_then(|codes| codes.iter().find(|(_, stored)| **stored == code))
            .map_or(code, |(number, _)| *number)
    }

    /// The first variant's source number. Declaration order and discriminants
    /// belong to the shared phase facts.
    pub(crate) fn first_enum_value(&self, owner: DefId) -> Option<u64> {
        let values = self.enum_values.as_deref()?;
        let first = values.members(owner)?.first()?.0;
        values.value(owner, first)
    }

    /// Borrow computed source members, with their source numbers, without
    /// duplicating their phase facts.
    pub(crate) fn enum_members(&self, owner: DefId) -> Option<&[(DefId, Option<i128>)]> {
        self.enum_values.as_deref()?.members(owner)
    }

    /// The source number of a variant, whose code is [`Self::enum_code`]'s.
    pub(crate) fn enum_value(&self, owner: DefId, variant: DefId) -> Option<u64> {
        self.enum_values.as_deref()?.value(owner, variant)
    }

    pub(crate) fn constant_source(&self) -> crate::types::consteval::Source<'_, 'a> {
        let source = crate::types::consteval::Source::new(&self.declarations);
        match self.enum_values.as_deref() {
            Some(values) => source.with_enums(values),
            None => source,
        }
    }

    pub(crate) fn resolved(&self) -> &'a Resolved {
        self.resolved
    }

    /// Register an associated function, replacing an inherited default.
    pub(crate) fn insert_associated(&mut self, owner: AssociatedOwner, function: &'a ast::FnDecl) {
        self.associated
            .entry(owner)
            .or_default()
            .insert(function.name.text.clone(), function);
    }

    /// Register a trait impl's static function among those of the same name
    /// the trait's other impls give `owner`.
    pub(crate) fn insert_static_overload(
        &mut self,
        owner: AssociatedOwner,
        function: &'a ast::FnDecl,
    ) {
        let head = (function.params.first())
            .filter(|parameter| !parameter.is_self)
            .and_then(|parameter| parameter.ty.as_ref())
            .and_then(|ty| ConversionHead::written(&self.declarations, ty));
        if let Some(head) = head {
            (self.static_overloads)
                .entry((owner, function.name.text.clone()))
                .or_default()
                .push((head, function));
        }
    }

    /// The member `name` of `owner` whose first parameter is of type
    /// `argument`, where several impls of a trait declare one.
    pub(crate) fn get_static_overload(
        &self,
        owner: ImplOwner,
        name: &str,
        argument: &Ty,
    ) -> Option<&'a ast::FnDecl> {
        let candidates = (self.static_overloads).get(&((Some(owner), None), name.to_string()))?;
        if candidates.len() < 2 {
            return None;
        }
        let taking = |wanted: &ConversionHead| {
            (candidates.iter()).find_map(|(head, function)| (head == wanted).then_some(*function))
        };
        (self.source_head(argument).as_ref().and_then(taking))
            .or_else(|| {
                (*argument == Ty::Natural).then(|| taking(&self.conversion_head(&Ty::Integer)?))?
            })
            .or_else(|| taking(&ConversionHead::Any))
    }

    pub(crate) fn set_specialized_calls(&mut self, calls: &'a HashMap<crate::diag::Span, DefId>) {
        self.specialized_calls = Some(calls);
    }

    pub(crate) fn impl_method(&self, id: DefId) -> Option<&'a ast::FnDecl> {
        self.declarations
            .impl_method(id)
            .map(|(function, _)| function)
    }

    /// The impl declaring `function`, when it is a static associated one.
    pub fn owner(&self, function: &ast::FnDecl) -> Option<&'a ast::ImplDecl> {
        self.declarations
            .impl_method(self.resolved.declared(function.name.span)?)
            .map(|(_, owner)| owner)
    }

    /// Register an inherited static default unless the impl overrides it.
    pub(crate) fn insert_associated_default(
        &mut self,
        owner: AssociatedOwner,
        function: &'a ast::FnDecl,
    ) {
        self.associated
            .entry(owner)
            .or_default()
            .entry(function.name.text.clone())
            .or_insert(function);
    }

    /// The associated member `name` registered for exactly `owner`.
    fn associated_member(&self, owner: AssociatedOwner, name: &str) -> Option<&'a ast::FnDecl> {
        self.associated.get(&owner)?.get(name).copied()
    }

    /// A trait impl's member as `Tr::f(x)` selects it: by the receiver's
    /// owner and the resolved trait, so two traits' `f` stay apart (#192).
    pub(crate) fn get_trait_associated(
        &self,
        owner: ImplOwner,
        trait_: DefId,
        name: &str,
    ) -> Option<&'a ast::FnDecl> {
        let trait_ = self.resolved.canonical_lang_item(trait_);
        self.associated_member((Some(owner), Some(trait_)), name)
    }

    /// Register the executable body of one operator impl: a named trait's
    /// method (`Add::add`) or a `BinaryOperator`'s `apply`. Blanket
    /// `T[]` declarations are indexed separately from concrete nominal owners;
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
        let skips = implementation.attrs.iter().any(|attribute| {
            let id = self.resolved.resolved(attribute.name.span);
            id.and_then(|id| self.resolved.lang_of(id)) == Some("metadata_short_circuit")
                && matches!(&attribute.value, Some(ast::Expr::Path(value))
                    if value.segments.last().is_some_and(|name| name.text == "true"))
        });
        if skips {
            let functions = implementation.items.iter().filter_map(|item| match item {
                ast::ImplItem::Fn(function) => Some(function.span),
                _ => None,
            });
            self.short_circuits.extend(functions);
        }
        // A `UnaryOperator<"op", Out>` files under its symbol as a
        // `BinaryOperator` does; its receiver-only `apply` is told apart by
        // its parameters (`get_unary_operator`).
        let unary_custom = trait_key == "UnaryOperator";
        let custom = trait_key == "BinaryOperator" || unary_custom;
        let blanket = is_blanket_array_impl(implementation);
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
        } else if trait_key == "IndexAssign" {
            ("[]=".to_string(), "index_assign")
        } else if trait_key == "Resolve" {
            ("Resolve".to_string(), "resolve")
        } else {
            match (
                ast::operator_trait_symbol(&trait_key),
                ast::operator_trait_method(&trait_key),
            ) {
                (Some(symbol), Some(method)) => (symbol.to_string(), method),
                _ => return,
            }
        };
        if blanket {
            let function = implementation.items.iter().find_map(|item| match item {
                ast::ImplItem::Fn(function) if function.name.text == method => Some(function),
                _ => None,
            });
            if let Some((body, required_trait)) =
                function.zip(self.blanket_element_requirement(implementation))
            {
                self.blanket_array_operators
                    .entry(symbol)
                    .or_default()
                    .push(BlanketArrayOperator {
                        body,
                        required_trait,
                    });
            }
            return;
        }
        let Some(owner) = self.impl_owner(&implementation.target) else {
            return;
        };
        // `Not<Out>` and `Neg<Out>` have no `Rhs`.
        let input = (!matches!(trait_key.as_str(), "Not" | "Neg") && !unary_custom)
            .then(|| implementation.trait_args.get(usize::from(custom)))
            .flatten()
            .and_then(|argument| self.operator_input(implementation, argument, owner));
        for item in &implementation.items {
            let ast::ImplItem::Fn(function) = item else {
                continue;
            };
            if function.name.text == method {
                self.operator_bodies.insert(function.span);
                self.operators.entry(&symbol, owner).push((
                    function,
                    input.clone(),
                    implementation,
                ));
            }
        }
    }

    /// Register an `Eq`/`Ord` impl's methods under the comparison each one
    /// answers (`lt` under `<`), so comparisons select by right operand type
    /// as operators do. Trait defaults the impl omits are added by
    /// [`Self::insert_comparison_default`].
    fn insert_comparison_impl(&mut self, implementation: &'a ast::ImplDecl) {
        let Some(owner) = self.impl_owner(&implementation.target) else {
            return;
        };
        let input = self.comparison_input(implementation, owner);
        for item in &implementation.items {
            let ast::ImplItem::Fn(function) = item else {
                continue;
            };
            if let Some(symbol) = comparison_symbol(&function.name.text) {
                self.operator_bodies.insert(function.span);
                self.operators
                    .entry(symbol, owner)
                    .push((function, input.clone(), implementation));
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
        let Some(owner) = self.impl_owner(&implementation.target) else {
            return;
        };
        if !overridden {
            let input = self.comparison_input(implementation, owner);
            self.operator_bodies.insert(function.span);
            self.operators
                .entry(symbol, owner)
                .push((function, input, implementation));
        }
    }

    /// The right operand type of `impl Eq<Rhs>` / `impl Ord<Rhs>`. The
    /// impl's own type parameter (`Eq<T>` of `impl<T: Eq<T>>`) takes any
    /// operand: as `T` it matched none, and `p == 7` compared raw bits (#777).
    fn comparison_input(
        &self,
        implementation: &ast::ImplDecl,
        owner: ImplOwner,
    ) -> Option<OperatorInput> {
        implementation
            .trait_args
            .first()
            .and_then(|argument| self.operator_input(implementation, argument, owner))
    }

    /// The right operand a trait argument declares, by identity. A right
    /// operand that is the impl's own type parameter (`impl<T> Add<T, ..>
    /// for Box<T>`) takes whatever the checker bound it to: `Any`, matched
    /// after the exact inputs (#608).
    pub(crate) fn operator_input(
        &self,
        implementation: &ast::ImplDecl,
        argument: &ast::GenericArg,
        owner: ImplOwner,
    ) -> Option<OperatorInput> {
        let ty = match argument {
            ast::GenericArg::Positional(ast::Expr::Path(path)) => ast::Type::Path(path.clone()),
            ast::GenericArg::PositionalType(ty) => ty.clone(),
            _ => return None,
        };
        if matches!(&ty, ast::Type::Path(path) if impl_type_parameter(implementation, path)) {
            return Some(OperatorInput::Any);
        }
        Some(self.written_input(&ty, owner))
    }

    /// The operand a written type takes, by its declaration: an
    /// unconstrained array keeps its `[]` (`From<[Logic]>` is not
    /// `From<Logic>`), a written `Self` is the owner's type.
    pub(crate) fn written_input(&self, ty: &ast::Type, owner: ImplOwner) -> OperatorInput {
        match ty {
            ast::Type::Indexed {
                base, index: None, ..
            } => match self.written_input(base, owner) {
                OperatorInput::Type(element) => OperatorInput::Array(element),
                _ => OperatorInput::Unresolved,
            },
            ast::Type::Generic { base, .. } | ast::Type::Indexed { base, .. } => {
                self.written_input(base, owner)
            }
            ast::Type::Path(path) if matches!(path.segments.as_slice(), [only] if only.text == "Self") => {
                OperatorInput::Type(owner.0)
            }
            ast::Type::Path(path) => self
                .type_path_id(path)
                .map_or(OperatorInput::Unresolved, OperatorInput::Type),
            ast::Type::View { .. } | ast::Type::Tuple { .. } => self
                .impl_owner(ty)
                .map_or(OperatorInput::Unresolved, |(head, _)| {
                    OperatorInput::Type(head)
                }),
        }
    }

    /// The operand a value of `id`'s type is, for selecting an impl's input.
    pub(crate) fn type_input(&self, id: DefId) -> OperatorInput {
        OperatorInput::Type(self.canonical_owner(id))
    }

    /// The input a candidate declares, else its first parameter's type.
    pub(crate) fn declared_input(
        &self,
        function: &ast::FnDecl,
        declared: &Option<OperatorInput>,
        owner: ImplOwner,
    ) -> Option<OperatorInput> {
        declared.clone().or_else(|| {
            let parameter = function
                .params
                .iter()
                .find(|parameter| !parameter.is_self)?;
            Some(self.written_input(parameter.ty.as_ref()?, owner))
        })
    }

    /// Select a binary operator body by exact right-operand type. A kernel
    /// integer literal may adopt the owner type, matching the type checker's
    /// contextual literal rule. A missing actual type is accepted only when
    /// the owner has one candidate, so ambiguity never depends on declaration
    /// order; a kernel owner needs a known right operand (#530).
    pub(crate) fn select_operator_input<'c>(
        &self,
        candidates: &'c OperatorCandidates<'a>,
        owner: ImplOwner,
        input: Option<&OperatorInput>,
    ) -> Option<&'c (&'a ast::FnDecl, Option<OperatorInput>, &'a ast::ImplDecl)> {
        let declared = |function: &ast::FnDecl, declared: &Option<OperatorInput>| {
            self.declared_input(function, declared, owner)
        };
        match input {
            Some(input) => candidates
                .iter()
                .find(|(function, declared_input, _)| {
                    declared(function, declared_input).is_some_and(|declared| declared.is(input))
                })
                .or_else(|| {
                    candidates
                        .iter()
                        .find(|(_, declared, _)| declared == &Some(OperatorInput::Any))
                })
                .or_else(|| {
                    (Some(input) == self.kernel_input("integer").as_ref())
                        .then(|| {
                            candidates.iter().find(|(function, declared_input, _)| {
                                declared(function, declared_input)
                                    == Some(OperatorInput::Type(owner.0))
                            })
                        })
                        .flatten()
                }),
            None if candidates.len() == 1 && !self.is_kernel_number(owner.0) => candidates.first(),
            None => None,
        }
    }

    /// The impl of `symbol` for `owner` that its logic table is folded from
    /// (`LogicEncoding::binary_ops`, `unary_ops`): the first declared.
    pub(crate) fn tabled_operator(
        &self,
        symbol: &str,
        owner: ImplOwner,
    ) -> Option<&'a ast::FnDecl> {
        let candidates = self.operators.get(symbol, owner)?;
        candidates.first().map(|(function, ..)| *function)
    }

    /// The operand a kernel builtin (`integer`) is.
    pub(crate) fn kernel_input(&self, name: &str) -> Option<OperatorInput> {
        self.resolved.builtin(name).map(OperatorInput::Type)
    }

    /// [`Self::select_operator_input`] among `owner`'s `symbol` impls.
    pub(crate) fn select_binary_operator(
        &self,
        symbol: &str,
        owner: ImplOwner,
        input: Option<&OperatorInput>,
    ) -> Option<SelectedOperator<'a>> {
        let candidates = self.operators.get(symbol, owner)?;
        let selected = self.select_operator_input(candidates, owner, input)?;
        Some(SelectedOperator {
            function: selected.0,
            implementation: selected.2,
        })
    }
    /// Select the receiver-only `apply(self)` implementation of a unary
    /// operator. Input/output trait parameters describe its contract but do
    /// not add a runtime argument.
    pub(crate) fn select_unary_operator(
        &self,
        symbol: &str,
        owner: ImplOwner,
    ) -> Option<SelectedOperator<'a>> {
        self.operators
            .get(symbol, owner)?
            .iter()
            .find_map(|(function, _, implementation)| {
                (function
                    .params
                    .iter()
                    .filter(|parameter| !parameter.is_self)
                    .count()
                    == 0)
                    .then_some(SelectedOperator {
                        function,
                        implementation,
                    })
            })
    }

    /// Whether the function declared at `span` implements an operator.
    pub(crate) fn is_operator_body(&self, span: crate::diag::Span) -> bool {
        self.operator_bodies.contains(&span)
    }

    /// Whether `function` is an operator that does not evaluate its right
    /// operand where the left one decides: `and`, `or`, `nand` and `nor` of
    /// `Bool` and `Bit`, however they are called.
    pub(crate) fn short_circuits(&self, function: &ast::FnDecl) -> bool {
        self.short_circuits.contains(&function.span)
    }

    /// Whether source declares an unconstrained-array lift with this runtime
    /// arity. The body establishes availability; Process lowering expands its
    /// element loop and then executes concrete element `apply` bodies.
    pub fn has_blanket_array_operator(&self, symbol: &str, argument_count: usize) -> bool {
        self.blanket_array_operators
            .get(symbol)
            .is_some_and(|contracts| {
                contracts
                    .iter()
                    .any(|contract| contract.arity() == argument_count)
            })
    }

    /// The picked scalar body must implement the blanket contract's actual
    /// required trait, not merely a similarly named trait or symbol.
    pub(crate) fn blanket_operator_accepts(
        &self,
        symbol: &str,
        argument_count: usize,
        element: &ast::ImplDecl,
    ) -> bool {
        let Some(trait_id) = element
            .trait_
            .as_ref()
            .and_then(|path| self.resolved.resolved(path.span))
        else {
            return false;
        };
        let trait_id = self.resolved.canonical_lang_item(trait_id);
        self.blanket_array_operators
            .get(symbol)
            .is_some_and(|contracts| {
                contracts.iter().any(|contract| {
                    contract.arity() == argument_count && contract.required_trait == trait_id
                })
            })
    }

    fn blanket_element_requirement(&self, implementation: &ast::ImplDecl) -> Option<DefId> {
        let ast::Type::Indexed { base, .. } = &implementation.target else {
            return None;
        };
        let ast::Type::Path(element) = base.as_ref() else {
            return None;
        };
        let binder = self.resolved.resolved(element.span)?;
        let parameter = implementation
            .params
            .params
            .iter()
            .find(|parameter| self.resolved.declared(parameter.name.span) == Some(binder))?;
        let path = match parameter.bound.as_ref() {
            Some(ast::Type::Path(path)) => path,
            Some(ast::Type::Generic { base, .. }) => {
                let ast::Type::Path(path) = base.as_ref() else {
                    return None;
                };
                path
            }
            None => implementation.trait_.as_ref()?,
            _ => return None,
        };
        self.resolved
            .resolved(path.span)
            .map(|id| self.resolved.canonical_lang_item(id))
    }

    /// Look up an associated declaration after the caller has resolved the
    /// receiver/owner type, as Process lowering does for ordinary method
    /// syntax, whose callee is a field expression rather than a path.
    /// `None` (an owner no declaration names) has the blanket impls' only.
    pub(crate) fn get_associated_of(
        &self,
        owner: Option<ImplOwner>,
        name: &str,
    ) -> Option<&'a ast::FnDecl> {
        self.associated_of(owner, name)
    }

    /// [`Self::get_associated_of`] (`None`: no declared owner, which only a
    /// blanket serves).
    fn associated_of(&self, key: Option<ImplOwner>, name: &str) -> Option<&'a ast::FnDecl> {
        let member = |owner: Option<ImplOwner>| self.associated_member((owner, None), name);
        if let Some(function) = key.and_then(|key| member(Some(key))) {
            return Some(function);
        }
        if let Some((view, Some(backing))) = key {
            // The applied view is already selected. Try its bare impl, then
            // its own backing struct; never scan a different view's methods.
            return [Some((view, None)), Some((backing, None)), None]
                .into_iter()
                .find_map(member);
        }
        // A runtime `Char` store is a `String` or a `Vec<Char>`, one type once
        // checked: a method `String` does not declare is `Vec`'s (`pop`,
        // `last`, #773).
        let lang = |item: &str| self.resolved.lang(item).map(|id| (id, None));
        if key.is_some() && key == lang("String") {
            if let Some(function) = lang("vec").and_then(|vec| member(Some(vec))) {
                return Some(function);
            }
        }
        // A testbench local through a view (`let bus: Stream StreamSource`)
        // names its view or its struct, while the view's methods are
        // indexed under the applied `StreamSource@Stream` (#565). The checker
        // allows the call only through a view, so the one view declaring it
        // is meant.
        if let Some((head, None)) = key {
            let mut views = self
                .associated
                .iter()
                .filter(|((owner, trait_), _)| {
                    trait_.is_none()
                        && matches!(owner, Some((view, Some(backing)))
                            if *view == head || *backing == head)
                })
                .filter_map(|(_, functions)| functions.get(name));
            if let Some(function) = views.next() {
                return views.next().is_none().then_some(*function);
            }
        }
        // A blanket impl's method (`impl<T> ToString for T`): every type's.
        member(None)
    }

    /// Index assignment selects its index/value contract, not the last method stored
    /// under that name. Ordinary inherent methods retain their existing lookup.
    pub(crate) fn get_index_assignment(
        &self,
        owner: Option<ImplOwner>,
        input: Option<&OperatorInput>,
        value: Option<&OperatorInput>,
    ) -> Option<&'a ast::FnDecl> {
        let Some((owner, candidates)) =
            owner.and_then(|owner| Some((owner, self.operators.get("[]=", owner)?)))
        else {
            return self.associated_of(owner, "index_assign");
        };
        if let [(function, _, _)] = candidates.as_slice() {
            return Some(function);
        }
        let matches = |wanted: Option<&OperatorInput>, declared: Option<OperatorInput>| {
            wanted.is_none_or(|wanted| declared.is_some_and(|declared| declared.is(wanted)))
        };
        let mut matching = candidates.iter().filter(|(function, declared, _)| {
            let value_type = function
                .params
                .iter()
                .filter(|parameter| !parameter.is_self)
                .nth(1)
                .and_then(|parameter| parameter.ty.as_ref())
                .map(|ty| self.written_input(ty, owner));
            matches(input, self.declared_input(function, declared, owner))
                && matches(value, value_type)
        });
        let function = matching.next()?.0;
        matching.next().is_none().then_some(function)
    }

    /// Retrieve a free function using a canonical callee's resolved identity.
    pub(crate) fn get_definition(&self, definition: DefId) -> Option<&'a ast::FnDecl> {
        self.declarations.function(definition)
    }

    /// Stable owner key for an already-resolved nominal type. This is the
    /// typed-expression counterpart of [`Self::type_head_key`].
    pub fn nominal_type_key(&self, id: DefId) -> Option<String> {
        match self.resolved.kind_of(id)? {
            crate::resolve::DefKind::Enum => self.enum_id_key(id),
            crate::resolve::DefKind::Struct => self.struct_id_key(id),
            crate::resolve::DefKind::View => self.view_id_key(id),
            crate::resolve::DefKind::TypeAlias => self.resolved.qualified_name(id),
            _ => self.resolved.qualified_name(id),
        }
    }

    /// The owner a declaration's implementations are registered under: a
    /// view's overloads share their group.
    pub(crate) fn impl_owner_of(&self, id: DefId) -> ImplOwner {
        (self.canonical_owner(id), None)
    }

    /// Whether `id` is one of the kernel number builtins.
    fn is_kernel_number(&self, id: DefId) -> bool {
        ["integer", "natural", "real"]
            .iter()
            .any(|name| self.resolved.builtin(name) == Some(id))
    }

    /// The element enum of an array family (`Logic` of `struct Word([Logic])`,
    /// through nested newtypes), so companions can render variants.
    pub(crate) fn family_element_enum(&self, family: DefId) -> Option<DefId> {
        if let Some(known) = self.element_enums.borrow().get(&family) {
            return *known;
        }
        let found = self.find_element_enum(family);
        self.element_enums.borrow_mut().insert(family, found);
        found
    }

    fn find_element_enum(&self, family: DefId) -> Option<DefId> {
        let mut current = family;
        let mut seen = std::collections::HashSet::new();
        while seen.insert(current) {
            let base = self.declarations.structure(current)?.base.as_ref()?;
            let representation = self
                .declarations
                .array_representation(base)
                .or_else(|| self.normalize_type(base))?;
            let element = match representation.as_ref() {
                ast::Type::Indexed { base, .. } => base.as_ref(),
                base @ ast::Type::Path(_) => base,
                _ => return None,
            };
            let head = self.type_head_id(element)?;
            if self.resolved.kind_of(head) == Some(crate::resolve::DefKind::Enum) {
                return Some(head);
            }
            current = head;
        }
        None
    }

    /// Whether `function` is declared to return `owner` itself: a written
    /// `Self`, or a return type resolving to that declaration. A namesake
    /// that merely shares its spelling (`a::Word` returned from an impl on
    /// `b::Word`) is not the owner, and a renamed import of it is.
    pub(crate) fn returns_owner(&self, function: &ast::FnDecl, owner: DefId) -> bool {
        self.returns_self(function)
            || function
                .ret
                .as_ref()
                .is_some_and(|ret| self.type_head_id(ret) == Some(owner))
    }

    /// Whether `function`'s written return type is `Self`.
    pub(crate) fn returns_self(&self, function: &ast::FnDecl) -> bool {
        let mut head = function.ret.as_ref();
        while let Some(ast::Type::Generic { base, .. } | ast::Type::Indexed { base, .. }) = head {
            head = Some(base);
        }
        matches!(head, Some(ast::Type::Path(path))
            if matches!(path.segments.as_slice(), [only] if only.text == "Self"))
    }

    /// Overloads of one view (`view Sink for A`, `view Sink for B`) share
    /// a name and a group; as an owner they are the group.
    fn canonical_owner(&self, id: DefId) -> DefId {
        self.resolved.view_group(id).unwrap_or(id)
    }

    /// The lowering type key of a declaration; a kernel builtin is its name.
    pub(crate) fn type_id_key(&self, id: DefId) -> Option<String> {
        match self.resolved.kind_of(id)? {
            crate::resolve::DefKind::Builtin => Some(self.resolved.def(id)?.name.clone()),
            _ => self.nominal_type_key(id),
        }
    }

    /// The lowering type key of an owner, for consumers still keyed by name.
    pub(crate) fn owner_key(&self, (head, backing): ImplOwner) -> Option<String> {
        let head = self.type_id_key(head)?;
        match backing {
            Some(backing) => Some(format!("{head}@{}", self.type_id_key(backing)?)),
            None => Some(head),
        }
    }

    /// The resolved owner an implementation target selects, read from the
    /// target's own resolution (the identity [`Self::type_head_key`] spells).
    /// An unresolved head or a generic parameter selects no owner.
    pub(crate) fn impl_owner(&self, ty: &ast::Type) -> Option<ImplOwner> {
        match ty {
            ast::Type::Path(path) => Some((self.type_path_id(path)?, None)),
            ast::Type::Generic { base, .. } | ast::Type::Indexed { base, .. } => {
                self.impl_owner(base)
            }
            ast::Type::View { view, target, .. } => {
                let view = self.resolved.resolved(view.span)?;
                (self.resolved.kind_of(view) == Some(crate::resolve::DefKind::View))
                    .then_some(())?;
                Some((self.canonical_owner(view), Some(self.impl_owner(target)?.0)))
            }
            ast::Type::Tuple { elems, .. } => self.tuple_owner(elems.len()),
        }
    }

    /// The owner of the struct a tuple of `arity` elements lowers to.
    pub(crate) fn tuple_owner(&self, arity: usize) -> Option<ImplOwner> {
        Some((self.resolved.tuple_struct(arity)?, None))
    }

    /// The declaration a type path names, as [`Self::type_path_key`] selects it.
    pub(crate) fn type_path_id(&self, path: &ast::Path) -> Option<DefId> {
        use crate::resolve::DefKind;
        let id = self
            .resolved
            .resolved(path.span)
            .or_else(|| self.resolved.declared(path.span))?;
        let id = if self.resolved.kind_of(id) == Some(DefKind::Local) {
            self.declarations.nominal_owner(id)?
        } else {
            id
        };
        match self.resolved.kind_of(id)? {
            DefKind::Enum | DefKind::Struct | DefKind::Builtin => Some(id),
            DefKind::View => Some(self.canonical_owner(id)),
            _ => self
                .resolved
                .entity_id(id)
                .or_else(|| (self.resolved.kind_of(id) == Some(DefKind::TypeAlias)).then_some(id)),
        }
    }

    /// Resolve a call expression to the declaration selected by name
    /// resolution, falling back to the separate associated-function registry.
    pub fn get(&self, callee: &ast::Expr) -> Option<&'a ast::FnDecl> {
        if let ast::Expr::Path(path) = callee {
            if let Some(id) = self
                .specialized_calls
                .and_then(|calls| calls.get(&path.span))
            {
                return self.impl_method(*id);
            }
            if let Some(id) = self.resolved.resolved(path.span) {
                if let Some(function) = self.get_definition(id) {
                    return Some(function);
                }
                // An impl's own member called by its bare name from that
                // impl's body (`double(x)` in `impl Top`), as the checker's
                // `callee_declaration` selects it (#292, #391).
                if path.segments.len() == 1 {
                    if let Some(function) = self.impl_method(id) {
                        return Some(function);
                    }
                }
            }
            if let Some(owner) = self.associated_path_owner(path) {
                let name = &path.segments.last()?.text;
                return self.associated_member((Some((owner, None)), None), name);
            }
        }
        None
    }

    /// The resolved constant a declaration introduces.
    pub(crate) fn constant_decl_owner(&self, constant: &ast::ConstDecl) -> Option<DefId> {
        self.resolved
            .declared(constant.name.span)
            .filter(|id| self.resolved.kind_of(*id) == Some(crate::resolve::DefKind::Const))
    }

    /// The resolved constant a path names; a parameter or local is none.
    pub(crate) fn constant_owner(&self, path: &ast::Path) -> Option<DefId> {
        self.resolved
            .resolved(path.span)
            .filter(|id| self.resolved.kind_of(*id) == Some(crate::resolve::DefKind::Const))
    }

    /// A folded constant's word, for the width environments the shared
    /// interpreter cannot type it in (`signed<8>`, a call-built word).
    pub(crate) fn constant_word(&self, owner: DefId, member: &str) -> Option<i64> {
        self.constant_words
            .get(&(owner, member.to_string()))
            .copied()
    }

    /// Resolver-selected identity of a path that names an enum.
    pub fn enum_path_key(&self, path: &ast::Path) -> Option<String> {
        let id = self.resolved.resolved(path.span)?;
        (self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Enum))
            .then(|| self.enum_id_key(id))
            .flatten()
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
        self.struct_id_key(self.struct_path_id(path)?)
    }

    /// The struct a path names, by its resolution.
    pub(crate) fn struct_path_id(&self, path: &ast::Path) -> Option<DefId> {
        // Internal declaration-layout paths carry the declaration span, not a
        // separate source use. Both identify the same nominal struct; never
        // resolve a missing identity from its leaf spelling.
        let id = self
            .resolved
            .resolved(path.span)
            .or_else(|| self.resolved.declared(path.span))?;
        let id = if self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Local) {
            self.declarations.nominal_owner(id)?
        } else {
            id
        };
        (self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Struct)).then_some(id)
    }

    /// The struct a type expression's head names (`Pair`, `Pair<integer>`).
    pub(crate) fn struct_type_id(&self, ty: &ast::Type) -> Option<DefId> {
        match ty {
            ast::Type::Path(path) => self.struct_path_id(path),
            ast::Type::Generic { base, .. } | ast::Type::Indexed { base, .. } => {
                self.struct_type_id(base)
            }
            ast::Type::View { .. } | ast::Type::Tuple { .. } => None,
        }
    }

    /// Resolver-selected identity of a path that names an entity. Entities
    /// are not value constructors, but they may own static associated
    /// functions and therefore need the same stable owner identity as types.
    pub fn entity_path_key(&self, path: &ast::Path) -> Option<String> {
        let id = self.resolved.resolved(path.span)?;
        self.resolved
            .entity_id(id)
            .and_then(|id| self.resolved.qualified_name(id))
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

    /// Resolver-selected identity of a path that names a trait.
    pub fn trait_path_key(&self, path: &ast::Path) -> Option<String> {
        self.trait_key(self.resolved.resolved(path.span)?)
    }

    /// The key a trait definition is registered under.
    pub fn trait_key(&self, id: DefId) -> Option<String> {
        if let Some(key) = compiler_trait_key(self.resolved, id) {
            Some(key.to_owned())
        } else {
            (self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Trait))
                .then(|| self.resolved.qualified_name(id))
                .flatten()
        }
    }

    /// Nominal type named directly by a constructor path, or by the owner of
    /// `T::new`. Every declared owner uses its identity-preserving key.
    pub fn type_owner_key(&self, path: &ast::Path) -> Option<String> {
        let type_key = |id: DefId| {
            let id = if self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Local) {
                self.declarations.nominal_owner(id)?
            } else {
                id
            };
            match self.resolved.kind_of(id)? {
                crate::resolve::DefKind::Enum => self.enum_id_key(id),
                crate::resolve::DefKind::TypeAlias => self.resolved.qualified_name(id),
                crate::resolve::DefKind::Struct => self.struct_id_key(id),
                _ => None,
            }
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

    /// The resolved owner `Type::function` calls into: the path's own owner
    /// when it declares the member, else the owner a generic or alias
    /// qualifier selects.
    pub(crate) fn associated_path_owner(&self, path: &ast::Path) -> Option<DefId> {
        let function = path.segments.last()?;
        let owner = path.segments.get(path.segments.len().checked_sub(2)?)?;
        let id = self.resolved.resolved(owner.span)?;
        let nominal = |id| {
            matches!(
                self.resolved.kind_of(id),
                Some(
                    crate::resolve::DefKind::Enum
                        | crate::resolve::DefKind::Struct
                        | crate::resolve::DefKind::Entity
                        | crate::resolve::DefKind::TypeAlias
                )
            )
            .then_some(id)
        };
        // A kernel type's too, where an impl gives it the member
        // (`integer::try_from(x)`).
        let kernel =
            (self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Builtin)).then_some(id);
        nominal(id)
            .or(kernel)
            .filter(|owner| {
                self.associated_of(Some((*owner, None)), &function.text)
                    .is_some()
            })
            .or_else(|| nominal(self.declarations.associated_owner(path)?))
    }

    /// Enum identity and variant leaf selected by a variant expression path.
    pub fn enum_variant_key(&self, path: &ast::Path) -> Option<(String, String)> {
        let (owner, variant) = self.declarations.enum_variant(path)?;
        let definition = self.resolved.def(variant)?;
        let owner = self.enum_id_key(owner)?;
        Some((owner, definition.name.clone()))
    }

    /// Preserve the ordinary leaf in the common case and qualify colliding
    /// enum leaves. Output metadata is user-facing, while the qualified form
    /// remains injective when separate modules both declare (for example)
    /// `State`. A canonical standard-library enum retains its historical leaf
    /// key so compiler-known `Bool`, `Logic`, and `Ordering` tables do not move
    /// merely because user code declares a namesake; that user declaration is
    /// the one that receives a qualified key.
    pub(crate) fn enum_id_key(&self, id: DefId) -> Option<String> {
        self.layout_nominal_key(id)
    }

    /// Invert an output key, for tests that name enums by key. Lowering
    /// selects by declaration and never spells a type back.
    #[cfg(test)]
    pub(crate) fn enum_key_id(&self, key: &str) -> Option<DefId> {
        let leaf = key.rsplit("::").next()?;
        let mut owners = self
            .declarations
            .enumerations()
            .filter(|(_, declaration)| declaration.name.text == leaf)
            .filter_map(|(owner, _)| {
                (self.enum_id_key(owner).as_deref() == Some(key)).then_some(owner)
            });
        let owner = owners.next()?;
        owners.next().is_none().then_some(owner)
    }

    /// The bits an enum is stored in, by its count of variants.
    pub(crate) fn enum_width(&self, owner: DefId) -> Option<u32> {
        self.enum_values.as_deref()?.width(owner)
    }

    /// The struct an output key names, never by leaf alone: a test oracle
    /// for the key policy; lowering selects structs by identity.
    #[cfg(test)]
    pub(crate) fn structure_by_key(&self, key: &str) -> Option<&'a ast::StructDecl> {
        let leaf = key.rsplit("::").next()?;
        let mut structures = self
            .declarations
            .structures()
            .filter(|(_, declaration)| declaration.name.text == leaf)
            .filter_map(|(owner, declaration)| {
                (self.struct_id_key(owner).as_deref() == Some(key)).then_some(declaration)
            });
        let declaration = structures.next()?;
        structures.next().is_none().then_some(declaration)
    }

    /// Struct counterpart of [`Self::enum_id_key`]. Standard vector/kernel
    /// newtypes retain their historical short keys; a user namesake receives
    /// a qualified key, while unrelated user collisions qualify both sides.
    fn struct_id_key(&self, id: DefId) -> Option<String> {
        self.layout_nominal_key(id)
    }

    /// Structs, enums and views share the lowering type-key space, so a
    /// collision across their kinds needs the
    /// same qualification as a collision within one: a struct `a::Foo`
    /// and a view `v::Foo` must not both be keyed `Foo`.
    fn layout_nominal_key(&self, id: DefId) -> Option<String> {
        let definition = self.resolved.def(id)?;
        let library = |module: &Option<String>| {
            module
                .as_deref()
                .is_some_and(crate::resolve::is_library_module)
        };
        let is_std = library(&definition.module);
        let collides = self
            .namesake_modules(&definition.name)
            .iter()
            .any(|module| *module != definition.module && (!is_std || library(module)));
        if collides {
            self.resolved.qualified_name(id)
        } else {
            Some(definition.name.clone())
        }
    }

    /// The modules that declare a struct, enum or view called `name`.
    fn namesake_modules(&self, name: &str) -> &[Option<String>] {
        use crate::resolve::DefKind;
        let index = self.namesakes.get_or_init(|| {
            let mut index: HashMap<String, Vec<Option<String>>> = HashMap::new();
            for definition in self.resolved.defs() {
                if matches!(
                    definition.kind,
                    DefKind::Struct | DefKind::Enum | DefKind::View
                ) {
                    index
                        .entry(definition.name.clone())
                        .or_default()
                        .push(definition.module.clone());
                }
            }
            index
        });
        index.get(name).map_or(&[], Vec::as_slice)
    }

    /// View counterpart of [`Self::struct_id_key`]. The common case remains
    /// readable; equal leaves in separate modules qualify both identities.
    fn view_id_key(&self, id: DefId) -> Option<String> {
        let definition = self.resolved.def(id)?;
        let collides = self
            .namesake_modules(&definition.name)
            .iter()
            .any(|module| *module != definition.module);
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
            .or_else(|| self.view_path_key(path))
            .or_else(|| self.entity_path_key(path))
            .or_else(|| self.type_alias_path_key(path))
            .or_else(|| path.segments.last().map(|name| name.text.clone()))
    }

    /// The declaration a type expression's head names, by its resolution.
    /// The identity [`Self::type_head_key`] spells; views and tuples have none.
    pub(crate) fn type_head_id(&self, ty: &ast::Type) -> Option<DefId> {
        match ty {
            ast::Type::Path(path) => self.type_path_id(path),
            ast::Type::Generic { base, .. } | ast::Type::Indexed { base, .. } => {
                self.type_head_id(base)
            }
            ast::Type::View { .. } | ast::Type::Tuple { .. } => None,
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
/// own type parameters, as in `impl<T: And<T, T>> And<T, T> for T[]`.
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
/// Whether `path` names one of `implementation`'s own type parameters
/// (`T` of `impl<T> Add<T, Box<T>> for Box<T>`): an operator input keyed
/// as `*`, matched after the exact ones, in both lowering paths (#608).
pub(crate) fn impl_type_parameter(implementation: &ast::ImplDecl, path: &ast::Path) -> bool {
    matches!(path.segments.as_slice(), [only] if implementation
        .params
        .params
        .iter()
        .any(|parameter| parameter.name.text == only.text && !parameter.is_value()))
}

//! Typed source lowering into the canonical process IR.
//!
//! Process/CFG types, validation, test descriptors, and ownership live in
//! [`crate::ir::Design`]. Test stimulus enters from typed Siox AST;
//! hardware CFGs are already built by source hardware lowering. This entry
//! attaches procedural state and test descriptors without repeating hardware
//! elaboration or reading a compatibility scheduler graph.

use crate::elab::Hierarchy;
use crate::ir::{
    arena_constant_integer, integer_words_width, shifted_arena_width, Design, ItemBody,
    LayoutDirection, LayoutKind, ProcessActivation, ProcessAggregateField, ProcessAssignment,
    ProcessBinaryOp, ProcessBlock, ProcessBlockId, ProcessCfg, ProcessDisplayKind,
    ProcessFormatPart, ProcessHostValueOp, ProcessId, ProcessInstruction, ProcessIr, ProcessLocal,
    ProcessLocalId, ProcessMatchArm, ProcessNumber, ProcessPattern, ProcessRegion,
    ProcessRuntimeOp, ProcessSensitivity, ProcessSignalState, ProcessStorage,
    ProcessStorageBinding, ProcessStorageId, ProcessSuspendOp, ProcessTerminator, ProcessTest,
    ProcessUnaryOp, ProcessValue, ProcessValueId, ProcessValueKind, ProcessValueMatchArm, SignalId,
    SourceLayout,
};
use crate::resolve::{DefId, Resolved};
use crate::syntax::ast::{self, ElseBranch, ImplItem, Stmt};
use crate::syntax::Module;
use crate::testbench::TestPlan;
use crate::types::Typed;

mod bodies;
mod cfg_calls;
mod constants;
mod elements;
mod ranges;
mod wiring;

#[derive(Clone, Copy)]
struct FunctionInstance<'a> {
    function: &'a ast::FnDecl,
    implementation: Option<&'a ast::ImplDecl>,
}

impl<'a> FunctionInstance<'a> {
    fn plain(function: &'a ast::FnDecl) -> Self {
        Self {
            function,
            implementation: None,
        }
    }

    fn operator(selected: crate::ir::SelectedOperator<'a>) -> Self {
        Self {
            function: selected.function,
            implementation: Some(selected.implementation),
        }
    }

    fn key(self) -> InlineFunctionKey {
        InlineFunctionKey {
            declaration: self.function.span,
            // Local identity only: the AST is immutable for this lowering pass.
            implementation: self.implementation.map(std::ptr::from_ref),
            store: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct InlineFunctionKey {
    declaration: crate::diag::Span,
    implementation: Option<*const ast::ImplDecl>,
    /// The type of the runtime array it is a method of, hashed: `eq` of a
    /// `Vec<Vec<integer>>` compares its elements by `eq` of a
    /// `Vec<integer>`, which is another function.
    store: Option<u64>,
}

/// How many instances of one method, each of another store, may be expanded
/// inside each other. A type that grows with each call has no end.
const MAX_STORE_INSTANCES: usize = 8;

impl InlineFunctionKey {
    fn plain(function: &ast::FnDecl) -> Self {
        FunctionInstance::plain(function).key()
    }

    /// This function as a method of `receiver`, when that is a runtime array.
    fn of_store(self, receiver: Option<&crate::types::Ty>) -> Self {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        let store = receiver
            .filter(|ty| runtime_array_element(Some(ty)).is_some())
            .map(|ty| BuildHasherDefault::<DefaultHasher>::default().hash_one(ty));
        Self { store, ..self }
    }

    fn conflicts(self, other: Self) -> bool {
        self.declaration == other.declaration
            && (self.store.is_none() || other.store.is_none() || self.store == other.store)
            && (self.implementation.is_none()
                || other.implementation.is_none()
                || self.implementation == other.implementation)
    }
}

struct ConstantSuffix<'a> {
    target: crate::resolve::DefId,
    declarations: &'a crate::resolve::declarations::DeclarationIndex<'a>,
    domain: SuffixDomain,
    /// The impl's `suffix`, inlined when the body builds a struct.
    function: &'a ast::FnDecl,
    implementation: &'a ast::ImplDecl,
}

#[derive(Clone, Copy)]
enum SuffixDomain {
    Integer,
    Real,
}

type GenericArguments = Vec<(crate::resolve::DefId, crate::types::TypeArgument)>;

/// Where the bodies of called functions wait, by id, until every process has
/// its number: they come after all of them.
const BODIES: u32 = 1 << 29;

/// The bodies built so far, and which of them a signature calls: `None` for one
/// whose function is expanded where it is called.
#[derive(Default)]
struct CalledBodies {
    /// Only a test's processes call them.
    enabled: bool,
    /// The body being built is for calls from a test's own process.
    warns: bool,
    bodies: Vec<bodies::Built>,
    /// How long the value arena was when each was complete.
    ends: Vec<usize>,
    known: std::collections::HashMap<String, Option<u32>>,
    /// Those being built, the innermost last: a call of one calls itself.
    building: Vec<bodies::Building>,
}

struct LoweringContext<'a> {
    /// A debug build keeps each source call a call: a debugger stops in it,
    /// even where its arguments are constants.
    keep_calls: bool,
    modules: &'a [Module],
    resolved: &'a Resolved,
    typed: &'a Typed,
    design: &'a Design,
    hierarchy: &'a Hierarchy,
    root_path: &'a str,
    /// The instance's `inout` ports that share a parent net, `(port, net)`:
    /// a name of the port is the net's.
    aliases: &'a [(SignalId, SignalId)],
    /// The instance's generic parameters of an enum, with it.
    parameter_enums: &'a [(String, DefId)],
    process_ir: &'a mut ProcessIr,
    suffixes: &'a std::collections::HashMap<String, Vec<ConstantSuffix<'a>>>,
    constant_stack: std::collections::HashSet<crate::resolve::DefId>,
    functions: &'a crate::ir::FunctionIndex<'a>,
    /// Only current-instance parameters; source constants use DeclarationIndex.
    parameters: &'a std::collections::HashMap<String, i64>,
    value_bindings: Vec<std::collections::HashMap<crate::resolve::DefId, ProcessValueId>>,
    /// Constant integer locals of inlined bodies, by inline depth (the
    /// length of `value_bindings`) and declaration: read only to decide an
    /// `if`. Read everywhere, a constant in place of the local loses what
    /// the local carries, such as a struct field's layout.
    constant_lets: std::collections::HashMap<(usize, crate::resolve::DefId), ProcessValueId>,
    generic_arguments: Vec<GenericArguments>,
    /// Exact impl bindings supplied by a qualified call rather than a value receiver.
    qualified_arguments: Vec<(crate::diag::Span, crate::resolve::DefId, GenericArguments)>,
    /// Family literals lifted out of an expression into a hidden local
    /// (`hoist_family_literals`), by the literal's span: a read of one reads
    /// its local.
    family_locals: std::collections::HashMap<crate::diag::Span, ProcessLocalId>,
    /// The value of each call a split tuple comparison reads more than once,
    /// in the statement being lowered: one evaluation (#917).
    shared_calls: std::collections::HashMap<crate::diag::Span, ProcessValueId>,
    /// The operands an `assert_eq!` took into locals, by span: its comparison
    /// and its message read those (`lower_equality_assertion`).
    captured: std::collections::HashMap<crate::diag::Span, ProcessValueId>,
    /// A value carrying the format a family `From` impl is building, which
    /// its body reads as `Self'high` (`lower_process_family_from`).
    self_formats: Vec<ProcessValueId>,
    /// Operands being widened now (spec 3.17): their source value is
    /// lowered as written.
    widening: std::collections::HashSet<crate::diag::Span>,
    inline_self_values: Vec<Option<ProcessValueId>>,
    inline_return_types: Vec<Option<crate::types::Ty>>,
    /// Procedure returns resume the enclosing caller, not the whole process.
    inline_return_blocks: Vec<(ProcessBlockId, Option<ProcessValueId>)>,
    inline_functions: std::collections::HashSet<InlineFunctionKey>,
    /// Current canonical source call instance while expanding a CFG body.
    inline_scope: Option<u32>,
    inline_value_locals: Vec<Vec<crate::ir::ProcessValueBinding>>,
    inline_value_branches: Vec<Vec<(ProcessValueId, [crate::diag::Span; 2])>>,
    /// Memoized call reachability in the append-only procedural value arena.
    cfg_call_cache: Vec<bool>,
    /// Whether each value is, or is computed from, a call that shows every
    /// time it runs ([`shows_each_run`]): 0 while not worked out, then 1 for
    /// no and 2 for yes. As long as the arena it is cut back with.
    shown_calls: Vec<u8>,
    /// Exact source contracts for operator calls that need CFG expansion.
    /// Entries are ordered by call ID and live only while lowering.
    selected_operator_calls: Vec<(ProcessValueId, FunctionInstance<'a>)>,
    /// The bodies of functions that are called, across every process of a test.
    called_bodies: &'a std::cell::RefCell<CalledBodies>,
    /// The next call expands: it is the one a body is built from.
    building_body: bool,
    /// The next call, of this function, runs a body or is left alone: a
    /// statement, which has an expansion of its own.
    only_body: Option<crate::diag::Span>,
    /// Shared function bodies by signature, across every process lowered.
    shared_functions: &'a std::cell::RefCell<SharedFunctions>,
    /// Functions found calling themselves, with a call that does: reported
    /// once each when lowering ends.
    /// Recursive calls that could not be lowered: (function name, call,
    /// function, whether the call changes its argument types).
    #[allow(clippy::type_complexity)]
    recursive_calls:
        &'a std::cell::RefCell<Vec<(String, crate::diag::Span, crate::diag::Span, bool)>>,
    /// Source a testbench cannot lower, reported once lowering is done.
    rejected: &'a std::cell::RefCell<Vec<crate::diag::Diagnostic>>,
    /// Recursive calls of pure value functions: each is a call of the
    /// function's shared copy, evaluated where its selection reaches it, so
    /// CFG normalization leaves it alone.
    self_calls: &'a std::cell::RefCell<std::collections::HashSet<ProcessValueId>>,
    /// The bounds of each loop over a written range and the function of
    /// each recursive call, for what is reported from the processes
    /// ([`Procedures::loop_bound`], [`Procedures::frame_call`]).
    notes: &'a std::cell::RefCell<SourceNotes>,
    /// Recursive functions being expanded with a frame stack, innermost last.
    frames: Vec<cfg_calls::FrameState>,
    /// Functions to expand with a frame stack: a plain expansion found them
    /// recursive.
    frame_functions: std::collections::HashSet<crate::diag::Span>,
    /// Functions a debug build calls by a body too: no frame can run them.
    body_functions: std::collections::HashSet<crate::diag::Span>,
}

/// What lowering notes of the source for a report made from a process: a
/// process names a loop by its `for` statement and a recursive call by its
/// span alone.
#[derive(Default)]
struct SourceNotes {
    /// The spans of a range loop's two bounds, by the `for` statement's.
    loop_bounds:
        std::collections::HashMap<crate::diag::Span, (crate::diag::Span, crate::diag::Span)>,
    /// The function each recursive call that keeps a frame calls.
    frame_calls: std::collections::HashMap<crate::diag::Span, String>,
}

impl LoweringContext<'_> {
    fn active_function(&self, key: InlineFunctionKey) -> bool {
        self.inline_functions
            .iter()
            .any(|active| active.conflicts(key))
            || (self.inline_functions.iter())
                .filter(|active| active.declaration == key.declaration)
                .count()
                >= MAX_STORE_INSTANCES
    }

    fn enter_function(&mut self, key: InlineFunctionKey) -> bool {
        !self.active_function(key) && self.inline_functions.insert(key)
    }
}

/// A shared value-function body per signature; `None` marks a signature whose
/// body cannot be shared (it reads state, has effects or uses caller values).
type SharedFunctions = std::collections::HashMap<String, Option<crate::ir::ProcessFunctionId>>;

/// Functions whose bodies may be evaluated while their arguments are constant
/// or inlined symbolically into a caller's Process value graph.
pub(super) fn process_functions<'a>(
    modules: &'a [Module],
    resolved: &'a Resolved,
    typed: &'a Typed,
) -> crate::ir::FunctionIndex<'a> {
    let mut functions = crate::ir::FunctionIndex::new(resolved);
    functions.set_enum_values(std::sync::Arc::clone(&typed.enum_values));
    functions.set_specialized_calls(typed.specialized_calls());
    for item in modules.iter().flat_map(|module| &module.items) {
        functions.insert_declaration(item);
        if let ast::Item::ExternBlock { abi, fns, .. } = item {
            functions.insert_extern(abi, fns);
        }
    }
    for implementation in modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| match item {
            ast::Item::Impl(implementation) => Some(implementation),
            _ => None,
        })
    {
        functions.insert_operator_impl(implementation);
        functions.insert_conversion_impl(implementation);
        let owner = if implementation.is_blanket() {
            None
        } else {
            let Some(owner) = functions.impl_owner(&implementation.target) else {
                continue;
            };
            Some(owner)
        };
        // A trait's methods also under the trait: two traits' `ping` share
        // one owner, and `A::ping(f)` called `B`'s (#192).
        let trait_ = implementation
            .trait_
            .as_ref()
            .and_then(|path| resolved.resolved(path.span))
            .map(|id| resolved.canonical_lang_item(id));
        for item in &implementation.items {
            if let ast::ImplItem::Fn(function) = item {
                if implementation.has_specialized_receiver()
                    && function.params.iter().any(|parameter| parameter.is_self)
                {
                    continue;
                }
                functions.insert_associated((owner, None), function);
                if trait_.is_some() {
                    functions.insert_associated((owner, trait_), function);
                }
            }
        }
    }
    let inherited = modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| match item {
            ast::Item::Impl(implementation) => Some(implementation),
            _ => None,
        })
        .filter_map(|implementation| {
            let owner = functions.impl_owner(&implementation.target)?;
            let trait_id = resolved.resolved(implementation.trait_.as_ref()?.span)?;
            let declaration = functions.declarations().trait_decl(trait_id)?;
            if matches!(resolved.lang_of(trait_id), Some("eq" | "ord")) {
                for function in declaration.items.iter().filter(|f| f.body.is_some()) {
                    functions.insert_comparison_default(implementation, function);
                }
            }
            Some((owner, declaration))
        })
        .flat_map(|(owner, declaration)| {
            declaration
                .items
                .iter()
                .filter(|function| function.body.is_some())
                .map(move |function| (owner, function))
        })
        .collect::<Vec<_>>();
    for (owner, function) in inherited {
        functions.insert_associated_default((Some(owner), None), function);
    }
    functions
}

/// Recover the concrete scalar/nominal portion of a function signature when
/// the expression type table intentionally has no entry for an imported call.
/// Indexed/generic substitution remains the type checker's job; this fallback
/// exists so an inlined result retains an explicit `integer`, `real`, `Char`,
/// enum, or struct identity in backend-independent Process IR.
/// Whether a written type is the kernel `Char`, through aliases: a user type
/// spelled `Char` is not text.
fn is_kernel_char(ty: &ast::Type, context: &LoweringContext<'_>) -> bool {
    let kernel = context.resolved.builtin("Char");
    kernel.is_some() && context.functions.declarations().scalar_type_id(ty) == kernel
}

fn declared_process_type(ty: &ast::Type, resolved: &Resolved) -> Option<crate::types::Ty> {
    let ast::Type::Path(path) = ty else {
        return None;
    };
    // The kernel the path resolves to, never a user type spelled like one.
    let definition = resolved.resolved(path.span)?;
    match resolved.builtin_name(definition) {
        Some("integer") => Some(crate::types::Ty::Integer),
        Some("natural") => Some(crate::types::Ty::Natural),
        Some("real") => Some(crate::types::Ty::Real),
        Some("Char") => Some(crate::types::Ty::Char),
        _ => matches!(
            resolved.def(definition)?.kind,
            crate::resolve::DefKind::Struct | crate::resolve::DefKind::Enum
        )
        .then_some(crate::types::Ty::named(definition)),
    }
}

/// Recover a concrete checked type from a function/local declaration while
/// source Process lowering still has access to source syntax. Stage 4 does
/// not persist a type for every contextual aggregate literal, so call
/// arguments such as `[1, 2]` and `{ .a = 1 }` must inherit the signature's
/// recursive shape before that signature disappears from Process IR.
/// The sized vector a field-less struct wraps (`struct W(Logic[7..0])`):
/// written without an index, `W` is that width and range, as a signal of it
/// already is.
/// A generic newtype's base with its parameters bound to `args`:
/// `unsigned<8>` for `Tagged<8>` of `struct Tagged<W: integer>(unsigned<W>)`.
fn generic_newtype_base(
    base: &ast::Type,
    args: &[ast::GenericArg],
    context: &DeclaredTypes<'_, '_>,
) -> Option<ast::Type> {
    let declarations = context.functions.declarations();
    let declaration = declarations.structure(declarations.scalar_type_id(base)?)?;
    if !declaration.fields.is_empty() {
        return None;
    }
    let bindings = declarations.arguments(&declaration.params, args).ok()?;
    Some(
        declarations
            .instantiate_type(&bindings, declaration.base.as_ref()?)?
            .into_owned(),
    )
}

fn sized_struct_base<'a>(
    definition: crate::resolve::DefId,
    context: &LoweringContext<'a>,
) -> Option<std::borrow::Cow<'a, ast::Type>> {
    let declarations = context.functions.declarations();
    let structure = declarations.structure(definition)?;
    if !structure.fields.is_empty() {
        return None;
    }
    declarations
        .array_representation(structure.base.as_ref()?)
        .filter(|base| matches!(base.as_ref(), ast::Type::Indexed { index: Some(_), .. }))
}

/// Declaration queries need no mutable Process arena or serialized layout.
struct DeclaredTypes<'q, 'a> {
    resolved: &'q Resolved,
    functions: &'q crate::ir::FunctionIndex<'a>,
    typed: &'q Typed,
    parameters: &'q std::collections::HashMap<String, i64>,
    arguments: &'q [(crate::resolve::DefId, crate::types::TypeArgument)],
}

impl DeclaredTypes<'_, '_> {
    fn constant(
        &self,
        value: &ast::Expr,
        expected: Option<&ast::Type>,
    ) -> Option<crate::types::consteval::Value> {
        if self.arguments.is_empty() {
            if let Some(ty) = expected {
                return crate::ir::lower_helpers::eval_type_argument(
                    value,
                    ty,
                    self.parameters,
                    self.functions,
                );
            }
        }
        crate::ir::lower_helpers::eval_applied_constant(
            value,
            expected,
            self.parameters,
            self.functions,
            self.arguments,
        )
    }

    fn index_word(&self, value: &ast::Expr) -> Option<i64> {
        if self.arguments.is_empty() {
            return crate::ir::eval_const_fns(value, self.parameters, self.functions, 0);
        }
        match self.constant(value, None)? {
            crate::types::consteval::Value::Integer(value) => i64::try_from(value).ok(),
            crate::types::consteval::Value::Natural(value) => i64::try_from(value).ok(),
            _ => None,
        }
    }
}

fn process_declared_type(
    ty: &ast::Type,
    context: &LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    declared_source_type(ty, &process_declared_types(context))
}

/// Whether an expression indexes or slices a call's result anywhere in it.
fn indexes_call(expression: &ast::Expr) -> bool {
    let mut found = false;
    crate::syntax::visit::read::expr(expression, &mut |_| {}, &mut |e| {
        let mut root = e;
        while let ast::Expr::Index { base, .. } | ast::Expr::Field { base, .. } = root {
            root = base;
        }
        found |= !std::ptr::eq(root, e) && matches!(root, ast::Expr::Call { .. });
    });
    found
}

fn process_declared_types<'q, 'a>(context: &'q LoweringContext<'a>) -> DeclaredTypes<'q, 'a> {
    DeclaredTypes {
        resolved: context.resolved,
        functions: context.functions,
        typed: context.typed,
        parameters: context.parameters,
        arguments: context.generic_arguments.last().map_or(&[], Vec::as_slice),
    }
}

fn declared_source_type(
    ty: &ast::Type,
    context: &DeclaredTypes<'_, '_>,
) -> Option<crate::types::Ty> {
    process_declared_type_inner(ty, context, &mut std::collections::HashSet::new())
}

fn process_declared_type_inner(
    ty: &ast::Type,
    context: &DeclaredTypes<'_, '_>,
    aliases: &mut std::collections::HashSet<crate::resolve::DefId>,
) -> Option<crate::types::Ty> {
    if matches!(ty, ast::Type::Path(_) | ast::Type::Generic { .. }) {
        let declarations = context.functions.declarations();
        if let Some(representation) = declarations.array_representation(ty) {
            let normalized = declarations.normalize_type(ty)?;
            let head = match normalized.as_ref() {
                ast::Type::Generic { base, .. } => base.as_ref(),
                head => head,
            };
            if let ast::Type::Path(path) = head {
                let owner = context
                    .resolved
                    .resolved(path.span)
                    .or_else(|| context.resolved.declared(path.span))?;
                if declarations.structure(owner).is_some() {
                    if !aliases.insert(owner) {
                        return None;
                    }
                    let checked = process_declared_type_inner(&representation, context, aliases);
                    aliases.remove(&owner);
                    let crate::types::Ty::Array { elem, len, low, .. } = checked? else {
                        return None;
                    };
                    return Some(crate::types::Ty::Array {
                        elem,
                        len,
                        low,
                        family: Some(owner),
                    });
                }
            }
        }
    }
    match ty {
        // `String` (std's `String` lang item) is the runtime string (alloc
        // proposal).
        ast::Type::Path(path)
            if context.resolved.resolved(path.span).is_some()
                && context.resolved.resolved(path.span) == context.resolved.lang("String") =>
        {
            Some(crate::types::Ty::Array {
                elem: Box::new(crate::types::Ty::Char),
                len: 0,
                family: None,
                low: 0,
            })
        }
        ast::Type::Path(path) => {
            if let Some(id) = context.resolved.resolved(path.span) {
                if let Some((_, crate::types::TypeArgument::Type(ty))) = context
                    .arguments
                    .iter()
                    .find(|(parameter, _)| *parameter == id)
                {
                    return Some(ty.clone());
                }
            }
            if let Some((definition, aliased)) =
                context.resolved.resolved(path.span).and_then(|definition| {
                    context
                        .functions
                        .declarations()
                        .alias_target(definition)
                        .map(|ty| (definition, ty))
                })
            {
                if !aliases.insert(definition) {
                    return None;
                }
                let result = process_declared_type_inner(aliased, context, aliases);
                aliases.remove(&definition);
                return result;
            }
            declared_process_type(ty, context.resolved)
        }
        ast::Type::Indexed {
            base,
            index,
            vector,
            ..
        } => {
            let base = process_declared_type_inner(base, context, aliases)?;
            let (length, low) = match index.as_deref() {
                None => (0, 0),
                Some(ast::Expr::Range { lo, hi, .. }) => {
                    let left = context.index_word(lo)?;
                    let right = context.index_word(hi)?;
                    (
                        u32::try_from(left.abs_diff(right).checked_add(1)?).ok()?,
                        left.min(right),
                    )
                }
                Some(index) => {
                    match crate::ir::eval_range_fns(index, context.parameters, context.functions) {
                        Some((left, right)) => (
                            u32::try_from(left.abs_diff(right).checked_add(1)?).ok()?,
                            left.min(right),
                        ),
                        None => (u32::try_from(context.index_word(index)?).ok()?, 0),
                    }
                }
            };
            match base {
                crate::types::Ty::Array {
                    elem,
                    len: 0,
                    family: Some(family),
                    ..
                } if *vector => Some(crate::types::Ty::Array {
                    elem,
                    len: length,
                    family: Some(family),
                    low,
                }),
                // Brackets always add a dimension, even for an unsized array alias.
                element => Some(crate::types::Ty::Array {
                    elem: Box::new(element),
                    len: length,
                    family: None,
                    low,
                }),
            }
        }
        ast::Type::Generic { base, args, .. } if tuple_type_base(base).is_some() => args
            .iter()
            .map(|arg| process_declared_type_inner(&arg.as_type()?, context, aliases))
            .collect::<Option<Vec<_>>>()
            .map(crate::types::Ty::Tuple),
        ast::Type::Generic { base, args, .. } => {
            match process_declared_type_inner(base, context, aliases)? {
                crate::types::Ty::Named(owner, _) => {
                    let applied = crate::types::nominal_application(
                        owner,
                        Some(args),
                        context.functions.declarations(),
                        &context.typed.enum_values,
                        |ty| declared_source_type(ty, context).unwrap_or(crate::types::Ty::Error),
                        |value, ty| context.constant(value, Some(ty)),
                    );
                    if context.resolved.lang("vec") == Some(owner) {
                        Some(
                            runtime_vec_element(&applied, context.resolved)
                                .map(runtime_array_of)
                                .unwrap_or(crate::types::Ty::Error),
                        )
                    } else {
                        Some(applied)
                    }
                }
                // `Tagged<8>` of `struct Tagged<W: integer>(unsigned<W>)`:
                // the base read with the arguments, or the family is unsized.
                crate::types::Ty::Array {
                    len: 0,
                    family: Some(family),
                    elem,
                    ..
                } => {
                    let sized = generic_newtype_base(base, args, context)
                        .and_then(|base| process_declared_type_inner(&base, context, aliases));
                    Some(match sized {
                        Some(crate::types::Ty::Array { len, low, .. }) if len > 0 => {
                            crate::types::Ty::Array {
                                elem,
                                len,
                                family: Some(family),
                                low,
                            }
                        }
                        _ => crate::types::Ty::Array {
                            elem,
                            len: 0,
                            family: Some(family),
                            low: 0,
                        },
                    })
                }
                other => Some(other),
            }
        }
        ast::Type::View { target, .. } => process_declared_type_inner(target, context, aliases),
        // Rewritten to `(,)<..>` before lowering (`types::lower_tuples`).
        ast::Type::Tuple { .. } => None,
    }
}

/// The arity of a lowered tuple type's base, `(,)` in `(,)<A, B>`.
fn tuple_type_base(base: &ast::Type) -> Option<usize> {
    match base {
        ast::Type::Path(path) => match path.segments.as_slice() {
            [name] => crate::types::tuple_struct_arity(&name.text),
            _ => None,
        },
        _ => None,
    }
}

/// The condition type, `core`'s `bool` lang item.
fn bool_type(resolved: &Resolved) -> Option<crate::types::Ty> {
    resolved.lang("bool").map(crate::types::Ty::named)
}

/// The element type of a packed layout: its family's element enum, read
/// from the declaration the layout records, never from its spelled key, or
/// the enum a plain array records.
fn packed_element_type(
    layout: &crate::ir::SourceLayout,
    functions: &crate::ir::FunctionIndex<'_>,
) -> Option<crate::types::Ty> {
    match &layout.kind {
        LayoutKind::Packed {
            owner: Some(family),
            ..
        } => functions.family_element_enum(*family),
        LayoutKind::Packed { element_owner, .. } => *element_owner,
        _ => None,
    }
    .map(crate::types::Ty::named)
}

/// The type of `base`'s `field` when `base` is of a generic struct whose
/// arguments are known.
fn applied_field_type(
    base: ProcessValueId,
    field: &str,
    context: &LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    let crate::types::Ty::Named(owner, Some(arguments)) = process_value_type(base, context)? else {
        return None;
    };
    let declaration = context.functions.declarations().structure(owner)?;
    let field = (declaration.fields.iter()).find(|declared| declared.name.text == field)?;
    let source = DeclaredTypes {
        resolved: context.resolved,
        functions: context.functions,
        typed: context.typed,
        parameters: context.parameters,
        arguments: &arguments,
    };
    declared_source_type(&field.ty, &source).filter(|ty| !ty.contains_error())
}

/// Recover the checked value shape from the declaration-owned layout. This is
/// more authoritative than an initializer expression for contextual literals:
/// `let bits: Bit[3..0] = "1010"` has a string token on the right but an array
/// of `Bit` values in storage.
fn process_type_from_layout(
    layout: &crate::ir::SourceLayout,
    functions: &crate::ir::FunctionIndex<'_>,
) -> Option<crate::types::Ty> {
    match &layout.kind {
        LayoutKind::Scalar { domain, owner, .. } => {
            owner.map(crate::types::Ty::named).or(match domain {
                crate::ir::ScalarDomain::Integer => Some(crate::types::Ty::Integer),
                crate::ir::ScalarDomain::Natural => Some(crate::types::Ty::Natural),
                crate::ir::ScalarDomain::Real => Some(crate::types::Ty::Real),
                crate::ir::ScalarDomain::Character => Some(crate::types::Ty::Char),
                crate::ir::ScalarDomain::Enum(_) | crate::ir::ScalarDomain::Bits => None,
            })
        }
        LayoutKind::Packed {
            width,
            field,
            owner,
            range,
            element,
            ..
        } => Some(crate::types::Ty::Array {
            elem: Box::new(match element {
                Some(element) => process_type_from_layout(element, functions)?,
                None => packed_element_type(layout, functions).unwrap_or(crate::types::Ty::Error),
            }),
            len: range
                .and_then(|range| range.len())
                .and_then(|length| u32::try_from(length).ok())
                .unwrap_or(*width / *field),
            family: *owner,
            // `float<32, 23>` is `8..-23`, not `31..0` (#887).
            low: range.map_or(0, |range| range.left.min(range.right)),
        }),
        LayoutKind::Array { range, element } => Some(crate::types::Ty::Array {
            elem: Box::new(process_type_from_layout(element, functions)?),
            len: range
                .and_then(|range| range.len())
                .and_then(|length| u32::try_from(length).ok())
                .unwrap_or(0),
            family: None,
            low: 0,
        }),
        LayoutKind::Struct { name, fields, .. }
            if crate::types::tuple_struct_arity(name).is_some() =>
        {
            fields
                .iter()
                .map(|field| process_type_from_layout(&field.layout, functions))
                .collect::<Option<Vec<_>>>()
                .map(crate::types::Ty::Tuple)
        }
        // Through a view, the value is its backing struct.
        LayoutKind::Struct { owner, .. } => {
            owner.map(|(head, backing)| crate::types::Ty::named(backing.unwrap_or(head)))
        }
        LayoutKind::Opaque { .. } => None,
    }
}

/// Apply a checked representation to an incomplete declaration layout.
/// Qualified scalar aliases may be opaque at elaboration, while an inferred
/// string length is absent from its unconstrained declaration. Preserve any
/// complete source layout, including constrained widths and written ranges.
fn process_layout_with_type(
    layout: &crate::ir::SourceLayout,
    ty: Option<&crate::types::Ty>,
    holds: &dyn Fn(&str) -> bool,
) -> crate::ir::SourceLayout {
    let mut concrete = layout.clone();
    if matches!(concrete.kind, LayoutKind::Opaque { width: None, .. }) {
        let domain = match ty {
            Some(crate::types::Ty::Integer) => Some(crate::ir::ScalarDomain::Integer),
            Some(crate::types::Ty::Natural) => Some(crate::ir::ScalarDomain::Natural),
            Some(crate::types::Ty::Real) => Some(crate::ir::ScalarDomain::Real),
            Some(crate::types::Ty::Char) => Some(crate::ir::ScalarDomain::Character),
            _ => None,
        };
        if let Some(domain) = domain {
            concrete.kind = LayoutKind::Scalar {
                width: ty
                    .and_then(crate::types::Ty::bit_width)
                    .expect("scalar width"),
                domain,
                nominal: None,
                owner: None,
                value_range: None,
            };
        }
    }
    if let (LayoutKind::Array { range, element }, Some(crate::types::Ty::Array { elem, len, .. })) =
        (&mut concrete.kind, ty)
    {
        if range.is_none() && *len != 0 {
            *range = Some(crate::ir::LayoutRange {
                left: 0,
                right: i64::from(*len) - 1,
            });
        }
        let element = process_layout_with_type(element, Some(elem), holds);
        concrete = crate::ir::SourceLayout::array(layout.span, *range, element, holds);
    }
    concrete
}

/// Compare source layouts as representations rather than diagnostic anchors.
/// Equal types commonly acquire different use-site spans; those spans must not
/// make an otherwise unique aggregate shape look ambiguous.
pub(super) fn process_layout_same_shape(
    left: &crate::ir::SourceLayout,
    right: &crate::ir::SourceLayout,
) -> bool {
    match (&left.kind, &right.kind) {
        (
            LayoutKind::Scalar {
                width: left_width,
                domain: left_domain,
                nominal: left_nominal,
                value_range: left_range,
                ..
            },
            LayoutKind::Scalar {
                width: right_width,
                domain: right_domain,
                nominal: right_nominal,
                value_range: right_range,
                ..
            },
        ) => {
            left_width == right_width
                && left_domain == right_domain
                && left_nominal == right_nominal
                && left_range == right_range
        }
        (
            LayoutKind::Packed {
                width: left_width,
                field: left_field,
                family: left_family,
                range: left_range,
                element_enum: left_element,
                element: left_composite,
                ..
            },
            LayoutKind::Packed {
                width: right_width,
                field: right_field,
                family: right_family,
                range: right_range,
                element_enum: right_element,
                element: right_composite,
                ..
            },
        ) => {
            left_width == right_width
                && left_field == right_field
                && left_family == right_family
                && left_range == right_range
                && left_element == right_element
                && match (left_composite, right_composite) {
                    (Some(left), Some(right)) => process_layout_same_shape(left, right),
                    (left, right) => left.is_none() && right.is_none(),
                }
        }
        (
            LayoutKind::Array {
                range: left_range,
                element: left_element,
            },
            LayoutKind::Array {
                range: right_range,
                element: right_element,
            },
        ) => left_range == right_range && process_layout_same_shape(left_element, right_element),
        (
            LayoutKind::Struct {
                name: left_name,
                view: left_view,
                fields: left_fields,
                ..
            },
            LayoutKind::Struct {
                name: right_name,
                view: right_view,
                fields: right_fields,
                ..
            },
        ) => {
            left_name == right_name
                && left_view == right_view
                && left_fields.len() == right_fields.len()
                && left_fields.iter().zip(right_fields).all(|(left, right)| {
                    left.name == right.name
                        && left.direction == right.direction
                        && process_layout_same_shape(&left.layout, &right.layout)
                })
        }
        (
            LayoutKind::Opaque {
                name: left_name,
                width: left_width,
            },
            LayoutKind::Opaque {
                name: right_name,
                width: right_width,
            },
        ) => left_name == right_name && left_width == right_width,
        _ => false,
    }
}

/// Build or recover the canonical recursive representation of a checked type.
/// Arrays and packed families are fully described by `Ty`; named structs reuse
/// an already elaborated declaration layout after proving all candidates share
/// one representation.
fn process_layout_for_type(
    ty: &crate::types::Ty,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
) -> Option<crate::ir::SourceLayout> {
    process_layout_for_type_inner(ty, span, context, &mut Default::default())
}

fn process_layout_for_type_inner(
    ty: &crate::types::Ty,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
    active: &mut std::collections::HashSet<crate::types::Ty>,
) -> Option<crate::ir::SourceLayout> {
    let kind = match ty {
        crate::types::Ty::Integer => LayoutKind::Scalar {
            width: 64,
            domain: crate::ir::ScalarDomain::Integer,
            nominal: None,
            owner: None,
            value_range: None,
        },
        crate::types::Ty::Natural => LayoutKind::Scalar {
            width: 64,
            domain: crate::ir::ScalarDomain::Natural,
            nominal: None,
            owner: None,
            value_range: None,
        },
        crate::types::Ty::Real => LayoutKind::Scalar {
            width: 64,
            domain: crate::ir::ScalarDomain::Real,
            nominal: None,
            owner: None,
            value_range: None,
        },
        crate::types::Ty::Char => LayoutKind::Scalar {
            width: 32,
            domain: crate::ir::ScalarDomain::Character,
            nominal: None,
            owner: None,
            value_range: None,
        },
        crate::types::Ty::Array {
            elem: _,
            len,
            family: Some(family),
            low,
        } => {
            let key = context.functions.nominal_type_key(*family)?;
            let element_enum = context.design.array_element_of_family.get(family).cloned();
            // A format's range is its type (`float<32, 23>` is `8..-23`):
            // a local of a type parameter bound to one is laid out from this
            // type alone, and read `self::low` as 0 (#887). It descends, as
            // a width-only `unsigned<8>` does (#853); a newtype over a sized
            // array (`struct States([State; 3])`) is that array, ascending.
            let (first, last) = (*low, low.checked_add(i64::from(len.saturating_sub(1)))?);
            let range = if sized_array_family(*family, context) {
                crate::ir::LayoutRange {
                    left: first,
                    right: last,
                }
            } else {
                crate::ir::LayoutRange {
                    left: last,
                    right: first,
                }
            };
            LayoutKind::Packed {
                width: *len,
                field: 1,
                family: key,
                owner: Some(*family),
                signed: crate::types::is_signed_word(context.resolved, *family),
                range: (*len != 0).then_some(range),
                element_enum,
                element: None,
                element_owner: context.functions.family_element_enum(*family),
            }
        }
        crate::types::Ty::Array {
            elem,
            len,
            family: None,
            low,
        } => {
            let range = if *len == 0 {
                None
            } else {
                Some(crate::ir::LayoutRange {
                    left: *low,
                    right: low.checked_add(i64::from(*len) - 1)?,
                })
            };
            let element = process_layout_for_type_inner(elem, span, context, active)?;
            let holds = crate::ir::storage::codes_held(&context.design.logic_encodings);
            return Some(crate::ir::SourceLayout::array(span, range, element, &holds));
        }
        crate::types::Ty::Named(definition, ..) => {
            let info = context.resolved.def(*definition)?;
            if let Some(aliased) = context.functions.declarations().alias_target(*definition) {
                let concrete = process_declared_type(aliased, context)?;
                return process_layout_for_type_inner(&concrete, span, context, active);
            }
            if info.kind == crate::resolve::DefKind::Enum {
                let qualified = context.resolved.qualified_name(*definition);
                let key = qualified
                    .filter(|name| context.design.enum_syms.contains_key(name))
                    .or_else(|| {
                        context
                            .design
                            .enum_syms
                            .contains_key(&info.name)
                            .then(|| info.name.clone())
                    })?;
                LayoutKind::Scalar {
                    width: context.design.enum_width(&key)?,
                    domain: crate::ir::ScalarDomain::Enum(key.clone()),
                    nominal: Some(key),
                    owner: Some(*definition),
                    value_range: None,
                }
            } else if info.kind == crate::resolve::DefKind::Struct {
                if let Some(layout) = context.design.type_layouts.get(definition) {
                    return Some(layout.clone());
                }
                if let Some(layout) = struct_layout_with_arguments_inner(ty, span, context, active)
                {
                    return Some(layout);
                }
                let mut candidates = context
                    .process_ir
                    .storages
                    .iter()
                    .filter(|storage| storage.ty.as_ref() == Some(ty))
                    .filter_map(|storage| storage.layout.as_ref())
                    .chain(context.design.source_layouts.values().filter(|layout| {
                        process_type_from_layout(layout, context.functions).as_ref() == Some(ty)
                    }));
                let first = candidates.next()?.clone();
                return candidates
                    .all(|candidate| process_layout_same_shape(&first, candidate))
                    .then_some(first);
            } else {
                return None;
            }
        }
        crate::types::Ty::Tuple(elems) => LayoutKind::Struct {
            name: crate::types::tuple_struct_name(elems.len()),
            view: None,
            owner: context.functions.tuple_owner(elems.len()),
            fields: elems
                .iter()
                .enumerate()
                .map(|(index, elem)| {
                    Some(crate::ir::LayoutField {
                        name: index.to_string(),
                        direction: None,
                        layout: process_layout_for_type_inner(elem, span, context, active)?,
                    })
                })
                .collect::<Option<Vec<_>>>()?,
            overlay: false,
        },
        crate::types::Ty::Void | crate::types::Ty::Error => return None,
    };
    Some(crate::ir::SourceLayout { span, kind })
}

/// `Maybe<integer>` from its checked type: the generic struct's fields with
/// its type arguments put in. A field written as a bare parameter (`T`)
/// takes the argument's layout, another its own declared type. A value
/// built with no written type (a sum type's `Maybe::Nothing`) had no other
/// way to be laid out.
fn struct_layout_with_arguments(
    ty: &crate::types::Ty,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
) -> Option<crate::ir::SourceLayout> {
    struct_layout_with_arguments_inner(ty, span, context, &mut Default::default())
}

fn struct_layout_with_arguments_inner(
    ty: &crate::types::Ty,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
    active: &mut std::collections::HashSet<crate::types::Ty>,
) -> Option<crate::ir::SourceLayout> {
    let crate::types::Ty::Named(definition, Some(arguments)) = ty else {
        return None;
    };
    let declaration = context.functions.declarations().structure(*definition)?;
    if !active.insert(ty.clone()) {
        return None;
    }
    let result = (|| {
        let source = DeclaredTypes {
            resolved: context.resolved,
            functions: context.functions,
            typed: context.typed,
            parameters: context.parameters,
            arguments,
        };
        // A derived struct (`struct Derived<U, M>(Packet<U, M>)`) inherits
        // its base's fields, then adds its own (spec: derivation), under its
        // own name as elaboration lays it out; a newtype over a non-record
        // (`struct Tagged<W: integer>(unsigned<W>)`) is that representation.
        let mut fields = match &declaration.base {
            Some(base) => {
                let base = declared_source_type(base, &source)?;
                let layout = process_layout_for_type_inner(&base, span, context, active)?;
                match layout.kind {
                    LayoutKind::Struct { fields, .. } => fields,
                    _ if declaration.fields.is_empty() => return Some(layout),
                    _ => return None,
                }
            }
            None => Vec::new(),
        };
        let own = declaration
            .fields
            .iter()
            .map(|field| {
                let field_type = declared_source_type(&field.ty, &source)?;
                let mut layout = process_layout_for_type_inner(&field_type, span, context, active)?;
                if let ast::Type::Indexed {
                    index: Some(index), ..
                } = &field.ty
                {
                    if let ast::Expr::Range { lo, hi, .. } = index.as_ref() {
                        let range = crate::ir::LayoutRange {
                            left: source.index_word(lo)?,
                            right: source.index_word(hi)?,
                        };
                        if let LayoutKind::Array {
                            range: destination, ..
                        }
                        | LayoutKind::Packed {
                            range: destination, ..
                        } = &mut layout.kind
                        {
                            *destination = Some(range);
                        }
                    }
                }
                Some(crate::ir::LayoutField {
                    name: field.name.text.clone(),
                    direction: None,
                    layout,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        fields.extend(own);
        Some(crate::ir::SourceLayout {
            span,
            kind: LayoutKind::Struct {
                name: context.functions.nominal_type_key(*definition)?,
                view: None,
                owner: Some(context.functions.impl_owner_of(*definition)),
                overlay: context.functions.is_sum_overlay(&fields),
                fields,
            },
        })
    })();
    active.remove(ty);
    result
}

fn process_aggregate_layout_for_type(
    ty: &crate::types::Ty,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
) -> Option<crate::ir::SourceLayout> {
    let aggregate = matches!(
        ty,
        crate::types::Ty::Array { .. } | crate::types::Ty::Tuple(_)
    ) || matches!(ty, crate::types::Ty::Named(definition, ..)
            if context.resolved.kind_of(*definition) == Some(crate::resolve::DefKind::Struct));
    aggregate.then(|| process_layout_for_type(ty, span, context))?
}

fn constant_suffixes<'a>(
    modules: &'a [Module],
    functions: &'a crate::ir::FunctionIndex<'a>,
) -> std::collections::HashMap<String, Vec<ConstantSuffix<'a>>> {
    let resolved = functions.resolved();
    let declarations = functions.declarations();
    let mut suffixes = std::collections::HashMap::<String, Vec<ConstantSuffix<'a>>>::new();
    for implementation in modules.iter().flat_map(|module| &module.items) {
        let ast::Item::Impl(implementation) = implementation else {
            continue;
        };
        let Some(trait_path) = &implementation.trait_ else {
            continue;
        };
        let suffix = resolved.resolved(trait_path.span);
        if suffix.and_then(|definition| resolved.lang_of(definition)) != Some("suffix") {
            continue;
        }
        let Some(ast::GenericArg::Positional(ast::Expr::StrLit { text: symbol, .. })) =
            implementation.trait_args.first()
        else {
            continue;
        };
        let Some(target) = declarations.scalar_type_id(&implementation.target) else {
            continue;
        };
        for item in &implementation.items {
            let ast::ImplItem::Fn(function) = item else {
                continue;
            };
            if function.name.text != "suffix" {
                continue;
            }
            if function.body.is_none() {
                continue;
            }
            let Some(parameter) = function.params.iter().find(|parameter| !parameter.is_self)
            else {
                continue;
            };
            let domain = match parameter
                .ty
                .as_ref()
                .and_then(|ty| declarations.scalar_type_id(ty))
            {
                Some(id) if Some(id) == resolved.builtin("integer") => SuffixDomain::Integer,
                Some(id) if Some(id) == resolved.builtin("real") => SuffixDomain::Real,
                _ => continue,
            };
            suffixes
                .entry(symbol.clone())
                .or_default()
                .push(ConstantSuffix {
                    target,
                    declarations,
                    domain,
                    function,
                    implementation,
                });
        }
    }
    suffixes
}

fn real_literal(text: &str) -> Option<f64> {
    text.replace('_', "").parse().ok()
}

/// The number `text` with this suffix is, when the shared evaluator finds
/// one: a kernel number, or that of a type derived from one (`time`).
fn suffix_number(text: &str, suffix: &ConstantSuffix<'_>) -> Option<ProcessNumber> {
    use crate::types::consteval::{evaluate_suffix, Source, Value};
    let mut source = Source::new(suffix.declarations);
    if suffix.declarations.resolved().lang_of(suffix.target) == Some("time") {
        source = source.on_timeline();
    }
    let value = evaluate_suffix(
        text,
        suffix.function,
        suffix.implementation,
        &source,
        suffix.function.name.span,
    )
    .ok()?;
    ["integer", "natural", "real"].iter().find_map(|kernel| {
        let kernel = suffix.declarations.resolved().builtin(kernel)?;
        match source.project_derived(&value, kernel)?.as_ref() {
            // The word of a checked integer, or of a time.
            Value::Integer(value) => Some(ProcessNumber::Integer(vec![*value as u64])),
            Value::Natural(value) => Some(ProcessNumber::Integer(vec![*value])),
            Value::Real(value) => Some(ProcessNumber::Real(value.to_bits())),
            _ => None,
        }
    })
}

fn normalized_suffix(
    text: &str,
    symbol: &str,
    context: &LoweringContext<'_>,
) -> Option<ProcessNumber> {
    let [suffix] = context.suffixes.get(symbol)?.as_slice() else {
        return None;
    };
    suffix_number(text, suffix)
}

/// What lowering the hardware items and then the testbench of one design
/// share: the source's constants and functions, the function bodies shared
/// across processes, and what is reported when lowering ends.
pub(crate) struct Procedures<'a> {
    modules: &'a [Module],
    resolved: &'a Resolved,
    typed: &'a Typed,
    hierarchy: &'a Hierarchy,
    /// A debug build keeps each source call a call a debugger stops in, even
    /// of a function of constants.
    keep_calls: bool,
    suffixes: std::collections::HashMap<String, Vec<ConstantSuffix<'a>>>,
    functions: &'a crate::ir::FunctionIndex<'a>,
    shared_functions: std::cell::RefCell<SharedFunctions>,
    #[allow(clippy::type_complexity)]
    called_bodies: std::cell::RefCell<CalledBodies>,
    recursive_calls: std::cell::RefCell<Vec<(String, crate::diag::Span, crate::diag::Span, bool)>>,
    rejected: std::cell::RefCell<Vec<crate::diag::Diagnostic>>,
    self_calls: std::cell::RefCell<std::collections::HashSet<ProcessValueId>>,
    notes: std::cell::RefCell<SourceNotes>,
}

/// Where the hardware's processes wait, by id, while the testbench's are
/// lowered before them: no process of a test is numbered so.
const PARKED: u32 = 1 << 30;

impl<'a> Procedures<'a> {
    pub(crate) fn new(
        modules: &'a [Module],
        resolved: &'a Resolved,
        typed: &'a Typed,
        hierarchy: &'a Hierarchy,
        functions: &'a crate::ir::FunctionIndex<'a>,
        keep_calls: bool,
    ) -> Self {
        Self {
            modules,
            resolved,
            typed,
            hierarchy,
            keep_calls,
            suffixes: constant_suffixes(modules, functions),
            functions,
            shared_functions: Default::default(),
            called_bodies: Default::default(),
            recursive_calls: Default::default(),
            rejected: Default::default(),
            self_calls: Default::default(),
            notes: Default::default(),
        }
    }

    /// The function the recursive call at `call` calls, where it keeps a
    /// frame.
    pub(crate) fn frame_call(&self, call: crate::diag::Span) -> Option<String> {
        self.notes.borrow().frame_calls.get(&call).cloned()
    }

    /// Where the range of the loop at `span` writes its first bound, or its
    /// second: the loop itself where it is over no written range.
    pub(crate) fn loop_bound(&self, span: crate::diag::Span, first: bool) -> crate::diag::Span {
        match self.notes.borrow().loop_bounds.get(&span) {
            Some(&(left, right)) => match first {
                true => left,
                false => right,
            },
            None => span,
        }
    }

    /// What one process of the instance at `root_path` is lowered with.
    fn context<'c>(
        &'c self,
        design: &'c Design,
        process_ir: &'c mut ProcessIr,
        root_path: &'c str,
        parameters: &'c std::collections::HashMap<String, i64>,
    ) -> LoweringContext<'c> {
        LoweringContext {
            keep_calls: self.keep_calls,
            modules: self.modules,
            resolved: self.resolved,
            typed: self.typed,
            design,
            hierarchy: self.hierarchy,
            root_path,
            aliases: &[],
            parameter_enums: &[],
            process_ir,
            suffixes: &self.suffixes,
            constant_stack: std::collections::HashSet::new(),
            functions: self.functions,
            parameters,
            value_bindings: Vec::new(),
            constant_lets: Default::default(),
            generic_arguments: Vec::new(),
            qualified_arguments: Vec::new(),
            family_locals: std::collections::HashMap::new(),
            shared_calls: std::collections::HashMap::new(),
            captured: std::collections::HashMap::new(),
            self_formats: Vec::new(),
            widening: std::collections::HashSet::new(),
            inline_self_values: Vec::new(),
            inline_return_types: Vec::new(),
            inline_return_blocks: Vec::new(),
            inline_functions: std::collections::HashSet::new(),
            inline_scope: None,
            inline_value_locals: Vec::new(),
            inline_value_branches: Vec::new(),
            cfg_call_cache: Vec::new(),
            shown_calls: Vec::new(),
            selected_operator_calls: Vec::new(),
            shared_functions: &self.shared_functions,
            called_bodies: &self.called_bodies,
            building_body: false,
            only_body: None,
            recursive_calls: &self.recursive_calls,
            rejected: &self.rejected,
            self_calls: &self.self_calls,
            notes: &self.notes,
            frames: Vec::new(),
            frame_functions: Default::default(),
            body_functions: Default::default(),
        }
    }

    /// Lower each hardware item of `design` to a process in `process_ir`, an
    /// arena of their own: every process and concurrent statement, simulated
    /// as a CFG that runs whenever a signal it reads changes. Gives the item
    /// each process is of, in order. What an item writes is not known before
    /// this, so its writes are not resolved yet (`finish_items`).
    pub(crate) fn lower_items(&self, design: &Design, process_ir: &mut ProcessIr) -> Vec<usize> {
        let (modules, resolved, hierarchy) = (self.modules, self.resolved, self.hierarchy);
        let functions = self.functions;
        // The codes hardware lowering gave each enum: a constant is stored alike.
        functions.set_enum_codes(
            (functions.declarations().enumerations())
                .filter_map(|(owner, _)| {
                    let numbers = design.enum_numbers.get(&functions.enum_id_key(owner)?)?;
                    let codes = numbers.iter().map(|(&code, &number)| (number, code));
                    Some((owner, codes.collect()))
                })
                .collect(),
        );
        let mut lowered = Vec::new();
        for (index, item) in design.procedural_items.iter().enumerate() {
            let connection = match &item.body {
                ItemBody::Source => None,
                ItemBody::Connection { assignment, .. } => Some(vec![assignment.as_ref().clone()]),
                // Lowered once it is known what else drives them.
                ItemBody::Copy { .. } | ItemBody::Resolution(_) => continue,
            };
            let Some((root, owner)) = instance_at(hierarchy, &item.path) else {
                continue;
            };
            let entity = hierarchy.instance(owner).entity_id;
            let items = crate::testbench::implementation_items(modules, resolved, entity);
            let statements = connection.or_else(|| {
                items.iter().find_map(|candidate| match candidate {
                    ImplItem::Process(process) if process.span == item.span => {
                        Some(process.body.stmts.clone())
                    }
                    ImplItem::Stmt(statement) if ast::stmt_span(statement) == item.span => {
                        Some(vec![statement.clone()])
                    }
                    // A statement a generate built, its loop values written in.
                    // A concurrent one reads the generate's block locals it names
                    // (`let s: T = a[k] + 1; y[k] = s;`): they open the item.
                    ImplItem::Stmt(statement) => {
                        generate_leaf(statement, item.span).map(|(leaf, lets)| {
                            let written = |statement: &Stmt| {
                                let mut statement = (item.bindings.iter()).fold(
                                    statement.clone(),
                                    |statement, (name, value)| {
                                        crate::ir::subst_stmt(&statement, name, *value)
                                    },
                                );
                                name_built_instances(&mut statement, &item.instances);
                                statement
                            };
                            match written(leaf) {
                                Stmt::Process(process) => process.body.stmts,
                                statement => {
                                    let mut read = crate::syntax::pretty::print_stmts(
                                        std::slice::from_ref(&statement),
                                    );
                                    let mut opening = Vec::new();
                                    for local in lets.into_iter().rev() {
                                        let Stmt::Let(declaration) = local else {
                                            continue;
                                        };
                                        // An instance is structure, which the
                                        // statement reads as the entity's own.
                                        if declaration_is_entity(declaration, resolved) {
                                            continue;
                                        }
                                        if super::block_locals::mentions_name(
                                            &read,
                                            &declaration.name.text,
                                        ) {
                                            read.push_str(&crate::syntax::pretty::print_stmts(
                                                std::slice::from_ref(local),
                                            ));
                                            opening.push(written(local));
                                        }
                                    }
                                    opening.reverse();
                                    opening.push(statement);
                                    opening
                                }
                            }
                        })
                    }
                    _ => None,
                })
            });
            let Some(statements) = statements else {
                continue;
            };
            let statements = statements.as_slice();
            let id = ProcessId(process_ir.processes.len() as u32);
            let mut process = {
                let mut context = LoweringContext {
                    aliases: &item.aliases,
                    parameter_enums: &item.parameter_enums,
                    ..self.context(design, &mut *process_ir, &item.path, &item.parameters)
                };
                let mut process = lower_process(
                    id,
                    owner,
                    // Unlabeled, a hardware item is named for the first signal
                    // it writes, as a combinational one always was.
                    // Named once what it writes is known (`finish_items`).
                    item.label.clone(),
                    item.span,
                    // Reactive from the start: a hardware write does not settle.
                    ProcessActivation::Reactive {
                        sensitivity: Vec::new(),
                    },
                    statements,
                    &mut context,
                );
                split_group_index_writes(&mut process, &mut context);
                process
            };
            process.root = root;
            if matches!(item.body, ItemBody::Connection { wiring: true, .. }) {
                process.region = ProcessRegion::Wiring;
            }
            process_ir.processes.push(process);
            lowered.push(index);
        }
        lowered
    }

    /// Attach typed procedural behavior and an optional native-test plan to the
    /// canonical hardware process product already built by source lowering.
    ///
    /// One explicit test process becomes one CFG. Legacy impl-scope test statements
    /// remain one implicit foreground process so their existing sequential/`await`
    /// behavior is preserved until the syntax is retired. Hardware CFGs retain
    /// their existing values, control flow, and ownership for every compiler output.
    ///
    /// With `keep_calls`, for a debug build, each source call stays a call a
    /// debugger stops in, even of a function of constants.
    pub(crate) fn lower_tests(
        &self,
        plan: Option<&TestPlan>,
        design: &mut Design,
        sink: &mut crate::diag::DiagnosticSink,
    ) {
        let (modules, resolved, hierarchy) = (self.modules, self.resolved, self.hierarchy);
        let functions = self.functions;
        // Hardware CFGs already exist from source hardware lowering. Retain their
        // arena and ownership; lowering stimulus must never reconstruct hardware
        // from a scheduler view. Procedural entries stay before hardware entries
        // to preserve the runtime's foreground/clock dispatch order.
        let parameters = std::collections::HashMap::new();
        self.called_bodies.borrow_mut().enabled = true;
        let mut process_ir = std::mem::take(&mut design.process_ir);
        let hardware_processes = std::mem::take(&mut process_ir.processes);
        // The hardware's locals name their processes, which move behind the
        // tests': out of the way of the ids those are lowered with first.
        let hardware_values = process_ir.values.len();
        for value in &mut process_ir.values {
            if let ProcessValueKind::Local { process, .. } = &mut value.kind {
                process.0 += PARKED;
            }
        }

        for test in plan.into_iter().flat_map(|plan| &plan.tests) {
            let root_path = hierarchy.root_path(test.root);
            let items = crate::testbench::implementation_items(modules, resolved, test.entity);
            let mut test_processes = Vec::new();
            let mut legacy_items = Vec::new();

            register_test_storages(
                &items,
                modules,
                &DeclaredTypes {
                    resolved,
                    functions,
                    typed: self.typed,
                    parameters: &parameters,
                    arguments: &[],
                },
                hierarchy,
                test.root,
                &root_path,
                design,
                &mut process_ir,
            );

            // Legacy bare testbench statements and declarations form one
            // source-ordered implicit process. Keep a
            // declaration before the first statement as reset state, but do not
            // hoist a later initializer across an earlier statement/await. DUT
            // instance declarations are not Process storage and stay outside this
            // legacy ordering rule.
            let wired = (design.test_connections.iter()).any(|item| item.path == root_path);
            let mut saw_legacy_statement = false;
            let mut ordered_initializers = std::collections::HashSet::new();
            for item in &items {
                match item {
                    ImplItem::Stmt(statement)
                        if !crate::testbench::is_clock_statement(statement) =>
                    {
                        saw_legacy_statement = true;
                    }
                    ImplItem::Let(declaration)
                        if saw_legacy_statement && declaration.value.is_some() =>
                    {
                        let Some(definition) = resolved.declared(declaration.name.span) else {
                            continue;
                        };
                        if process_ir.storages.iter().any(|storage| {
                            storage.owner == test.root && storage.source == Some(definition)
                        }) {
                            ordered_initializers.insert(definition);
                        }
                    }
                    _ => {}
                }
            }

            // Initializers are ordinary canonical CFGs with an earlier activation
            // boundary. Their locals, returned calls and suspension are real state,
            // never an expression evaluated against a fake process id.
            let mut initializer_process = ProcessCfg {
                id: ProcessId(process_ir.processes.len() as u32),
                root: test.root,
                owner: test.root,
                label: Some(format!("{root_path}::<initializers>")),
                span: test.span,
                activation: ProcessActivation::Initialization,
                region: ProcessRegion::Procedural,
                entry: ProcessBlockId(0),
                inline_calls: Vec::new(),
                locals: Vec::new(),
                blocks: vec![ProcessBlock::empty(ProcessBlockId(0))],
            };
            let initializers = items
                .iter()
                .filter_map(|item| match item {
                    ImplItem::Let(declaration) if declaration.value.is_some() => Some(declaration),
                    _ => None,
                })
                .filter(|declaration| {
                    resolved
                        .declared(declaration.name.span)
                        .is_some_and(|definition| {
                            !ordered_initializers.contains(&definition)
                                && process_ir.storages.iter().any(|storage| {
                                    storage.owner == test.root && storage.source == Some(definition)
                                })
                        })
                })
                .collect::<Vec<_>>();
            {
                let mut context = self.context(design, &mut process_ir, &root_path, &parameters);
                let mut block = ProcessBlockId(0);
                for declaration in initializers {
                    block = lower_ordered_storage_initializer(
                        declaration,
                        &mut context,
                        &mut initializer_process,
                        block,
                    )
                    .expect("registered initializer storage");
                }
                cfg_calls::lower_value_calls(&mut initializer_process, &mut context);
            }
            if !initializer_process.blocks[0].instructions.is_empty()
                || initializer_process.blocks.len() > 1
            {
                test_processes.push(initializer_process.id);
                process_ir.processes.push(initializer_process);
            }

            // The computed connections of its instances: concurrent
            // assignments, as an entity's are.
            for item in (design.test_connections.iter()).filter(|item| item.path == root_path) {
                let ItemBody::Connection {
                    assignment: connection,
                    wiring,
                } = &item.body
                else {
                    continue;
                };
                let id = ProcessId(process_ir.processes.len() as u32);
                let mut process = lower_process(
                    id,
                    test.root,
                    Some(format!("{root_path}::<connection:{}>", id.0)),
                    item.span,
                    ProcessActivation::Reactive {
                        sensitivity: Vec::new(),
                    },
                    std::slice::from_ref(connection),
                    &mut self.context(design, &mut process_ir, &root_path, &item.parameters),
                );
                process.activation = ProcessActivation::Reactive {
                    sensitivity: crate::ir::sensitivity::of_blocks(
                        &process.blocks,
                        &process_ir,
                        &design.meta_of,
                    ),
                };
                if *wiring {
                    process.region = ProcessRegion::Wiring;
                }
                process_ir.processes.push(process);
                test_processes.push(id);
            }

            for item in &items {
                match item {
                    ImplItem::Process(process) => {
                        let id = ProcessId(process_ir.processes.len() as u32);
                        let label = process
                            .label
                            .as_ref()
                            .map(|label| format!("{root_path}::{}", label.text));
                        let activation = process_activation(
                            &process.body.stmts,
                            &root_path,
                            design,
                            resolved,
                            test.root,
                            &process_ir,
                        );
                        let lowered = {
                            let mut context =
                                self.context(design, &mut process_ir, &root_path, &parameters);
                            lower_process(
                                id,
                                test.root,
                                label,
                                process.span,
                                activation,
                                &process.body.stmts,
                                &mut context,
                            )
                        };
                        process_ir.processes.push(lowered);
                        test_processes.push(id);
                    }
                    ImplItem::Stmt(statement)
                        if crate::testbench::is_clock_statement(statement) =>
                    {
                        // Legacy impl-scope syntax still denotes a concurrent
                        // clock process. Keeping it in the foreground statement
                        // list would make Process IR lose the scheduling boundary.
                        // Give it an ordinary reactive CFG now.
                        let id = ProcessId(process_ir.processes.len() as u32);
                        let statements = std::slice::from_ref(statement);
                        let activation = process_activation(
                            statements,
                            &root_path,
                            design,
                            resolved,
                            test.root,
                            &process_ir,
                        );
                        let lowered = {
                            let mut context =
                                self.context(design, &mut process_ir, &root_path, &parameters);
                            lower_process(
                                id,
                                test.root,
                                Some(format!("{root_path}::<clock:{}>", id.0)),
                                ast::stmt_span(statement),
                                activation,
                                statements,
                                &mut context,
                            )
                        };
                        process_ir.processes.push(lowered);
                        test_processes.push(id);
                    }
                    ImplItem::Stmt(_) => legacy_items.push(*item),
                    ImplItem::Let(declaration)
                        if saw_legacy_statement
                            && wired
                            && declaration_is_entity(declaration, resolved) =>
                    {
                        legacy_items.push(*item);
                    }
                    ImplItem::Let(declaration)
                        if resolved
                            .declared(declaration.name.span)
                            .is_some_and(|definition| {
                                ordered_initializers.contains(&definition)
                            }) =>
                    {
                        legacy_items.push(*item);
                    }
                    ImplItem::Type { .. } => {}
                    ImplItem::Const(_)
                    | ImplItem::Fn(_)
                    | ImplItem::ModeField { .. }
                    | ImplItem::Let(_)
                    | ImplItem::AttrBinding(_)
                    | ImplItem::Attr(_)
                    | ImplItem::Block(_) => {}
                }
            }

            if !legacy_items.is_empty() {
                let id = ProcessId(process_ir.processes.len() as u32);
                let span = legacy_items
                    .first()
                    .map(|item| match item {
                        ImplItem::Stmt(statement) => ast::stmt_span(statement),
                        ImplItem::Let(declaration) => declaration.span,
                        _ => test.span,
                    })
                    .unwrap_or(test.span);
                let lowered = {
                    let mut context =
                        self.context(design, &mut process_ir, &root_path, &parameters);
                    lower_legacy_process(
                        id,
                        test.root,
                        Some(format!("{root_path}::<legacy>")),
                        span,
                        ProcessActivation::TimeZero,
                        &legacy_items,
                        &mut context,
                    )
                };
                process_ir.processes.push(lowered);
                test_processes.push(id);
            }

            process_ir.tests.push(ProcessTest {
                entity: test.entity,
                root: test.root,
                qualified_name: test.qualified_name.clone(),
                span: test.span,
                directives: test.directives,
                processes: test_processes,
            });
        }

        let hardware_offset = process_ir.processes.len() as u32;
        for mut process in hardware_processes {
            process.id = ProcessId(process.id.0 + hardware_offset);
            if let Some(test) = process_ir
                .tests
                .iter_mut()
                .find(|test| test.root == process.root)
            {
                test.processes.push(process.id);
            }
            process_ir.processes.push(process);
        }

        for value in &mut process_ir.values[..hardware_values] {
            if let ProcessValueKind::Local { process, .. } = &mut value.kind {
                process.0 = process.0 - PARKED + hardware_offset;
            }
        }
        let first_body = process_ir.processes.len() as u32;
        for bodies::Built { mut body, .. } in
            std::mem::take(&mut *self.called_bodies.borrow_mut()).bodies
        {
            body.id.0 = body.id.0 - BODIES + first_body;
            process_ir.processes.push(body);
        }
        for value in &mut process_ir.values[hardware_values..] {
            if let ProcessValueKind::Local { process, .. }
            | ProcessValueKind::BodyCall { body: process, .. } = &mut value.kind
            {
                if process.0 >= BODIES {
                    process.0 = process.0 - BODIES + first_body;
                }
            }
        }

        // A value lowered twice (once to find its shape) is rejected twice.
        let mut said = std::collections::HashSet::new();
        for diagnostic in self.rejected.take() {
            if said.insert((diagnostic.message.clone(), diagnostic.primary)) {
                sink.emit(diagnostic);
            }
        }
        let mut reported = std::collections::HashSet::new();
        for (name, call, function, polymorphic) in self.recursive_calls.take() {
            if polymorphic && reported.insert(function) {
                sink.emit(
                crate::diag::Diagnostic::error(format!(
                    "`{name}` calls itself with arguments of other types, so it has no finite expansion"
                ))
                .with_code(crate::diag::codes::RECURSIVE_CALL)
                .at(call)
                .label(function, "this function")
                .help(
                    "each call would need a new copy of the function for its new argument \
                     types, without end; recurse with the types it was called with",
                ),
            );
            } else if reported.insert(function) {
                sink.emit(
                crate::diag::Diagnostic::error(format!(
                    "`{name}` calls itself, directly or through other calls, and cannot keep a frame"
                ))
                .with_code(crate::diag::codes::RECURSIVE_CALL)
                .at(call)
                .label(function, "this function")
                .help(
                    "a recursive testbench function keeps one frame per call and copies a written \
                     parameter back to its argument on return, which this version does for a \
                     local argument only; pass a local, or write the recursion as a loop",
                ),
            );
            }
        }

        split_struct_writes(&mut process_ir, design);
        // A value of an array of vectors or structs, or one holding such an array,
        // is as wide as the fields it is stored in, whatever its type counts.
        let widths: Vec<Option<u32>> = (0..process_ir.values.len() as u32)
            .map(|id| {
                process_value_source_layout(ProcessValueId(id), &process_ir)
                    .filter(|layout| layout.holds_composite())
                    .and_then(SourceLayout::packed_width)
            })
            .collect();
        for (value, width) in process_ir.values.iter_mut().zip(widths) {
            value.bit_width = width.or(value.bit_width);
        }
        // The native backend looks calls up by value.
        process_ir.calls.sort_unstable_by_key(|call| call.value.0);
        // A debugger steps through a testbench as it is written.
        if !self.keep_calls {
            crate::ir::reduce_processes(&mut process_ir);
        }
        design.process_ir = process_ir;
        crate::ir::share_connected_signals(design);
        if !self.keep_calls {
            crate::ir::mark_known_locals(design);
        }
        crate::ir::companions::settle_procedural_companions(design);
    }
}

/// Finish the processes of `design`'s items in `process_ir`, each of the item
/// `items` names: point its writes of a resolved
/// signal at its contribution, start it from the neutral value, name it for
/// what it writes, and wake it on what it reads. Needs what resolution made
/// of the items' writes, so it runs after it.
pub(crate) fn finish_items(design: &Design, process_ir: &mut ProcessIr, items: &[usize]) {
    for (at, &index) in items.iter().enumerate() {
        let item = &design.procedural_items[index];
        // Out of the arena while it is rewritten, as it was while lowered.
        let empty = ProcessCfg {
            blocks: Vec::new(),
            locals: Vec::new(),
            inline_calls: Vec::new(),
            label: None,
            activation: ProcessActivation::Initialization,
            ..process_ir.processes[at]
        };
        let mut process = std::mem::replace(&mut process_ir.processes[at], empty);
        // Unlabeled, a hardware item is named for the first signal it
        // writes, as a combinational one always was.
        if process.label.is_none() {
            process.label = Some(match (item.writes.iter().chain(&item.registers)).next() {
                Some(signal) => format!(
                    "{}::<hardware:{}>",
                    item.path, design.signals[signal.0 as usize].path
                ),
                _ => format!("{}::<procedural:{}>", item.path, process.id.0),
            });
        }
        redirect_contributions(&mut process, &item.contributions, process_ir);
        start_neutral(&mut process, &item.neutral, design, process_ir);
        process.activation = ProcessActivation::Reactive {
            sensitivity: crate::ir::sensitivity::of_blocks(
                &process.blocks,
                process_ir,
                &design.meta_of,
            ),
        };
        process_ir.processes[at] = process;
    }
}

/// Register persistent state declared by one test root and connect each
/// flattened storage projection to the DUT port leaves elaboration produced.
#[allow(clippy::too_many_arguments)]
fn register_test_storages(
    items: &[&ImplItem],
    modules: &[Module],
    types: &DeclaredTypes<'_, '_>,
    hierarchy: &Hierarchy,
    root: crate::elab::InstanceId,
    root_path: &str,
    design: &Design,
    process_ir: &mut ProcessIr,
) {
    let resolved = types.resolved;
    let typed = types.typed;
    for item in items {
        let ImplItem::Let(declaration) = item else {
            continue;
        };
        let name = &declaration.name.text;
        let Some(layout) = design.source_layouts.get(&format!("{root_path}.{name}")) else {
            // Entity instance declarations deliberately have no testbench
            // storage layout and are represented by the hierarchy instead.
            continue;
        };
        let id = ProcessStorageId(process_ir.storages.len() as u32);
        // The initializer's type stands in for an unsized declaration, but a
        // kernel `integer` initializer (`0 - 5`) does not retype a declared
        // vector: a `signed<65>` stored as `integer` read its initializer at
        // 64 bits.
        let from_layout = process_type_from_layout(layout, types.functions);
        let ty = declaration
            .ty
            .as_ref()
            .filter(|ty| matches!(ty, ast::Type::Path(_) | ast::Type::Generic { .. }))
            .and_then(|ty| declared_source_type(ty, types))
            .filter(|ty| match ty {
                crate::types::Ty::Named(owner, _) => matches!(
                    resolved.kind_of(*owner),
                    Some(crate::resolve::DefKind::Struct | crate::resolve::DefKind::Enum)
                ),
                // std's `String` is the runtime string: fixed text
                // initializing it must not retype it as that text's
                // `[Char; N]`. An unconstrained `[Char]` alias still is.
                crate::types::Ty::Array { .. } => matches!(
                    &declaration.ty,
                    Some(ast::Type::Path(path))
                        if resolved.resolved(path.span).is_some()
                            && resolved.resolved(path.span) == resolved.lang("String")
                ),
                _ => false,
            })
            .or_else(|| {
                declaration
                    .value
                    .as_ref()
                    .and_then(|value| typed.expr_type(ast::expr_span(value)))
                    .filter(|ty| !matches!(ty, crate::types::Ty::Error))
                    .filter(|ty| {
                        !matches!(ty, crate::types::Ty::Integer)
                            || from_layout
                                .as_ref()
                                .is_none_or(|layout| matches!(layout, crate::types::Ty::Integer))
                    })
                    .cloned()
            })
            .or(from_layout);
        let holds = crate::ir::storage::codes_held(&design.logic_encodings);
        let layout = process_layout_with_type(layout, ty.as_ref(), &holds);
        process_ir.storages.push(ProcessStorage {
            id,
            owner: root,
            name: name.clone(),
            source: resolved.declared(declaration.name.span),
            span: declaration.span,
            ty,
            layout: Some(layout),
            initializer: None,
            bindings: testbench_bindings(
                name, modules, resolved, hierarchy, root, root_path, design,
            ),
        });
    }
}

/// Collect every direct DUT port leaf connected to one testbench storage
/// object. Fan-out deliberately retains several bindings with one projection.
pub(super) fn testbench_bindings(
    storage: &str,
    modules: &[Module],
    resolved: &Resolved,
    hierarchy: &Hierarchy,
    root: crate::elab::InstanceId,
    root_path: &str,
    design: &Design,
) -> Vec<ProcessStorageBinding> {
    let mut bindings = Vec::new();
    for &child_id in &hierarchy.instance(root).children {
        let child = hierarchy.instance(child_id);
        for connection in &child.connections {
            let Some(storage_prefix) = storage_projection(&connection.signal, storage) else {
                continue;
            };
            // A computed index (rendered `[<expr>]`) is no storage
            // projection: an input reads it as a value.
            if storage_prefix.contains("<expr>") {
                continue;
            }
            let port_path = format!("{root_path}.{}.{}", child.name, connection.port);
            // `.inp = ai[2..]`: port position `p` is the slice's `p`-th label
            // (#358). An open end is as far from the other as the port is
            // long. ponytail: it reads the array as ascending.
            let slice = slice_projection(storage_prefix).and_then(|(before, lo, hi)| {
                let range = design.source_layouts.get(&port_path)?.index_range()?;
                let own = crate::ir::lower_helpers::loop_range(range.left, range.right);
                let length = i64::try_from(own.len()).ok()?;
                let (lo, hi) = match (lo, hi) {
                    (Some(lo), Some(hi)) => (lo, hi),
                    (Some(lo), None) => (lo, lo + length - 1),
                    (None, Some(hi)) => (hi - length + 1, hi),
                    (None, None) => (0, length - 1),
                };
                let selected = crate::ir::lower_helpers::loop_range(lo, hi);
                (selected.len() == own.len()).then(|| {
                    let labels: std::collections::HashMap<i64, i64> =
                        own.into_iter().zip(selected).collect();
                    (before.to_string(), labels)
                })
            });
            if slice_projection(storage_prefix).is_some() && slice.is_none() {
                continue;
            }
            // Whole storage of the type a newtype port wraps (`.a = arr` on
            // `a: Vector<integer, 3>`): the `Into` puts it in field `0`, so
            // the port's `.0[i]` reads the storage's `[i]`.
            let wrapped = storage_prefix.is_empty()
                && design
                    .source_layouts
                    .get(&port_path)
                    .is_some_and(|port| port.newtype_field().is_some())
                && design
                    .source_layouts
                    .get(&format!("{root_path}.{storage}"))
                    .is_some_and(|own| own.newtype_field().is_none());
            for (index, signal) in design.signals.iter().enumerate() {
                let port_projection = if signal.path == port_path {
                    ""
                } else if let Some(suffix) = signal.path.strip_prefix(&port_path) {
                    if !suffix.starts_with('.') && !suffix.starts_with('[') {
                        continue;
                    }
                    suffix
                } else {
                    continue;
                };
                let Ok(index) = u32::try_from(index) else {
                    continue;
                };
                if is_representation_signal(design, index) {
                    continue;
                }
                let Some(direction) = port_direction(
                    modules,
                    resolved,
                    child.entity_id,
                    &connection.port,
                    port_projection,
                    &port_path,
                    design,
                ) else {
                    continue;
                };
                let projection = match &slice {
                    Some((before, labels)) => {
                        let Some((label, rest)) = port_projection
                            .strip_prefix('[')
                            .and_then(|inner| inner.split_once(']'))
                        else {
                            continue;
                        };
                        let Some(selected) =
                            label.parse().ok().and_then(|label: i64| labels.get(&label))
                        else {
                            continue;
                        };
                        format!("{before}[{selected}]{rest}")
                    }
                    None if wrapped => port_projection
                        .strip_prefix(".0")
                        .unwrap_or(port_projection)
                        .to_string(),
                    None => format!("{storage_prefix}{port_projection}"),
                };
                bindings.push(ProcessStorageBinding {
                    projection,
                    signal: SignalId(index),
                    direction,
                });
            }
        }
    }
    // Several outputs onto one projection read their shared, resolved net.
    let shared: Vec<(String, SignalId)> = bindings
        .iter()
        .filter(|binding| matches!(binding.direction, LayoutDirection::Out))
        .filter_map(|binding| {
            let net = design
                .testbench_nets
                .get(&format!("{root_path}.{storage}{}", binding.projection))?;
            Some((binding.projection.clone(), *net))
        })
        .collect();
    for (projection, net) in shared {
        bindings.retain(|binding| {
            binding.projection != projection || !matches!(binding.direction, LayoutDirection::Out)
        });
        bindings.push(ProcessStorageBinding {
            projection,
            signal: net,
            direction: LayoutDirection::Out,
        });
    }
    bindings.sort_by(|left, right| {
        left.projection
            .cmp(&right.projection)
            .then_with(|| left.signal.0.cmp(&right.signal.0))
    });
    bindings
        .dedup_by(|left, right| left.projection == right.projection && left.signal == right.signal);
    bindings
}

/// A storage projection ending in a slice (`[2..]`, `.v[1..2]`): what comes
/// before it, and its bounds, `None` where open.
fn slice_projection(projection: &str) -> Option<(&str, Option<i64>, Option<i64>)> {
    let inner = projection.strip_suffix(']')?;
    let open = inner.rfind('[')?;
    let (lo, hi) = inner[open + 1..].split_once("..")?;
    let bound = |text: &str| -> Option<Option<i64>> {
        if text.is_empty() {
            Some(None)
        } else {
            text.parse().ok().map(Some)
        }
    };
    Some((&projection[..open], bound(lo)?, bound(hi)?))
}

/// Suffix of a connected source path relative to a storage root.
fn storage_projection<'a>(connected: &'a str, storage: &str) -> Option<&'a str> {
    if connected == storage {
        return Some("");
    }
    connected
        .strip_prefix(storage)
        .filter(|suffix| suffix.starts_with('.') || suffix.starts_with('['))
}

/// Direction of one flattened child port leaf.
fn port_direction(
    modules: &[Module],
    resolved: &Resolved,
    entity: crate::resolve::DefId,
    port: &str,
    projection: &str,
    port_path: &str,
    design: &Design,
) -> Option<LayoutDirection> {
    let declaration = modules
        .iter()
        .flat_map(|module| &module.items)
        .find_map(|item| {
            let ast::Item::Entity(declaration) = item else {
                return None;
            };
            (resolved.declared(declaration.name.span) == Some(entity)).then_some(declaration)
        })?;
    let port = declaration
        .ports
        .iter()
        .find(|candidate| candidate.name.text == port)?;
    if let Some(direction) = port.dir {
        return Some(lower_direction(direction));
    }
    let layout = design.source_layouts.get(port_path)?;
    layout_direction(layout, projection)
}

/// Follow a flattened field/index suffix through a source layout to the view
/// field that supplies its direction.
fn layout_direction(layout: &crate::ir::SourceLayout, projection: &str) -> Option<LayoutDirection> {
    match &layout.kind {
        LayoutKind::Struct { fields, .. } => {
            let field_path = projection.strip_prefix('.')?;
            let boundary = field_path.find(['.', '[']).unwrap_or(field_path.len());
            let (name, rest) = field_path.split_at(boundary);
            let field = fields.iter().find(|field| field.name == name)?;
            field
                .direction
                .clone()
                .or_else(|| layout_direction(&field.layout, rest))
        }
        LayoutKind::Array { element, .. } => {
            let rest = projection.strip_prefix('[')?.split_once(']')?.1;
            layout_direction(element, rest)
        }
        LayoutKind::Scalar { .. } | LayoutKind::Packed { .. } | LayoutKind::Opaque { .. } => None,
    }
}

/// Convert source port direction into the frontend-independent IR spelling.
fn lower_direction(direction: ast::Direction) -> LayoutDirection {
    match direction {
        ast::Direction::In => LayoutDirection::In,
        ast::Direction::Out => LayoutDirection::Out,
        ast::Direction::Inout => LayoutDirection::InOut,
    }
}

/// Whether a signal is an internal metavalue representation leaf rather than
/// source-visible storage.
fn is_representation_signal(design: &Design, id: u32) -> bool {
    design.meta_of.values().any(|companion| *companion == id)
        || design.metavalue_temps.contains(&id)
        || design.is_contribution(id)
}

/// Point `process`'s writes of a resolved signal at its contribution to it:
/// `(signal, contribution)` in `contributions`. Its reads still see the
/// resolved signal.
fn redirect_contributions(
    process: &mut ProcessCfg,
    contributions: &[(SignalId, SignalId)],
    ir: &mut ProcessIr,
) {
    if contributions.is_empty() {
        return;
    }
    /// The place `place` with its signals redirected, if any is.
    fn redirected(
        place: ProcessValueId,
        contributions: &[(SignalId, SignalId)],
        ir: &mut ProcessIr,
    ) -> Option<ProcessValueId> {
        let value = ir.values.get(place.0 as usize)?.clone();
        let kind = match value.kind {
            ProcessValueKind::Signal { signals, state } => {
                let to = |signal: &SignalId| {
                    (contributions.iter()).find_map(|(from, to)| (from == signal).then_some(*to))
                };
                if !signals.iter().any(|signal| to(signal).is_some()) {
                    return None;
                }
                let signals = (signals.iter())
                    .map(|signal| to(signal).unwrap_or(*signal))
                    .collect();
                ProcessValueKind::Signal { signals, state }
            }
            ProcessValueKind::Index { base, index } => ProcessValueKind::Index {
                base: redirected(base, contributions, ir)?,
                index,
            },
            ProcessValueKind::Field { base, field } => ProcessValueKind::Field {
                base: redirected(base, contributions, ir)?,
                field,
            },
            ProcessValueKind::PackedSlice { base, left, right } => ProcessValueKind::PackedSlice {
                base: redirected(base, contributions, ir)?,
                left,
                right,
            },
            ProcessValueKind::Concat(parts) => {
                let moved = (parts.iter())
                    .map(|part| redirected(*part, contributions, ir))
                    .collect::<Vec<_>>();
                if moved.iter().all(Option::is_none) {
                    return None;
                }
                ProcessValueKind::Concat(
                    (parts.iter().zip(moved))
                        .map(|(part, moved)| moved.unwrap_or(*part))
                        .collect(),
                )
            }
            _ => return None,
        };
        let layout = ir.value_layouts.get(place.0 as usize).cloned().flatten();
        let id = ProcessValueId(ir.values.len() as u32);
        ir.value_layouts.resize(id.0 as usize, None);
        ir.value_layouts.push(layout);
        ir.values.push(ProcessValue { kind, ..value });
        Some(id)
    }
    for block in &mut process.blocks {
        for instruction in &mut block.instructions {
            let (ProcessInstruction::Assign { target, .. }
            | ProcessInstruction::Schedule { target, .. }) = instruction
            else {
                continue;
            };
            if let Some(place) = redirected(*target, contributions, ir) {
                *target = place;
            }
        }
    }
}

/// Add a value of `kind` to `ir`, laid out as `layout` where it has one.
fn push_laid_out(
    ir: &mut ProcessIr,
    span: crate::diag::Span,
    kind: ProcessValueKind,
    (ty, layout, bit_width): (Option<crate::types::Ty>, Option<&SourceLayout>, Option<u32>),
) -> ProcessValueId {
    let id = ProcessValueId(ir.values.len() as u32);
    ir.value_layouts.resize(ir.values.len(), None);
    ir.value_layouts.push(layout.cloned());
    ir.values.push(ProcessValue {
        span,
        ty,
        bit_width,
        kind,
    });
    id
}

/// The vectors, arrays of codes and single ones in `place`, a value of `layout`, that hold
/// the bits `part` of it as it is stored: all of one, or a slice for each run
/// of its elements; in an array of vectors or structs, those of each element.
/// Each is a place of its own in `ir`, as a write of it there would name it.
fn places_holding(
    place: ProcessValueId,
    layout: &SourceLayout,
    part: &[(u32, u32)],
    holds_codes: &dyn Fn(&str) -> bool,
    ir: &mut ProcessIr,
) -> Option<Vec<ProcessValueId>> {
    // The bits of `part` among the `bits` from `low` on, counted from there.
    let within = |low: u32, bits: u32| -> Vec<(u32, u32)> {
        (part.iter())
            .filter(|&&(high, from)| from < low + bits && low <= high)
            .map(|&(high, from)| (high.min(low + bits - 1) - low, from.max(low) - low))
            .collect()
    };
    let span = ir.values[place.0 as usize].span;
    let mut places = Vec::new();
    match &layout.kind {
        LayoutKind::Packed {
            width,
            field,
            range: Some(range),
            element: Some(element),
            ..
        } => {
            for position in 0..width / field {
                let part = within(position * field, *field);
                if part.is_empty() {
                    continue;
                }
                let label = range.label_of_bit(position) as u64;
                let number = ProcessValueKind::Number(ProcessNumber::Integer(vec![label]));
                let shape = (Some(crate::types::Ty::Integer), None, Some(64));
                let index = push_laid_out(ir, span, number, shape);
                let kind = ProcessValueKind::Index { base: place, index };
                let shape = (
                    codes_type(element),
                    Some(&**element),
                    element.packed_width(),
                );
                let item = push_laid_out(ir, span, kind, shape);
                places.extend(places_holding(item, element, &part, holds_codes, ir)?);
            }
        }
        LayoutKind::Struct { fields, .. } => {
            let mut low = 0;
            for field in fields {
                let leaves = crate::ir::storage::stored_leaves(&field.layout, holds_codes)?;
                let bits = leaves.iter().map(|leaf| leaf.bits()).sum();
                let part = within(low, bits);
                low += bits;
                if part.is_empty() {
                    continue;
                }
                let kind = ProcessValueKind::Field {
                    base: place,
                    field: field.name.clone(),
                };
                let layout = &field.layout;
                let shape = (codes_type(layout), Some(layout), layout.packed_width());
                let item = push_laid_out(ir, span, kind, shape);
                places.extend(places_holding(item, layout, &part, holds_codes, ir)?);
            }
        }
        LayoutKind::Packed {
            width,
            field,
            range,
            element: None,
            ..
        } => {
            // Its codes beyond the value plane go with the elements.
            let mut part = within(0, *width);
            part.sort_unstable();
            if matches!(part.as_slice(), [(high, 0)] if high + 1 == *width) {
                return Some(vec![place]);
            }
            let range = (*range)?;
            for (high, low) in part {
                let (high, low) = (high / field, low / field);
                let (left, right) = (range.label_of_bit(high), range.label_of_bit(low));
                let kind = ProcessValueKind::PackedSlice {
                    base: place,
                    left,
                    right,
                };
                let layout = packed_slice_layout(layout, left, right, span)?;
                let width = Some((high - low + 1) * field);
                let shape = (codes_type(&layout), Some(&layout), width);
                places.push(push_laid_out(ir, span, kind, shape));
            }
        }
        LayoutKind::Scalar { .. } => places.push(place),
        _ => return None,
    }
    Some(places)
}

/// The type of a vector, an array of codes or a single one of `layout`, from the layout
/// alone. An array of vectors or a struct needs none to be a place.
fn codes_type(layout: &SourceLayout) -> Option<crate::types::Ty> {
    if let LayoutKind::Scalar { owner, .. } = &layout.kind {
        return owner.map(crate::types::Ty::named);
    }
    let LayoutKind::Packed {
        width,
        field,
        owner,
        element_owner: Some(element),
        element: None,
        ..
    } = &layout.kind
    else {
        return None;
    };
    Some(crate::types::Ty::Array {
        elem: Box::new(crate::types::Ty::named(*element)),
        len: width / field,
        family: *owner,
        low: 0,
    })
}

/// Start every activation of `process` by writing its neutral code to the
/// elements in `neutral`: what it does not write of them then contributes
/// nothing, where others drive them too. The neutral value is a
/// literal of the signal's own type, an element's character for a vector.
fn start_neutral(
    process: &mut ProcessCfg,
    neutral: &[crate::ir::NeutralStart],
    design: &Design,
    ir: &mut ProcessIr,
) {
    let mut writes = Vec::new();
    // What every activation writes whole before it can branch has nothing
    // left unwritten.
    let whole = |signal: SignalId, ir: &ProcessIr| {
        (process.blocks.get(process.entry.0 as usize))
            .into_iter()
            .flat_map(|block| &block.instructions)
            .any(|instruction| match instruction {
                ProcessInstruction::Assign { target, .. } => matches!(
                    ir.values.get(target.0 as usize).map(|value| &value.kind),
                    Some(ProcessValueKind::Signal { signals, .. }) if signals.as_slice() == [signal]
                ),
                _ => false,
            })
    };
    for start in neutral {
        let (signal, code) = (start.signal, start.code);
        if whole(signal, ir) {
            continue;
        }
        // The place the process writes the whole signal as, typed.
        let Some(place) = (process.blocks.iter())
            .flat_map(|block| &block.instructions)
            .filter_map(|instruction| match instruction {
                ProcessInstruction::Assign { target, .. }
                | ProcessInstruction::Schedule { target, .. } => Some(*target),
                _ => None,
            })
            .find_map(|target| whole_signal_place(target, signal, ir))
        else {
            continue;
        };
        let layout = ir.value_layouts.get(place.0 as usize).cloned().flatten();
        let width = design.signal_width(signal);
        // A vector of codes is the code's symbol, once an element.
        let symbols = |layout: &SourceLayout, width: Option<u32>| {
            let LayoutKind::Packed {
                element_enum: Some(element),
                field,
                ..
            } = &layout.kind
            else {
                return None;
            };
            let symbol = design.enum_syms.get(element)?.get(&code)?;
            let mut characters = symbol.trim_matches('\'').chars();
            let (Some(character), None) = (characters.next(), characters.next()) else {
                return None;
            };
            // One character an element, `field` bits each.
            let elements = width?.checked_div(*field)?;
            Some(ProcessValueKind::String(
                std::iter::repeat_n(character, elements as usize).collect(),
            ))
        };
        let value = ir.values[place.0 as usize].clone();
        // Vectors and arrays of codes, those that hold what it releases.
        if let Some(
            layout @ SourceLayout {
                kind: LayoutKind::Packed { .. },
                ..
            },
        ) = &layout
        {
            let part = match (start.part.as_slice(), width) {
                ([], Some(width)) => vec![(width - 1, 0)],
                (part, _) => part.to_vec(),
            };
            let holds_codes = crate::ir::storage::codes_held(&design.logic_encodings);
            let places = places_holding(place, layout, &part, &holds_codes, ir);
            for target in places.unwrap_or_default() {
                let ProcessValue { ty, bit_width, .. } = ir.values[target.0 as usize].clone();
                let layout = ir.value_layouts[target.0 as usize].clone();
                let kind = layout.as_ref().and_then(|layout| match &layout.kind {
                    LayoutKind::Scalar { .. } => {
                        Some(ProcessValueKind::Number(ProcessNumber::Integer(vec![code])))
                    }
                    _ => symbols(layout, bit_width),
                });
                let Some(kind) = kind else {
                    continue;
                };
                let shape = (ty, layout.as_ref(), bit_width);
                let released = push_laid_out(ir, value.span, kind, shape);
                writes.push(ProcessInstruction::Assign {
                    semantics: ProcessAssignment::StagedSignal,
                    driver_context: None,
                    target,
                    value: released,
                    span: value.span,
                });
            }
            continue;
        }
        let kind = match layout.as_ref().map(|layout| (layout, &layout.kind)) {
            // An array of such vectors, each of them.
            Some((
                _,
                LayoutKind::Array {
                    range: Some(range),
                    element,
                },
            )) if matches!(element.kind, LayoutKind::Packed { .. }) => {
                let (Some(count), Some(crate::types::Ty::Array { elem, .. })) =
                    (range.len(), value.ty.as_ref())
                else {
                    continue;
                };
                let Some(each) = symbols(element, element.packed_width()) else {
                    continue;
                };
                let first = ir.values.len() as u32;
                for _ in 0..count {
                    ir.value_layouts.resize(ir.values.len(), None);
                    ir.value_layouts.push(Some((**element).clone()));
                    ir.values.push(ProcessValue {
                        kind: each.clone(),
                        ty: Some((**elem).clone()),
                        bit_width: element.packed_width(),
                        ..value.clone()
                    });
                }
                ProcessValueKind::Array(
                    (first..ir.values.len() as u32)
                        .map(ProcessValueId)
                        .collect(),
                )
            }
            _ => ProcessValueKind::Number(ProcessNumber::Integer(vec![code])),
        };
        let id = ProcessValueId(ir.values.len() as u32);
        ir.value_layouts.resize(id.0 as usize, None);
        ir.value_layouts.push(layout);
        ir.values.push(ProcessValue { kind, ..value });
        writes.push(ProcessInstruction::Assign {
            semantics: ProcessAssignment::StagedSignal,
            driver_context: None,
            target: place,
            value: id,
            span: value.span,
        });
    }
    if writes.is_empty() {
        return;
    }
    let Some(entry) = process.blocks.get_mut(process.entry.0 as usize) else {
        return;
    };
    writes.append(&mut entry.instructions);
    entry.instructions = writes;
}

/// A write through a runtime index into an array whose elements are signals
/// apart (`m[i] = r`, each row of `m` a signal of its own), which has no
/// place to stage into: one write of each element, taken where the index
/// names it. The index is checked against the array's labels, as it is in
/// a place.
fn split_group_index_writes(process: &mut ProcessCfg, context: &mut LoweringContext<'_>) {
    let mut block = 0;
    while block < process.blocks.len() {
        let found = (process.blocks[block].instructions.iter()).position(|instruction| {
            matches!(instruction, ProcessInstruction::Assign { target, .. }
                if group_index_write(*target, context).is_some())
        });
        let Some(at) = found else {
            block += 1;
            continue;
        };
        let ProcessInstruction::Assign {
            semantics,
            driver_context,
            target,
            value,
            span,
        } = process.blocks[block].instructions[at].clone()
        else {
            return;
        };
        let Some((index, range, elements)) = group_index_write(target, context) else {
            return;
        };
        let target_type = context.process_ir.values[target.0 as usize].ty.clone();
        let rest = process.blocks[block].instructions.split_off(at + 1);
        process.blocks[block].instructions.truncate(at);
        let after = ProcessBlockId(process.blocks.len() as u32);
        let terminator = std::mem::replace(
            &mut process.blocks[block].terminator,
            ProcessTerminator::Goto(after),
        );
        process.blocks.push(ProcessBlock {
            id: after,
            instructions: rest,
            terminator,
        });
        let checked = checked_process_index(index, span, range, false, context);
        let mut from = block;
        let mut label = range.left;
        let count = elements.len();
        for (position, leaves) in elements.into_iter().enumerate() {
            let width = (leaves.iter())
                .map(|leaf| context.design.signal_width(*leaf))
                .sum::<Option<u32>>();
            let place = push_value(
                span,
                target_type.clone(),
                width,
                ProcessValueKind::Signal {
                    signals: leaves,
                    state: ProcessSignalState::Current,
                },
                context,
            );
            let at_label = push_value(
                span,
                Some(crate::types::Ty::Integer),
                Some(64),
                ProcessValueKind::Number(ProcessNumber::Integer(vec![label as u64])),
                context,
            );
            let hit = push_value(
                span,
                None,
                Some(1),
                ProcessValueKind::Binary {
                    operation: ProcessBinaryOp::Eq,
                    left: checked,
                    right: at_label,
                },
                context,
            );
            let write = ProcessBlockId(process.blocks.len() as u32);
            process.blocks.push(ProcessBlock {
                id: write,
                instructions: vec![ProcessInstruction::Assign {
                    semantics,
                    driver_context,
                    target: place,
                    value,
                    span,
                }],
                terminator: ProcessTerminator::Goto(after),
            });
            let next = match position + 1 == count {
                true => after,
                false => {
                    let next = ProcessBlockId(process.blocks.len() as u32);
                    process.blocks.push(ProcessBlock {
                        id: next,
                        instructions: Vec::new(),
                        terminator: ProcessTerminator::Goto(after),
                    });
                    next
                }
            };
            process.blocks[from].terminator = ProcessTerminator::Branch {
                condition: hit,
                then_block: write,
                else_block: next,
            };
            from = next.0 as usize;
            label = match range.ascending() {
                true => label + 1,
                false => label - 1,
            };
        }
        block = after.0 as usize;
    }
}

/// A runtime index into an array of signals apart, where `target` is one:
/// the index, the array's labels, and each element's signals, first label
/// first.
fn group_index_write(
    target: ProcessValueId,
    context: &LoweringContext<'_>,
) -> Option<(ProcessValueId, crate::ir::LayoutRange, Vec<Vec<SignalId>>)> {
    let ProcessValueKind::Index { base, index } =
        &context.process_ir.values.get(target.0 as usize)?.kind
    else {
        return None;
    };
    if arena_constant_integer(*index, &context.process_ir.values).is_some() {
        return None;
    }
    let ProcessValueKind::Signal {
        signals,
        state: ProcessSignalState::Current,
    } = &context.process_ir.values.get(base.0 as usize)?.kind
    else {
        return None;
    };
    if signals.len() < 2 {
        return None;
    }
    let layout = process_value_source_layout(*base, context.process_ir)
        .cloned()
        .or_else(|| signal_group_layout(*base, context))?;
    let LayoutKind::Array {
        range: Some(range), ..
    } = layout.kind
    else {
        return None;
    };
    let count = usize::try_from(range.len()?).ok()?;
    if count == 0 || signals.len() % count != 0 {
        return None;
    }
    let elements = signals
        .chunks(signals.len() / count)
        .map(<[_]>::to_vec)
        .collect();
    Some((*index, range, elements))
}

/// The layout declared for the signals `value` reads together, an array of
/// rows or a struct: at the longest path every leaf's starts with, where it
/// is as wide as they are.
fn signal_group_layout(
    value: ProcessValueId,
    context: &LoweringContext<'_>,
) -> Option<SourceLayout> {
    let value = context.process_ir.values.get(value.0 as usize)?;
    let ProcessValueKind::Signal { signals, .. } = &value.kind else {
        return None;
    };
    let leaves = (signals.iter())
        .map(|signal| context.design.signals.get(signal.0 as usize))
        .collect::<Option<Vec<_>>>()?;
    let width = leaves.iter().map(|leaf| leaf.width).sum::<u32>();
    let first = leaves.first()?.path.as_str();
    let declared = (first
        .match_indices(['.', '['])
        .map(|(at, _)| &first[..at])
        .rev())
    .find(|prefix| {
        leaves.iter().all(|leaf| {
            leaf.path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with(['.', '[']))
        })
    })?;
    let layout = context.design.source_layouts.get(declared)?;
    (layout.packed_width() == Some(width)).then(|| layout.clone())
}

/// The type the signals `target` names were declared with, by the path
/// `source` spells, noted on the value too.
fn declared_signal_type(
    source: &ast::Expr,
    target: ProcessValueId,
    context: &mut LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    let value = &context.process_ir.values[target.0 as usize];
    if value.ty.is_some() || !matches!(value.kind, ProcessValueKind::Signal { .. }) {
        return None;
    }
    let path = crate::syntax::pretty::expr_string(source);
    let path = format!("{}.{path}", context.root_path);
    let layout = context.design.source_layouts.get(&path)?.clone();
    let ty = process_type_from_layout(&layout, context.functions)?;
    context.process_ir.values[target.0 as usize].ty = Some(ty.clone());
    context.process_ir.value_layouts[target.0 as usize] = Some(layout);
    Some(ty)
}

/// `value`, an element or field of a signal's current value, as it was in
/// the signal's old value: the same projection of it.
fn projected_old(
    value: ProcessValueId,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    fn old(value: ProcessValueId, ir: &mut ProcessIr) -> Option<ProcessValueId> {
        let entry = ir.values.get(value.0 as usize)?.clone();
        let kind = match entry.kind {
            ProcessValueKind::Signal {
                signals,
                state: ProcessSignalState::Current,
            } => ProcessValueKind::Signal {
                signals,
                state: ProcessSignalState::Old,
            },
            ProcessValueKind::Index { base, index } => ProcessValueKind::Index {
                base: old(base, ir)?,
                index,
            },
            ProcessValueKind::Field { base, field } => ProcessValueKind::Field {
                base: old(base, ir)?,
                field,
            },
            ProcessValueKind::PackedSlice { base, left, right } => ProcessValueKind::PackedSlice {
                base: old(base, ir)?,
                left,
                right,
            },
            _ => return None,
        };
        let layout = ir.value_layouts.get(value.0 as usize).cloned().flatten();
        let id = ProcessValueId(ir.values.len() as u32);
        ir.value_layouts.resize(id.0 as usize, None);
        ir.value_layouts.push(layout);
        ir.values.push(ProcessValue { kind, ..entry });
        Some(id)
    }
    let projected = matches!(
        context.process_ir.values.get(value.0 as usize)?.kind,
        ProcessValueKind::Index { .. }
            | ProcessValueKind::Field { .. }
            | ProcessValueKind::PackedSlice { .. }
    );
    projected.then(|| old(value, context.process_ir)).flatten()
}

/// The root of the place `place` where it is the whole of `signal`.
fn whole_signal_place(
    place: ProcessValueId,
    signal: SignalId,
    ir: &ProcessIr,
) -> Option<ProcessValueId> {
    match &ir.values.get(place.0 as usize)?.kind {
        ProcessValueKind::Signal { signals, .. } => {
            (signals.as_slice() == [signal]).then_some(place)
        }
        ProcessValueKind::Index { base, .. }
        | ProcessValueKind::Field { base, .. }
        | ProcessValueKind::PackedSlice { base, .. } => whole_signal_place(*base, signal, ir),
        _ => None,
    }
}

/// How a test process is activated: a canonical clock process becomes
/// reactive on the signal it toggles, everything else starts at time zero.
fn process_activation(
    statements: &[Stmt],
    root_path: &str,
    design: &Design,
    resolved: &Resolved,
    owner: crate::elab::InstanceId,
    process_ir: &ProcessIr,
) -> ProcessActivation {
    if !crate::testbench::is_clock_process(statements) {
        return ProcessActivation::TimeZero;
    }
    let Stmt::Assign { target, .. } = &statements[0] else {
        unreachable!("is_clock_process accepted a non-assignment")
    };
    if let Some(storage) = assignment_base(target)
        .and_then(|path| resolved.resolved(path.span))
        .and_then(|definition| {
            process_ir
                .storages
                .iter()
                .find(|storage| storage.owner == owner && storage.source == Some(definition))
                .map(|storage| storage.id)
        })
    {
        return ProcessActivation::Reactive {
            sensitivity: vec![ProcessSensitivity::Storage(storage)],
        };
    }
    let target = crate::syntax::pretty::expr_string(target);
    let qualified = format!("{root_path}.{target}");
    let sensitivity = design
        .signals
        .iter()
        .position(|signal| signal.path == qualified || signal.path == target)
        .and_then(|index| u32::try_from(index).ok())
        .map(crate::ir::SignalId)
        .map(ProcessSensitivity::Signal)
        .into_iter()
        .collect();
    ProcessActivation::Reactive { sensitivity }
}

/// Lower one process body into a control-flow graph, returning the finished
/// [`ProcessCfg`].
fn lower_process(
    id: ProcessId,
    owner: crate::elab::InstanceId,
    label: Option<String>,
    span: crate::diag::Span,
    activation: ProcessActivation,
    statements: &[Stmt],
    context: &mut LoweringContext<'_>,
) -> ProcessCfg {
    let mut process = ProcessCfg {
        id,
        root: owner,
        owner,
        label,
        span,
        activation,
        region: ProcessRegion::Procedural,
        entry: ProcessBlockId(0),
        inline_calls: Vec::new(),
        locals: Vec::new(),
        blocks: vec![ProcessBlock::empty(ProcessBlockId(0))],
    };
    lower_statements(statements, context, &mut process, ProcessBlockId(0));
    cfg_calls::lower_value_calls(&mut process, context);
    process
}

/// Lower the legacy implicit test process without moving a
/// declaration initializer across an earlier bare statement. Explicit
/// `process` blocks never use this path; their impl-level state is initialized
/// before independently scheduled processes start.
fn lower_legacy_process(
    id: ProcessId,
    owner: crate::elab::InstanceId,
    label: Option<String>,
    span: crate::diag::Span,
    activation: ProcessActivation,
    items: &[&ImplItem],
    context: &mut LoweringContext<'_>,
) -> ProcessCfg {
    let mut process = ProcessCfg {
        id,
        root: owner,
        owner,
        label,
        span,
        activation,
        region: ProcessRegion::Procedural,
        entry: ProcessBlockId(0),
        inline_calls: Vec::new(),
        locals: Vec::new(),
        blocks: vec![ProcessBlock::empty(ProcessBlockId(0))],
    };
    let entity = context.hierarchy.instance(owner).entity_id;
    let all_items =
        crate::testbench::implementation_items(context.modules, context.resolved, entity);
    let instance_arrays: std::collections::HashSet<String> = all_items
        .iter()
        .filter_map(|item| match item {
            ImplItem::Let(declaration)
                if matches!(declaration.ty, Some(ast::Type::Indexed { .. }))
                    && declaration_is_entity(declaration, context.resolved) =>
            {
                Some(declaration.name.text.clone())
            }
            _ => None,
        })
        .collect();
    let mut current = Some(ProcessBlockId(0));
    for item in items {
        let Some(block) = current else { break };
        current = match item {
            ImplItem::Stmt(statement) if !instance_arrays.is_empty() => {
                let mut block = Some(block);
                for statement in instance_array_statements(statement, &instance_arrays) {
                    let Some(at) = block else { break };
                    block = lower_statement(&statement, context, &mut process, at);
                }
                block
            }
            ImplItem::Stmt(statement) => lower_statement(statement, context, &mut process, block),
            ImplItem::Let(declaration) if declaration_is_entity(declaration, context.resolved) => {
                Some(settle_after_instance(declaration.span, &mut process, block))
            }
            ImplItem::Let(declaration) => {
                lower_ordered_storage_initializer(declaration, context, &mut process, block)
            }
            _ => Some(block),
        };
    }
    cfg_calls::lower_value_calls(&mut process, context);
    process
}

/// A testbench's instance arrays (`let stage: Cell[N];`) are hardware, so a
/// `for` over constant bounds that touches one is a generate loop: unrolled,
/// each slot named by its index. Building a slot (`stage[i] = Cell { .din =
/// x }`, or `= { .. }`) writes the ports it names (#290).
fn instance_array_statements(
    statement: &Stmt,
    arrays: &std::collections::HashSet<String>,
) -> Vec<Stmt> {
    let touches = |statement: &Stmt| {
        let text = crate::syntax::pretty::print_stmts(std::slice::from_ref(statement));
        arrays.iter().any(|name| text.contains(&format!("{name}[")))
    };
    match statement {
        Stmt::For {
            var,
            range: ast::Expr::Range { lo, hi, .. },
            body,
            ..
        } if touches(statement) => {
            let (Some(left), Some(right)) = (literal_i64(lo), literal_i64(hi)) else {
                return vec![statement.clone()];
            };
            crate::ir::lower_helpers::loop_range(left, right)
                .into_iter()
                .flat_map(|index| {
                    body.stmts.iter().map(move |inner| {
                        crate::ir::lower_helpers::subst_stmt(inner, &var.text, index)
                    })
                })
                .flat_map(|inner| instance_array_statements(&inner, arrays))
                .collect()
        }
        Stmt::Assign {
            target,
            value: ast::Expr::Construct { ty: None, args, .. },
            span,
            ..
        } if expr_path_root(target).is_some_and(|root| arrays.contains(&root)) => args
            .iter()
            .filter_map(|argument| {
                Some(Stmt::Assign {
                    label: None,
                    target: ast::Expr::Field {
                        base: Box::new(target.clone()),
                        field: argument.field.clone()?,
                        span: *span,
                    },
                    value: argument.value.clone()?,
                    after: None,
                    span: *span,
                })
            })
            .collect(),
        // `stage[i] = {}` lexes as an empty concatenation: nothing to wire.
        Stmt::Assign {
            target,
            value: ast::Expr::Concat { parts, .. },
            ..
        } if parts.is_empty()
            && expr_path_root(target).is_some_and(|root| arrays.contains(&root)) =>
        {
            Vec::new()
        }
        _ => vec![statement.clone()],
    }
}

/// The name an access path starts from: `stage` of `stage[1].din`.
fn expr_path_root(expression: &ast::Expr) -> Option<String> {
    match expression {
        ast::Expr::Path(path) if path.segments.len() == 1 => Some(path.segments[0].text.clone()),
        ast::Expr::Field { base, .. } | ast::Expr::Index { base, .. } => expr_path_root(base),
        _ => None,
    }
}

/// Resolve the declaration's annotated type through generic/index wrappers.
fn declaration_type_definition(
    ty: &ast::Type,
    resolved: &Resolved,
) -> Option<crate::resolve::DefId> {
    match ty {
        ast::Type::Path(path) => resolved.resolved(path.span),
        ast::Type::Generic { base, .. } | ast::Type::Indexed { base, .. } => {
            declaration_type_definition(base, resolved)
        }
        ast::Type::View { target, .. } => declaration_type_definition(target, resolved),
        ast::Type::Tuple { .. } => None,
    }
}

fn declaration_is_entity(declaration: &ast::LetDecl, resolved: &Resolved) -> bool {
    declaration
        .ty
        .as_ref()
        .and_then(|ty| declaration_type_definition(ty, resolved))
        .is_some_and(|definition| resolved.entity_id(definition).is_some())
}

fn process_connection_is_place(expression: &ast::Expr) -> bool {
    match expression {
        ast::Expr::Path(_) => true,
        // A slice or computed index (`x[3..0]`, `x[i]`) is a value, read at
        // the connection as `x[3..0] + 0` is: bound as storage, it did not
        // lower.
        ast::Expr::Index { index, .. } if !matches!(index.as_ref(), ast::Expr::Int { .. }) => false,
        ast::Expr::Field { base, .. } | ast::Expr::Index { base, .. } => {
            process_connection_is_place(base)
        }
        _ => false,
    }
}

/// Building an instance wires it, by processes of their own: what a statement
/// after it reads has settled.
fn settle_after_instance(
    span: crate::diag::Span,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> ProcessBlockId {
    let resume = process.push_block();
    process.blocks[block.0 as usize].terminator = ProcessTerminator::Suspend {
        operation: ProcessSuspendOp::Settle,
        arguments: Vec::new(),
        resume,
        span,
    };
    resume
}

fn lower_ordered_storage_initializer(
    declaration: &ast::LetDecl,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let definition = context.resolved.declared(declaration.name.span)?;
    let (storage, ty, drives_design) = context
        .process_ir
        .storages
        .iter()
        .find(|storage| storage.owner == process.owner && storage.source == Some(definition))
        .map(|storage| {
            (
                storage.id,
                storage.ty.clone(),
                storage.bindings.iter().any(|binding| {
                    matches!(
                        binding.direction,
                        LayoutDirection::In | LayoutDirection::InOut
                    )
                }),
            )
        })?;
    let initializer = declaration.value.as_ref()?;
    let target_kind = ProcessValueKind::Storage(storage);
    let target_width = source_value_width(&target_kind, ty.as_ref(), process, context);
    let target = push_value(
        declaration.name.span,
        ty.clone(),
        target_width,
        target_kind,
        context,
    );
    // A `String` or `Vec` is a runtime handle: fixed text or an array literal
    // initializing it becomes one, as a local's does (alloc proposal, #953).
    let vector = matches!(ty.as_ref(),
        Some(crate::types::Ty::Array { elem, len: 0, family: None, .. })
            if !matches!(elem.as_ref(), crate::types::Ty::Char));
    let value = if vector || declares_string(declaration, context) {
        runtime_initializer(initializer, ty.as_ref(), process, context, block)
    } else {
        value_ref_with_type(initializer, process, context, ty.as_ref())
    };
    if matches!(process.activation, ProcessActivation::Initialization) {
        context.process_ir.storages[storage.0 as usize].initializer = Some(value);
    }
    // A literal empty string has no elements to write. Retain its source/type
    // metadata for formatting and equality without turning it into a packed
    // assignment or an invalid zero runtime-string handle. Runtime reads have
    // a real handle and must still execute, even when the loaded file is empty.
    if matches!(
        ty.as_ref(),
        Some(crate::types::Ty::Array { elem, len: 0, family: None, .. })
            if matches!(elem.as_ref(), crate::types::Ty::Char)
    ) && matches!(
        &context.process_ir.values[value.0 as usize].kind,
        ProcessValueKind::String(text) if text.is_empty()
    ) {
        return Some(block);
    }
    process.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Assign {
            semantics: ProcessAssignment::ImmediateStorage,
            driver_context: None,
            target,
            value,
            span: declaration.span,
        });
    if !drives_design || matches!(process.activation, ProcessActivation::Initialization) {
        return Some(block);
    }
    let resume = process.push_block();
    process.blocks[block.0 as usize].terminator = ProcessTerminator::Suspend {
        operation: ProcessSuspendOp::Settle,
        arguments: Vec::new(),
        resume,
        span: declaration.span,
    };
    Some(resume)
}

/// Returns the still-open tail block. `None` means control terminated and
/// following statements in the source block are unreachable.
fn lower_statements(
    statements: &[Stmt],
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    entry: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let first_local = process.locals.len();
    let mut current = Some(entry);
    for (index, statement) in statements.iter().enumerate() {
        let Some(block) = current else { break };
        current = lower_statement(statement, context, process, block);
        if let Stmt::Let(declaration) = statement {
            bind_constant_let(declaration, &statements[index + 1..], context, process);
        }
    }
    // The source extent, over the statements in the file most of them are
    // in: a pass may add some in a generated file of its own (a testbench
    // method call's strobes and their drops).
    let spans: Vec<crate::diag::Span> = statements.iter().map(ast::stmt_span).collect();
    let file = spans
        .iter()
        .map(|span| span.file)
        .max_by_key(|file| spans.iter().filter(|span| span.file == *file).count());
    let extent = file.and_then(|file| {
        spans
            .iter()
            .filter(|span| span.file == file)
            .copied()
            .reduce(crate::diag::Span::to)
    });
    if let Some(extent) = extent {
        for local in &mut process.locals[first_local..] {
            // Nested blocks record their smaller extent before returning.
            if local.source.is_some() && local.scope.is_none() {
                local.scope = Some(extent);
            }
        }
    }
    current
}

/// Lower one statement into `block`, returning the block that execution
/// continues in -- the same one for straight-line statements, a new join
/// block for anything that branches or suspends.
/// One statement, its shared calls (#917) its own: a statement of a
/// function inlined mid-expression leaves the enclosing ones as they were.
fn lower_statement(
    statement: &Stmt,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let enclosing = std::mem::take(&mut context.shared_calls);
    let block = lower_statement_inner(statement, context, process, block);
    context.shared_calls = enclosing;
    block
}

fn lower_statement_inner(
    statement: &Stmt,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    // A family literal inside an expression (`s == States([..])`,
    // `f(States([..]))`) is a hidden local, written element by element
    // before the statement as the `let` form is; it had no packed form and
    // lowered as a raw copy of the array's bits (#774).
    let lifted = family_literals_in(statement, context);
    if !lifted.is_empty() {
        let mut block = block;
        for (span, ty, literal) in &lifted {
            let hidden = Stmt::Let(ast::LetDecl {
                attrs: Vec::new(),
                name: ast::Ident {
                    text: format!("$family{}", process.locals.len()),
                    span: *span,
                },
                ty: Some(ty.clone()),
                value: Some(literal.clone()),
                is_static: false,
                span: *span,
            });
            block = lower_statement(&hidden, context, process, block)?;
            let local = ProcessLocalId(process.locals.len().checked_sub(1)? as u32);
            context.family_locals.insert(*span, local);
        }
        let block = lower_statement(statement, context, process, block);
        for (span, ..) in &lifted {
            context.family_locals.remove(span);
        }
        return block;
    }
    match statement {
        Stmt::Use(_) => Some(block),
        Stmt::Assign {
            target,
            value: ast::Expr::Construct {
                ty: Some(ty), args, ..
            },
            span,
            ..
        } if context.functions.entity_type_id(ty).is_some() => {
            // Construction connects an elaborated instance, not a packed data
            // value: its connections are processes of their own.
            let name = crate::syntax::pretty::expr_string(target);
            let mut built = (context.hierarchy.instance(process.owner).children.iter())
                .map(|child| context.hierarchy.instance(*child));
            if !built.any(|child| child.name == name) && !args.is_empty() {
                context.rejected.borrow_mut().push(
                    crate::diag::Diagnostic::error(format!(
                        "cannot bind run-time connections to structural instance `{name}`"
                    ))
                    .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                    .at(*span),
                );
            }
            Some(settle_after_instance(*span, process, block))
        }
        // The checker rejects a generate-built process in a testbench.
        Stmt::Process(_) => None,
        // A function's `static let` is one copy per function: storage on the
        // test root that every call shares. A process's is an ordinary local,
        // since a testbench process runs its body once.
        Stmt::Let(declaration)
            if declaration.is_static && !context.inline_return_blocks.is_empty() =>
        {
            lower_function_static(declaration, process, context, block)
        }
        // An instance in a hardware item (`let l: Leaf = {};` under a
        // generate `if` whose condition did not fold here, #624) is
        // structure that elaboration built: no local of the process.
        Stmt::Let(declaration)
            if matches!(process.activation, ProcessActivation::Reactive { .. })
                && declaration_is_entity(declaration, context.resolved) =>
        {
            Some(block)
        }
        // `let b: Box<(integer, integer)> = { .val = (10, 20) }`: a generic
        // struct's construct has no field types to give its values, but the
        // local is laid out from its declaration (#196). Declared bare and
        // written field by field, a tuple field value lowers (#227).
        Stmt::Let(declaration)
            if declaration.ty.as_ref().is_some_and(|ty| {
                generic_struct_layout(ty, declaration.span, context).is_some()
            }) && matches!(
                &declaration.value,
                Some(ast::Expr::Construct { args, spread: None, .. })
                    if !args.is_empty() && args.iter().all(|arg| arg.field.is_some() && arg.value.is_some())
            ) =>
        {
            let Some(ast::Expr::Construct { args, .. }) = &declaration.value else {
                unreachable!()
            };
            let bare = Stmt::Let(ast::LetDecl {
                value: None,
                ..declaration.clone()
            });
            let block = lower_statement(&bare, context, process, block)?;
            let local = ProcessLocalId(process.locals.len().checked_sub(1)? as u32);
            let layout = process.locals[local.0 as usize].layout.clone()?;
            let LayoutKind::Struct { fields, .. } = &layout.kind else {
                return None;
            };
            let base = cfg_calls::local_value(local, process, context);
            assign_construct_fields(base, fields, args, context, process, block)?;
            Some(block)
        }
        // `let s: States = States([State::Idle, State::Run]);` over a plain
        // enum: the vector is declared, then written element by element, as
        // `s[0] = ..` lowers; the array had no packed form to convert from
        // (#561). Element `k` is the vector's lowest label plus `k`.
        Stmt::Let(declaration)
            if declaration
                .value
                .as_ref()
                .is_some_and(|value| packed_enum_elements(value, context).is_some()) =>
        {
            let elements = packed_enum_elements(declaration.value.as_ref()?, context)?;
            let bare = Stmt::Let(ast::LetDecl {
                value: None,
                ..declaration.clone()
            });
            let block = lower_statement(&bare, context, process, block)?;
            let local = ProcessLocalId(process.locals.len().checked_sub(1)? as u32);
            let low = match process.locals[local.0 as usize]
                .layout
                .as_ref()
                .map(|l| &l.kind)
            {
                Some(LayoutKind::Packed {
                    range: Some(range), ..
                }) => range.left.min(range.right),
                _ => 0,
            };
            write_family_elements(
                |process, context| Some(cfg_calls::local_value(local, process, context)),
                low,
                elements,
                process,
                block,
                context,
            )?;
            Some(block)
        }
        Stmt::Let(declaration) => {
            let sized = sized_by_value(declaration, process, context);
            let declaration = sized.as_ref().unwrap_or(declaration);
            let local = push_local(process, declaration, context);
            // `let s: string = "hello";` is the `Char[5]` the checker binds
            // `s` to: a string is a fixed `Char` array (2026-11-13 ruling),
            // here where its length is known, not a runtime handle.
            if let (
                Some(crate::types::Ty::Array {
                    elem,
                    len: 0,
                    family: None,
                    ..
                }),
                Some(value),
            ) = (
                &process.locals[local.0 as usize].ty,
                declaration.value.as_ref(),
            ) {
                // A `String` stays growable: only the lowercase `string`,
                // being retired, is sized (alloc proposal).
                if !declares_string(declaration, context)
                    && matches!(elem.as_ref(), crate::types::Ty::Char)
                {
                    if let Some(sized @ crate::types::Ty::Array { len, .. }) =
                        context.typed.expr_type(ast::expr_span(value)).cloned()
                    {
                        if len > 0
                            && matches!(&sized, crate::types::Ty::Array { elem, family: None, .. }
                                if matches!(elem.as_ref(), crate::types::Ty::Char))
                        {
                            let layout = process_layout_for_type(&sized, declaration.span, context);
                            if layout.is_some() {
                                process.locals[local.0 as usize].layout = layout;
                                process.locals[local.0 as usize].ty = Some(sized);
                            }
                        }
                    }
                }
            }
            let target = process.locals[local.0 as usize].ty.clone();
            let initializer = match declaration.value.as_ref() {
                Some(value) => {
                    // `let v: Vec<integer> = [1, 2];`: the literal is built
                    // in a local at its own length, then copied into the
                    // runtime array, as an assignment of it is.
                    let literal = literal_type(value, target.as_ref());
                    let value = value_ref_with_type(
                        value,
                        process,
                        context,
                        literal.as_ref().or(target.as_ref()),
                    );
                    let value = if literal.is_some() {
                        cfg_calls::frame_copy(value, process, context, block)
                    } else {
                        value
                    };
                    // A local of this process shaped as a fixed string (a call's
                    // result local that adopted what its body returned) is
                    // converted as one; its own type still reads `string`
                    // (#737).
                    let runtime_string = matches!(&target,
                        Some(crate::types::Ty::Array { elem, len: 0, family: None, .. })
                            if matches!(elem.as_ref(), crate::types::Ty::Char));
                    if runtime_string {
                        if let Some(SourceLayout {
                            kind:
                                LayoutKind::Array {
                                    range: Some(range),
                                    element,
                                },
                            ..
                        }) = operand_source_layout(value, process, context)
                        {
                            if matches!(
                                element.kind,
                                LayoutKind::Scalar {
                                    domain: crate::ir::ScalarDomain::Character,
                                    ..
                                }
                            ) {
                                if let Some(len) =
                                    range.len().and_then(|len| u32::try_from(len).ok())
                                {
                                    context.process_ir.values[value.0 as usize].ty =
                                        Some(crate::types::Ty::Array {
                                            elem: Box::new(crate::types::Ty::Char),
                                            len,
                                            family: None,
                                            low: 0,
                                        });
                                }
                            }
                        }
                    }
                    Some(runtime_array_copy(value, target.as_ref(), context))
                }
                // An unset runtime array or string is the empty one, handle
                // zero.
                None if matches!(
                    target,
                    Some(crate::types::Ty::Array {
                        len: 0,
                        family: None,
                        ..
                    })
                ) =>
                {
                    Some(push_value(
                        declaration.span,
                        target.clone(),
                        Some(64),
                        ProcessValueKind::Number(ProcessNumber::Integer(vec![0])),
                        context,
                    ))
                }
                None => None,
            };
            // A width-generic declaration (`let r: unsigned = v;` in a
            // function over `unsigned`) takes its shape from the initializer.
            // A runtime array (`let v: Vec<integer> = [1, 2];`) is a handle
            // whatever fills it.
            let runtime = matches!(
                process.locals[local.0 as usize].ty,
                Some(crate::types::Ty::Array {
                    len: 0,
                    family: None,
                    ..
                })
            );
            if !runtime
                && process.locals[local.0 as usize]
                    .layout
                    .as_ref()
                    .and_then(SourceLayout::packed_width)
                    .is_none()
            {
                if let Some(layout) = initializer
                    .and_then(|value| operand_source_layout(value, process, context))
                    .filter(|layout| layout.packed_width().is_some())
                {
                    process.locals[local.0 as usize].layout = Some(layout);
                } else if let Some(layout) = initializer
                    .and_then(|value| operand_source_layout(value, process, context))
                    .filter(|layout| runtime_handle_width(Some(layout)).is_some())
                    .filter(|_| {
                        matches!(
                            process.locals[local.0 as usize].ty,
                            None | Some(crate::types::Ty::Error)
                        )
                    })
                {
                    // `let top: T = self.data[0];` with `T` a `String`: the
                    // element is a runtime handle, and so is the local.
                    process.locals[local.0 as usize].ty =
                        process_type_from_layout(&layout, context.functions);
                    process.locals[local.0 as usize].layout = Some(layout);
                }
            }
            // `let fixed: integer[4] = xs;`: declared, then copied element by
            // element from the runtime array (#457).
            if let (
                Some(crate::types::Ty::Array {
                    elem,
                    len,
                    family: None,
                    ..
                }),
                Some(runtime),
            ) = (process.locals[local.0 as usize].ty.clone(), initializer)
            {
                if len > 0
                    && !matches!(elem.as_ref(), crate::types::Ty::Char)
                    && process_value_is_runtime_string(runtime, process, context)
                {
                    process.blocks[block.0 as usize].instructions.push(
                        ProcessInstruction::Declare {
                            local,
                            initializer: None,
                            span: declaration.span,
                        },
                    );
                    copy_runtime_into_fixed(
                        |process, context| Some(cfg_calls::local_value(local, process, context)),
                        len,
                        &elem,
                        runtime,
                        declaration.span,
                        process,
                        block,
                        context,
                    )?;
                    return Some(block);
                }
            }
            let place = cfg_calls::local_value(local, process, context);
            let initializer =
                initializer.map(|value| ranges::written(place, value, process, context));
            process.blocks[block.0 as usize]
                .instructions
                .push(ProcessInstruction::Declare {
                    local,
                    initializer,
                    span: declaration.span,
                });
            if let (Some(_), Some(layout)) =
                (initializer, process.locals[local.0 as usize].layout.clone())
            {
                copy_store_fields(place, &layout, declaration.span, process, block, context);
            }
            Some(block)
        }
        // `s = States([..])`: element by element, as the `let` form (#561).
        Stmt::Assign {
            label,
            target,
            value,
            after: None,
            span,
        } if !matches!(target, ast::Expr::Tuple { .. })
            && packed_enum_elements(value, context).is_some() =>
        {
            let elements = packed_enum_elements(value, context)?;
            let low = match context.typed.expr_type(ast::expr_span(target)) {
                Some(crate::types::Ty::Array { low, .. }) => *low,
                _ => 0,
            };
            // Each element's index is a number, not a literal: a negative
            // label (`State[-2..-1]`) spelled as one read as 0 (#774).
            let _ = (label, span);
            write_family_elements(
                |process, context| Some(value_ref(target, process, context)),
                low,
                elements,
                process,
                block,
                context,
            )?;
            Some(block)
        }
        Stmt::Assign {
            target: target @ ast::Expr::Tuple { .. },
            value,
            after,
            span,
            ..
        } => lower_tuple_assign(
            target,
            value,
            after.as_ref(),
            *span,
            context,
            process,
            block,
        ),
        // `regs[1] = v` on a struct's own `IndexAssign` contract is the call
        // `regs.index_assign(1, v)`; as an element write it did not lower.
        Stmt::Assign {
            target: ast::Expr::Index { base, index, .. },
            value,
            after: None,
            span,
            ..
        } if index_assign_contract(base, context) => {
            let call = Stmt::Expr(ast::Expr::Call {
                callee: Box::new(ast::Expr::Field {
                    base: base.clone(),
                    field: ast::Ident {
                        text: "index_assign".to_string(),
                        span: *span,
                    },
                    span: *span,
                }),
                type_args: Vec::new(),
                qualifier: None,
                args: vec![index.as_ref().clone(), value.clone()],
                bang: false,
                span: *span,
            });
            lower_statement(&call, context, process, block)
        }
        // `rx.data[i] = v`, `stage[i].din = v`: a runtime index into design
        // signals, written as an `if` chain over the array's labels.
        Stmt::Assign {
            target,
            value,
            after: None,
            span,
            ..
        } if dynamic_signal_write(target, value, *span, process, context).is_some() => {
            let chain = dynamic_signal_write(target, value, *span, process, context)?;
            lower_statement(&chain, context, process, block)
        }
        Stmt::Assign {
            target,
            value,
            after,
            span,
            ..
        } => {
            if after.is_none() {
                if let Some(elements) = array_slice_elements(target, value, *span, process, context)
                {
                    let mut block = block;
                    for element in &elements {
                        block = lower_statement(element, context, process, block)?;
                    }
                    return Some(block);
                }
            }
            assign_process_value(
                target,
                AssignedValue::Source(value),
                after.as_ref(),
                *span,
                context,
                process,
                block,
            )
        }
        Stmt::Expr(ast::Expr::Call {
            callee, args, span, ..
        }) => lower_call(callee, args, *span, context, process, block),
        Stmt::Expr(expression) => {
            let argument = value_ref(expression, process, context);
            process.blocks[block.0 as usize]
                .instructions
                .push(ProcessInstruction::Runtime {
                    operation: ProcessRuntimeOp::Call("<expression>".to_string()),
                    arguments: vec![argument],
                    format: None,
                    span: ast::expr_span(expression),
                });
            Some(block)
        }
        Stmt::If(statement) => lower_if(statement, context, process, block),
        // `while c { body }`: a header that tests `c` before every pass, a
        // body that loops back to it, and the exit after it.
        Stmt::While { cond, body, .. } => {
            let header = process.push_block();
            let body_block = process.push_block();
            let exit = process.push_block();
            process.blocks[block.0 as usize].terminator = ProcessTerminator::Goto(header);
            process.blocks[header.0 as usize].terminator = ProcessTerminator::Branch {
                condition: value_ref(cond, process, context),
                then_block: body_block,
                else_block: exit,
            };
            if let Some(tail) = lower_statements(&body.stmts, context, process, body_block) {
                process.blocks[tail.0 as usize].terminator = ProcessTerminator::Goto(header);
            }
            Some(exit)
        }
        Stmt::Match(statement) => lower_match(statement, context, process, block),
        Stmt::For {
            var,
            range,
            body,
            span,
            ..
        } => {
            // `for x in []` / `for c in ""` never runs its body. With no
            // elements the loop had no shape and did not lower (#200).
            if matches!(range, ast::Expr::Array { elems, .. } if elems.is_empty())
                || matches!(range, ast::Expr::StrLit { text, .. } if text.is_empty())
            {
                return Some(block);
            }
            lower_for(var, range, body, *span, context, process, block)
        }
        Stmt::Return { value, span } => {
            if let Some((resume, target)) = context.inline_return_blocks.last().copied() {
                if let (Some(target), Some(value)) = (target, value) {
                    let ty = context.inline_return_types.last().cloned().flatten();
                    let value = value_ref_with_type(value, process, context, ty.as_ref());
                    // `return [x]` of a `Vec<T>` makes one, as a `let` does.
                    let literal = matches!(
                        context.process_ir.values[value.0 as usize].kind,
                        ProcessValueKind::Array(_)
                    );
                    let handle = context.process_ir.values[target.0 as usize].bit_width == Some(64);
                    let value = if literal && handle && runtime_array_element(ty.as_ref()).is_some()
                    {
                        runtime_array_copy(value, ty.as_ref(), context)
                    } else {
                        value
                    };
                    // `return P { .. }` of `-> P<integer>`: the literal (or
                    // an inlined constructor's) names the generic struct
                    // without its arguments and has no width; it takes the
                    // result's layout, as a field literal does (#412).
                    give_construct_result_layout(target, value, context);
                    // `-> Logic[]`: the result has the shape the body returns.
                    adopt_returned_layout(target, value, process, context);
                    let value = ranges::written(target, value, process, context);
                    process.blocks[block.0 as usize].instructions.push(
                        ProcessInstruction::Assign {
                            semantics: ProcessAssignment::ImmediateLocal,
                            driver_context: None,
                            target,
                            value,
                            span: *span,
                        },
                    );
                }
                process.blocks[block.0 as usize].terminator = ProcessTerminator::Goto(resume);
                return None;
            }
            process.blocks[block.0 as usize].terminator = ProcessTerminator::Return {
                value: value
                    .as_ref()
                    .map(|value| value_ref(value, process, context)),
                span: Some(*span),
            };
            None
        }
    }
}

/// `r[3..0] = v` on an array local, at constant bounds and from a named
/// array: one element assignment per index, paired in written order. A
/// range place has no single storage width, so it is written element-wise.
fn array_slice_elements(
    target: &ast::Expr,
    value: &ast::Expr,
    span: crate::diag::Span,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<Vec<Stmt>> {
    let ast::Expr::Index {
        base,
        index,
        span: target_span,
    } = target
    else {
        return None;
    };
    let ast::Expr::Range { lo, hi, .. } = index.as_ref() else {
        return None;
    };
    let base_value = value_ref(base, process, context);
    let layout = operand_source_layout(base_value, process, context)?;
    let packed = is_plain_packed(&layout);
    if !packed && !matches!(layout.kind, LayoutKind::Array { .. }) {
        return None;
    }
    let integer = Some(&crate::types::Ty::Integer);
    let left = value_ref_with_type(lo, process, context, integer);
    let right = value_ref_with_type(hi, process, context, integer);
    let (Some(left), Some(right)) = (
        constant_integer(left, context),
        constant_integer(right, context),
    ) else {
        // `arr[hi..lo] = v` with run-time bounds has no element list; as a
        // whole write it reached code generation with no width (#219).
        reject_runtime_slice(target, index, span, process, context);
        return Some(Vec::new());
    };
    // Elements in one register are written as one slice of it.
    if packed {
        return None;
    }
    // A negative label is a negation of its magnitude, as the parser writes
    // it: an `Int` holds digits only, and `"-2"` read as `0`, so a slice of
    // `integer[-2..0]` copied element 0 (#452, #444).
    let label = |n: i64, span| {
        let digits = ast::Expr::Int {
            text: n.unsigned_abs().to_string(),
            span,
        };
        if n < 0 {
            ast::Expr::Unary {
                op: ast::UnOp::Neg,
                rhs: Box::new(digits),
                span,
            }
        } else {
            digits
        }
    };
    // The checker typed these spans as the whole slice and array; empty
    // spans at their ends carry no checked type, so each element is typed
    // from its value.
    let empty = |span: crate::diag::Span| crate::diag::Span {
        start: span.end,
        ..span
    };
    let targets = crate::ir::loop_range(left, right);
    let value_span = empty(ast::expr_span(value));
    // Each element of the value, as an expression: `[a, b]` is its elements,
    // `other[3..4]` and a whole array `v` are indexed. Only a whole array
    // was, and any other value lowered to a slice write nothing could run
    // (#170, #185).
    let indexed = |source: &ast::Expr, labels: Vec<i64>| {
        labels
            .into_iter()
            .map(|from| ast::Expr::Index {
                base: Box::new(source.clone()),
                index: Box::new(label(from, value_span)),
                span: value_span,
            })
            .collect::<Vec<_>>()
    };
    let (elements, source_base) = match value {
        ast::Expr::Array { elems, .. } => (elems.clone(), None),
        ast::Expr::Index {
            base: source,
            index: source_index,
            ..
        } if matches!(source_index.as_ref(), ast::Expr::Range { .. }) => {
            let ast::Expr::Range { lo, hi, .. } = source_index.as_ref() else {
                return None;
            };
            let source_value = value_ref(source, process, context);
            if !matches!(
                operand_source_layout(source_value, process, context)?.kind,
                LayoutKind::Array { .. }
            ) {
                return None;
            }
            let left = value_ref_with_type(lo, process, context, integer);
            let right = value_ref_with_type(hi, process, context, integer);
            let labels = crate::ir::loop_range(
                constant_integer(left, context)?,
                constant_integer(right, context)?,
            );
            (indexed(source, labels), Some(source.as_ref()))
        }
        // A whole array named by a path, a field (`c.pair`) or an element
        // of an outer array (`matrix[1]`): read element by element, which a
        // place may be (#442, #451).
        ast::Expr::Path(_) | ast::Expr::Field { .. } | ast::Expr::Index { .. } => {
            let source_value = value_ref(value, process, context);
            let source = operand_source_layout(source_value, process, context)?.index_range()?;
            (
                indexed(value, crate::ir::loop_range(source.left, source.right)),
                Some(value),
            )
        }
        // `s[0..4] = "HELLO"`: its characters (#451).
        ast::Expr::StrLit { text, span } => (
            text.chars()
                .map(|ch| ast::Expr::CharLit { ch, span: *span })
                .collect(),
            None,
        ),
        // A call read per element would run once per element.
        ast::Expr::Call { .. } => {
            context.rejected.borrow_mut().push(
                crate::diag::Diagnostic::error(format!(
                    "a slice cannot be assigned the call `{}` directly",
                    crate::syntax::pretty::expr_string(value)
                ))
                .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                .at(ast::expr_span(value))
                .help("assign the call to a local first, then assign the local to the slice"),
            );
            return Some(Vec::new());
        }
        _ => return None,
    };
    if targets.len() != elements.len() {
        return None;
    }
    let target_span = empty(*target_span);
    let mut pairs = targets.into_iter().zip(elements).collect::<Vec<_>>();
    // A copy within one array (`a[1..2] = a[0..1]`, `c.arr[1..2] =
    // c.arr[0..1]`, `d[1..0] = d[2..1]`) goes in an order that reads no
    // element after writing it. Only a forward shift of a plain name was
    // ordered, so a field's array, a descending range or a backward source
    // read values it had just written (#443).
    let same_array = source_base.is_some_and(|source| {
        crate::syntax::pretty::expr_string(base) == crate::syntax::pretty::expr_string(source)
    });
    if same_array {
        let literal = |index: &ast::Expr| match index {
            ast::Expr::Int { text, .. } => text.parse::<i64>().ok(),
            ast::Expr::Unary {
                op: ast::UnOp::Neg,
                rhs,
                ..
            } => match rhs.as_ref() {
                ast::Expr::Int { text, .. } => text.parse::<i64>().ok().map(|n| -n),
                _ => None,
            },
            _ => None,
        };
        let read = |element: &ast::Expr| match element {
            ast::Expr::Index { index, .. } => literal(index),
            _ => None,
        };
        // Emit a copy once no copy still to come reads its target.
        let mut pending = pairs;
        let mut ordered = Vec::with_capacity(pending.len());
        while !pending.is_empty() {
            let free = (0..pending.len()).find(|&candidate| {
                let target = pending[candidate].0;
                pending.iter().enumerate().all(|(other, (_, element))| {
                    other == candidate || read(element) != Some(target)
                })
            });
            match free {
                Some(index) => ordered.push(pending.remove(index)),
                None => {
                    // A permutation (`r[1..2] = r[2..1]`): every order reads
                    // a written element, so no element-wise copy is right.
                    context.rejected.borrow_mut().push(
                        crate::diag::Diagnostic::error(format!(
                            "`{}` moves elements of `{}` within itself in a cycle, which an \
                             element-by-element copy cannot keep",
                            crate::syntax::pretty::expr_string(value),
                            crate::syntax::pretty::expr_string(base)
                        ))
                        .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                        .at(span)
                        .help("copy the slice into a local first, then assign it"),
                    );
                    return Some(Vec::new());
                }
            }
        }
        pairs = ordered;
    }
    Some(
        pairs
            .into_iter()
            .map(|(to, element)| Stmt::Assign {
                label: None,
                target: ast::Expr::Index {
                    base: base.clone(),
                    index: Box::new(label(to, target_span)),
                    span: target_span,
                },
                value: element,
                after: None,
                span,
            })
            .collect(),
    )
}

/// A slice of an array with bounds known only at run time: it has no fixed
/// length to give the value (#219).
fn reject_runtime_slice(
    expression: &ast::Expr,
    index: &ast::Expr,
    span: crate::diag::Span,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) {
    let ast::Expr::Range { lo, hi, .. } = index else {
        return;
    };
    let integer = Some(&crate::types::Ty::Integer);
    let first = context.process_ir.values.len();
    let left = value_ref_with_type(lo, process, context, integer);
    let right = value_ref_with_type(hi, process, context, integer);
    let runtime =
        constant_integer(left, context).is_none() || constant_integer(right, context).is_none();
    truncate_process_values(context, first);
    if runtime {
        context.rejected.borrow_mut().push(
            crate::diag::Diagnostic::error(format!(
                "`{}` has bounds known only at run time",
                crate::syntax::pretty::expr_string(expression)
            ))
            .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
            .at(span)
            .help("array slice bounds must be constant; copy the elements in a loop instead"),
        );
    }
}

/// `v == "10XZ"`: a string literal beside a vector of non-`Char` elements
/// (`Logic`, `Bit`, `unsigned`) is that vector's literal, as on assignment,
/// not a `Char` string; compared as text it was never equal. `None` leaves
/// the operands to the other rules.
fn logic_string_comparison(
    lhs: &ast::Expr,
    rhs: &ast::Expr,
    left_type: Option<&crate::types::Ty>,
    right_type: Option<&crate::types::Ty>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<(ProcessValueId, ProcessValueId)> {
    let vector = |ty: Option<&crate::types::Ty>| {
        matches!(ty, Some(crate::types::Ty::Array { elem, .. })
            if !matches!(elem.as_ref(), crate::types::Ty::Char))
    };
    let string = |expression: &ast::Expr| matches!(expression, ast::Expr::StrLit { .. });
    if string(rhs) && !string(lhs) && vector(left_type) {
        let left = value_ref_with_type(lhs, process, context, None);
        let ty = process_value_type(left, context).or_else(|| left_type.cloned());
        return Some((
            left,
            value_ref_with_type(rhs, process, context, ty.as_ref()),
        ));
    }
    if string(lhs) && !string(rhs) && vector(right_type) {
        let right = value_ref_with_type(rhs, process, context, None);
        let ty = process_value_type(right, context).or_else(|| right_type.cloned());
        return Some((
            value_ref_with_type(lhs, process, context, ty.as_ref()),
            right,
        ));
    }
    None
}

/// A struct literal returned without a layout (its written type, a generic
/// struct, lost its arguments) takes the result local's, looking through
/// inlined-call boundaries to the literal.
fn give_construct_result_layout(
    target: ProcessValueId,
    value: ProcessValueId,
    context: &mut LoweringContext<'_>,
) {
    let Some(layout) = context.process_ir.value_layouts[target.0 as usize].clone() else {
        return;
    };
    if !matches!(layout.kind, LayoutKind::Struct { .. }) {
        return;
    }
    let width = layout.packed_width();
    let mut at = value;
    loop {
        if context.process_ir.value_layouts[at.0 as usize].is_some() {
            return;
        }
        let next = match &context.process_ir.values[at.0 as usize].kind {
            ProcessValueKind::InlineCall { operand, .. } => Some(*operand),
            ProcessValueKind::Construct { .. } => None,
            _ => return,
        };
        let node = &mut context.process_ir.values[at.0 as usize];
        node.bit_width = node.bit_width.or(width);
        context.process_ir.value_layouts[at.0 as usize] = Some(layout.clone());
        match next {
            Some(operand) => at = operand,
            None => return,
        }
    }
}

/// Give an unsized call result (`-> Logic[]`) the layout of the value its
/// body returns, which is where the size is set.
fn adopt_returned_layout(
    target: ProcessValueId,
    value: ProcessValueId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
) {
    let ProcessValueKind::Local { local, .. } = context.process_ir.values[target.0 as usize].kind
    else {
        return;
    };
    let sized =
        |layout: &Option<SourceLayout>| layout.as_ref().and_then(SourceLayout::bit_width).is_some();
    if sized(&process.locals[local.0 as usize].layout) {
        return;
    }
    let Some(layout) = operand_source_layout(value, process, context) else {
        return;
    };
    if layout.bit_width().is_none() {
        return;
    }
    let width = layout.packed_width();
    process.locals[local.0 as usize].layout = Some(layout.clone());
    context.process_ir.values[target.0 as usize].bit_width = width;
    context.process_ir.value_layouts[target.0 as usize] = Some(layout);
}

/// Whether a write updates a process local immediately or stages a signal
/// write for the next delta. Classification uses the target's resolved
/// declaration, so a local shadowing a signal name still writes the local.
fn assignment_semantics(
    target: &ast::Expr,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> ProcessAssignment {
    if matches!(target, ast::Expr::Concat { .. }) {
        // A concat is never one place, even when every leaf has the same
        // storage class. The RHS must be evaluated once and split before any
        // leaf write becomes visible; PerPlace preserves that invariant while
        // letting each local/storage/signal keep its own publication timing.
        return ProcessAssignment::PerPlace;
    }
    let path = assignment_base(target);
    let target = path.and_then(|path| context.resolved.resolved(path.span));
    let is_local = target.is_some_and(|target| {
        process
            .locals
            .iter()
            .any(|local| local.source == Some(target))
    });
    if is_local {
        ProcessAssignment::ImmediateLocal
    } else if path
        .and_then(|path| testbench_storage(path, process.owner, context))
        .is_some()
    {
        ProcessAssignment::ImmediateStorage
    } else {
        ProcessAssignment::StagedSignal
    }
}

/// The path at the base of an assignment target, looking through field and
/// index access. `None` when the target is not a place.
fn assignment_base(target: &ast::Expr) -> Option<&ast::Path> {
    match target {
        ast::Expr::Path(path) => Some(path),
        ast::Expr::Field { base, .. } | ast::Expr::Index { base, .. } => assignment_base(base),
        _ => None,
    }
}

/// Write into `statement` the names elaboration built a generate's
/// `instances` under, which it reads by the names they are declared by:
/// `s.y` in `for i in 0..N { let s: Sub = {}; y[i] = s.y; }` is `s_0.y`.
fn name_built_instances(statement: &mut Stmt, instances: &[(String, String)]) {
    if instances.iter().all(|(declared, built)| declared == built) {
        return;
    }
    crate::syntax::walk::walk_stmt(statement, &mut |expression| {
        let head = match expression {
            ast::Expr::Path(path) => path.segments.first_mut(),
            _ => None,
        };
        if let Some(head) = head {
            // The innermost generate that declares the name.
            let built = (instances.iter().rev()).find(|(declared, _)| *declared == head.text);
            if let Some((_, built)) = built {
                head.text = built.clone();
            }
        }
        true
    });
}

/// The statement at `span` inside the generate `statement`: one it builds.
/// The statement at `span` inside generate `statement`, and the block
/// locals declared before it in the blocks around it, outermost first.
fn generate_leaf(
    statement: &ast::Stmt,
    span: crate::diag::Span,
) -> Option<(&ast::Stmt, Vec<&ast::Stmt>)> {
    fn within(
        block: &ast::Block,
        span: crate::diag::Span,
    ) -> Option<(&ast::Stmt, Vec<&ast::Stmt>)> {
        let mut lets = Vec::new();
        for nested in &block.stmts {
            let found = match nested {
                Stmt::Process(process) if process.span == span => Some((nested, Vec::new())),
                nested if ast::stmt_span(nested) == span => Some((nested, Vec::new())),
                Stmt::Let(_) => {
                    lets.push(nested);
                    None
                }
                nested => generate_leaf(nested, span),
            };
            if let Some((leaf, inner)) = found {
                lets.extend(inner);
                return Some((leaf, lets));
            }
        }
        None
    }
    let within = |block| within(block, span);
    match statement {
        Stmt::For { body, .. } => within(body),
        Stmt::If(conditional) => within(&conditional.then).or_else(|| {
            let mut otherwise = conditional.else_.as_deref();
            while let Some(branch) = otherwise {
                match branch {
                    ElseBranch::Block(block) => return within(block),
                    ElseBranch::If(nested) => {
                        if let Some(found) = within(&nested.then) {
                            return Some(found);
                        }
                        otherwise = nested.else_.as_deref();
                    }
                }
            }
            None
        }),
        _ => None,
    }
}

/// Whether an immediate foreground assignment drives at least one DUT input.
/// The fixed runtime must publish that storage and reach a reactive fixed
/// point before the next source statement observes connected outputs.
fn assignment_drives_design_source(
    target: &ast::Expr,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> bool {
    if let ast::Expr::Concat { parts, .. } = target {
        return parts
            .iter()
            .any(|part| assignment_drives_design_source(part, process, context));
    }
    // A direct instance-port place is already a flattened hardware signal,
    // rather than testbench storage with an explicit binding. A foreground
    // write to it still needs the same commit/reactive fixed point before the
    // next source statement observes a dependent output.
    if signal_reference(target, process, context).is_some() {
        return true;
    }
    assignment_base(target)
        .and_then(|path| testbench_storage(path, process.owner, context))
        .and_then(|storage| context.process_ir.storages.get(storage.0 as usize))
        .is_some_and(|storage| {
            storage.bindings.iter().any(|binding| {
                matches!(
                    binding.direction,
                    LayoutDirection::In | LayoutDirection::InOut
                )
            })
        })
}

/// Classify an already-lowered assignment place. This is authoritative for
/// an inlined procedure, where `self` or a formal parameter aliases the
/// caller's local/storage place and the callee AST no longer names that root.
fn process_place_assignment(
    target: ProcessValueId,
    process_ir: &ProcessIr,
) -> Option<ProcessAssignment> {
    match &process_ir.values.get(target.0 as usize)?.kind {
        ProcessValueKind::Local { .. } => Some(ProcessAssignment::ImmediateLocal),
        ProcessValueKind::Storage(_) => Some(ProcessAssignment::ImmediateStorage),
        ProcessValueKind::Signal { .. } => Some(ProcessAssignment::StagedSignal),
        ProcessValueKind::Field { base, .. }
        | ProcessValueKind::Index { base, .. }
        | ProcessValueKind::PackedSlice { base, .. } => process_place_assignment(*base, process_ir),
        ProcessValueKind::Concat(_) => Some(ProcessAssignment::PerPlace),
        _ => None,
    }
}

/// Whether a lowered place ultimately aliases a DUT input. This complements
/// the source-level check for ordinary code and preserves settle semantics
/// when a procedure receiver/parameter hides the caller's storage root.
fn assignment_drives_design_value(target: ProcessValueId, process_ir: &ProcessIr) -> bool {
    match &process_ir
        .values
        .get(target.0 as usize)
        .map(|value| &value.kind)
    {
        Some(ProcessValueKind::Signal { .. }) => true,
        Some(ProcessValueKind::Storage(storage)) => process_ir
            .storages
            .get(storage.0 as usize)
            .is_some_and(|storage| {
                storage.bindings.iter().any(|binding| {
                    matches!(
                        binding.direction,
                        LayoutDirection::In | LayoutDirection::InOut
                    )
                })
            }),
        Some(ProcessValueKind::Field { base, .. })
        | Some(ProcessValueKind::Index { base, .. })
        | Some(ProcessValueKind::PackedSlice { base, .. }) => {
            assignment_drives_design_value(*base, process_ir)
        }
        Some(ProcessValueKind::Concat(parts)) => parts
            .iter()
            .any(|part| assignment_drives_design_value(*part, process_ir)),
        _ => false,
    }
}

/// Classify the scheduler meaning before source syntax is discarded.
fn await_is_time(argument: &ast::Expr, context: &LoweringContext<'_>) -> bool {
    crate::types::is_time_operand(
        context.typed.expr_type(ast::expr_span(argument)),
        context.resolved,
    )
}

/// Edge waits differ from level conditions in one important way: they must
/// suspend before testing the event predicate, even if the process itself was
/// resumed during the current event. The CFG shape records that distinction;
/// the fixed scheduler only needs a generic "wake after state change" record.
/// Whether an awaited condition depends on an edge, anywhere in it:
/// `await (clk.rising() and ready == '1')` waits for the next edge, as
/// `await clk.rising()` does, rather than testing the one that has passed.
fn await_is_event(argument: &ast::Expr, context: &LoweringContext<'_>) -> bool {
    let mut event = false;
    crate::syntax::visit::read::expr(argument, &mut |_| {}, &mut |part| match part {
        ast::Expr::SysAttr { attr, .. } => event |= attr.text == "event",
        ast::Expr::Call { span, .. } => event |= context.typed.reads_change(*span),
        _ => {}
    });
    event
}

/// Lower a call: either a runtime operation (`assert!`, `print!`) or an
/// ordinary named call that lowering did not inline.
/// `Trait::method(s, a)` as the method call `s.method(a)` it means, so
/// statement-body and procedure trait members lower as any method does
/// (#159, #392).
/// When the trait's own member differs from the one the name finds (two
/// traits giving the type one method name), the call is left to the
/// trait-qualified lookup of [`inline_process_call`].
fn ufcs_method(
    callee: &ast::Expr,
    arguments: &[ast::Expr],
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<(ast::Expr, Vec<ast::Expr>)> {
    let ast::Expr::Path(path) = callee else {
        return None;
    };
    let [.., owner, method] = path.segments.as_slice() else {
        return None;
    };
    let (receiver, rest) = arguments.split_first()?;
    let trait_ = context.resolved.resolved(owner.span)?;
    if context.resolved.kind_of(trait_) != Some(crate::resolve::DefKind::Trait) {
        return None;
    }
    // Typed as the method call types its receiver: by its lowered value.
    let value = value_ref(receiver, process, context);
    let ty = process_value_type(value, context)?;
    let owner = process_impl_owner(&ty, context)?;
    let by_name = context
        .functions
        .get_associated_of(Some(owner), &method.text)?;
    let qualified = context
        .functions
        .get_trait_associated(owner, trait_, &method.text);
    if qualified.is_some_and(|qualified| !std::ptr::eq(qualified, by_name)) {
        return None;
    }
    Some((
        ast::Expr::Field {
            base: Box::new(receiver.clone()),
            field: method.clone(),
            span: path.span,
        },
        rest.to_vec(),
    ))
}

/// The runtime-array intrinsic a call is, with the array and the other argument.
/// A method of one statement, an intrinsic called with its own parameters
/// (`fn push(value: T) { array_push(self, value); }`), is that intrinsic: the
/// call takes no locals of its own, and fails at the caller's line.
fn array_intrinsic<'e>(
    callee: &'e ast::Expr,
    arguments: &'e [ast::Expr],
    context: &LoweringContext<'e>,
) -> Option<(crate::ir::Intrinsic, &'e ast::Expr, &'e ast::Expr)> {
    use crate::ir::Intrinsic;
    let selected = |callee: &ast::Expr| {
        let ast::Expr::Path(_) = callee else {
            return None;
        };
        (context.functions.intrinsic(context.functions.get(callee)?))
            .filter(|it| matches!(it, Intrinsic::ArrayPush | Intrinsic::ArrayResize))
    };
    let ast::Expr::Field { base, field, .. } = callee else {
        let [array, value] = arguments else {
            return None;
        };
        return Some((selected(callee)?, array, value));
    };
    let vec = (context.resolved.lang("vec")).map(|id| context.functions.impl_owner_of(id))?;
    let method = context
        .functions
        .get_associated_of(Some(vec), &field.text)?;
    let [Stmt::Expr(ast::Expr::Call { callee, args, .. })] = method.body.as_ref()?.stmts.as_slice()
    else {
        return None;
    };
    let intrinsic = selected(callee)?;
    let formals = method.params.iter().filter(|parameter| !parameter.is_self);
    let formals: Vec<_> = formals.map(|it| it.name.as_ref()).collect();
    let passed = |argument: &'e ast::Expr| match argument {
        ast::Expr::Path(path) => {
            let [name] = path.segments.as_slice() else {
                return None;
            };
            if name.text == "self" {
                return Some(base.as_ref());
            }
            let at = (formals.iter()).position(|it| it.is_some_and(|it| it.text == name.text))?;
            arguments.get(at)
        }
        ast::Expr::Int { .. } => Some(argument),
        _ => None,
    };
    let [array, value] = args.as_slice() else {
        return None;
    };
    (formals.len() == arguments.len()).then_some((intrinsic, passed(array)?, passed(value)?))
}

/// `array_push(xs, v)` and `array_resize(xs, n)`, or a method that is one of
/// them (`v.push(x)`): the store is changed in place, and its handle, a new one
/// when the array was empty, kept. `None` for any other call.
fn lower_array_call(
    callee: &ast::Expr,
    arguments: &[ast::Expr],
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let (intrinsic, base, operand) = array_intrinsic(callee, arguments, context)?;
    let mut ty = context.typed.expr_type(ast::expr_span(base)).cloned();
    // In a generic body (`self.items.push(x)` of `impl<T> Q<T>`) the element
    // type is a parameter the checker left open: the store's layout at this
    // call has it.
    let text = |ty: Option<&crate::types::Ty>, context: &LoweringContext<'_>| {
        ty.is_some_and(|ty| is_runtime_string_ty(ty, context))
    };
    let closed = |ty: &crate::types::Ty, context: &LoweringContext<'_>| {
        text(Some(ty), context)
            || runtime_array_element(Some(ty)).is_some_and(|it| is_concrete_type(it, context))
    };
    if !(ty.as_ref()).is_some_and(|ty| closed(ty, context)) {
        let first = context.process_ir.values.len();
        let handle = value_ref(base, process, context);
        let known = process_value_type(handle, context).filter(|ty| closed(ty, context));
        let laid_out = known.or_else(|| {
            let layout = store_layout(handle, process, context.process_ir)?;
            process_type_from_layout(layout, context.functions)
        });
        truncate_process_values(context, first);
        ty = laid_out.or(ty);
    }
    // A `String` has its own `push`; `pop` and the like are `Vec`'s.
    let element = match runtime_array_element(ty.as_ref()) {
        Some(element) => element.clone(),
        None if text(ty.as_ref(), context) && intrinsic == crate::ir::Intrinsic::ArrayResize => {
            crate::types::Ty::Char
        }
        None => return None,
    };
    let from = value_ref(base, process, context);
    let handle = elements::own_result(from, from, process, block, context);
    let (operation, changed) = match intrinsic {
        crate::ir::Intrinsic::ArrayPush => {
            let literal = literal_type(operand, Some(&element));
            let pushed = value_ref_with_type(
                operand,
                process,
                context,
                literal.as_ref().or(Some(&element)),
            );
            let pushed = if literal.is_some() {
                cfg_calls::frame_copy(pushed, process, context, block)
            } else {
                pushed
            };
            let pushed = runtime_array_copy(pushed, Some(&element), context);
            let pushed = elements::own(pushed, process, block, context);
            let pushed = ranges::stored(handle, pushed, process, context);
            (ProcessHostValueOp::ArrayPush, vec![handle, pushed])
        }
        _ => {
            let length =
                value_ref_with_type(operand, process, context, Some(&crate::types::Ty::Integer));
            let layout = process_layout_for_type(&element, span, context)?;
            let width = (layout.packed_width()).or_else(|| runtime_handle_width(Some(&layout)))?;
            let words = push_value(
                span,
                Some(crate::types::Ty::Integer),
                Some(64),
                ProcessValueKind::Number(ProcessNumber::Integer(vec![u64::from(
                    width.div_ceil(64).max(1),
                )])),
                context,
            );
            (ProcessHostValueOp::ArrayResize, vec![handle, length, words])
        }
    };
    let changed = push_value(
        span,
        ty,
        Some(64),
        ProcessValueKind::HostCall {
            operation,
            arguments: changed,
        },
        context,
    );
    // `rows[i].push(v)`: the inner array's handle goes back into
    // the outer one (it is new when the inner array was empty). So does a
    // struct with the array in it (`rows[i].items.push(v)`).
    if let Some((element, rest)) = runtime_element_place(handle, context) {
        let element_node = context.process_ir.values[element.0 as usize].kind.clone();
        let ProcessValueKind::HostCall { arguments, .. } = element_node else {
            unreachable!()
        };
        let stored = match rest {
            None => changed,
            Some(rest) => {
                let copy = cfg_calls::frame_copy(element, process, context, block);
                let target = rebase_place(rest, element, copy, context);
                context.process_ir.value_layouts[target.0 as usize] =
                    context.process_ir.value_layouts[rest.0 as usize].clone();
                process.blocks[block.0 as usize]
                    .instructions
                    .push(ProcessInstruction::Assign {
                        semantics: ProcessAssignment::ImmediateLocal,
                        driver_context: None,
                        target,
                        value: changed,
                        span,
                    });
                copy
            }
        };
        let store = push_value(
            span,
            Some(crate::types::Ty::Integer),
            Some(64),
            ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::ArrayStore,
                arguments: vec![arguments[0], arguments[1], stored],
            },
            context,
        );
        cfg_calls::frame_copy(store, process, context, block);
        return Some(block);
    }
    let semantics = process_place_assignment(handle, context.process_ir)?;
    process.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Assign {
            semantics,
            driver_context: None,
            target: handle,
            value: changed,
            span,
        });
    Some(block)
}

fn lower_call(
    callee: &ast::Expr,
    arguments: &[ast::Expr],
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    if let Some((callee, arguments)) = ufcs_method(callee, arguments, process, context) {
        return lower_call(&callee, &arguments, span, context, process, block);
    }
    if let Some(done) = lower_array_call(callee, arguments, span, context, process, block) {
        return Some(done);
    }
    let name = callee_name(callee);
    // The compiler's own operation, not a function or method of its name.
    let primitive = ["await", "stop", "finish", "assert", "warn", "print", "seed"]
        .into_iter()
        .find(|primitive| builtin_callee_is(callee, primitive, context));
    if ["assert_eq", "assert_ne"]
        .into_iter()
        .any(|primitive| builtin_callee_is(callee, primitive, context))
    {
        return lower_equality_assertion(arguments, span, context, process, block);
    }
    let lowered_arguments = arguments
        .iter()
        .map(|argument| value_ref(argument, process, context))
        .collect::<Vec<_>>();
    match primitive.unwrap_or_default() {
        "await" => {
            if arguments
                .first()
                .is_some_and(|argument| await_is_time(argument, context))
            {
                let resume = process.push_block();
                process.blocks[block.0 as usize].terminator = ProcessTerminator::Suspend {
                    operation: ProcessSuspendOp::AwaitTime,
                    arguments: lowered_arguments,
                    resume,
                    span,
                };
                return Some(resume);
            }

            let condition = *lowered_arguments.first()?;
            let check = process.push_block();
            let wait = process.push_block();
            let settle = process.push_block();
            let resume = process.push_block();
            // `await c for t`: the first suspension arms the timer, which
            // resumes straight past the check; later ones wait as usual and
            // the settle after a met condition disarms it.
            let first = match lowered_arguments.get(1) {
                Some(&delay) => {
                    let first = process.push_block();
                    let first_check = process.push_block();
                    process.blocks[first.0 as usize].terminator = ProcessTerminator::Suspend {
                        operation: ProcessSuspendOp::AwaitConditionFor { timeout: resume },
                        arguments: vec![delay],
                        resume: check,
                        span,
                    };
                    process.blocks[first_check.0 as usize].terminator = ProcessTerminator::Branch {
                        condition,
                        then_block: settle,
                        else_block: first,
                    };
                    Some((first, first_check))
                }
                None => None,
            };
            let event =
                (arguments.first()).is_some_and(|argument| await_is_event(argument, context));
            let entry = match first {
                Some((first, _)) if event => first,
                Some((_, first_check)) => first_check,
                None if event => wait,
                None => check,
            };
            process.blocks[block.0 as usize].terminator = ProcessTerminator::Goto(entry);
            process.blocks[check.0 as usize].terminator = ProcessTerminator::Branch {
                condition,
                then_block: settle,
                else_block: wait,
            };
            process.blocks[wait.0 as usize].terminator = ProcessTerminator::Suspend {
                operation: ProcessSuspendOp::AwaitCondition,
                arguments: Vec::new(),
                resume: check,
                span,
            };
            // An `await … for` settles with its own operation: it disarms the
            // timer and checks the timeout's sign, even when the condition
            // held at once.
            let (operation, arguments) = match lowered_arguments.get(1) {
                Some(&delay) => (ProcessSuspendOp::SettleAwait, vec![delay]),
                None => (ProcessSuspendOp::Settle, Vec::new()),
            };
            process.blocks[settle.0 as usize].terminator = ProcessTerminator::Suspend {
                operation,
                arguments,
                resume,
                span,
            };
            Some(resume)
        }
        "stop" => {
            process.blocks[block.0 as usize].terminator = ProcessTerminator::Stop { span };
            None
        }
        "finish" => {
            process.blocks[block.0 as usize].terminator = ProcessTerminator::Finish { span };
            None
        }
        _ => {
            if let Some(tail) =
                inline_process_procedure_call(callee, arguments, span, context, process, block)
            {
                return Some(tail);
            }
            // A Siox procedure the statement expansion could not take, a
            // recursive one (`sum_down(n - 1, acc);`), is expanded as a call
            // with an unread result, which keeps a frame (#392).
            if context
                .functions
                .get(callee)
                .is_some_and(|function| function.body.is_some() && function.ret.is_none())
            {
                let call = ast::Expr::Call {
                    callee: Box::new(callee.clone()),
                    type_args: Vec::new(),
                    qualifier: None,
                    args: arguments.to_vec(),
                    bang: false,
                    span,
                };
                let value = value_ref(&call, process, context);
                let node = &mut context.process_ir.values[value.0 as usize];
                node.ty = Some(crate::types::Ty::Integer);
                node.bit_width = Some(64);
                cfg_calls::frame_copy(value, process, context, block);
                return Some(block);
            }
            // `putchar(65);`: a C function called for its effect is the
            // call's value, taken and dropped. As a runtime statement it
            // had no lowering (#193). So is a Siox function or method with
            // a result called for its effect (`bump(x);`, `c.step();`, #392).
            let returns = match context.functions.get(callee) {
                Some(function) => function.body.is_none() || function.ret.is_some(),
                None => {
                    matches!(callee, ast::Expr::Field { .. })
                        && context
                            .typed
                            .expr_type(span)
                            .is_some_and(|ty| !matches!(ty, crate::types::Ty::Void))
                }
            };
            if returns {
                let call = ast::Expr::Call {
                    callee: Box::new(callee.clone()),
                    type_args: Vec::new(),
                    qualifier: None,
                    args: arguments.to_vec(),
                    bang: false,
                    span,
                };
                let value = value_ref(&call, process, context);
                let value = runtime_call_arguments(value, process, context, block);
                cfg_calls::frame_copy(value, process, context, block);
                return Some(block);
            }
            let operation = match primitive {
                Some("assert") => ProcessRuntimeOp::Assert,
                Some("warn") => ProcessRuntimeOp::Warn,
                Some("print") => ProcessRuntimeOp::Print,
                Some("seed") => ProcessRuntimeOp::Seed,
                _ => ProcessRuntimeOp::Call(name),
            };
            // A payload enum returned by a call prints by matching its tag,
            // which re-read the call in every arm: a runtime collection's
            // (`print!("{}", v.first())`) printed nothing. Read it once, as
            // a `let` does. A call left for the CFG (`v.pop()`, which
            // writes `v`) is laid out from its checked type, which keeps the
            // arguments (`Option<integer>`).
            let lowered_arguments = lowered_arguments
                .into_iter()
                .map(|value| {
                    let call = lay_out_call(value, context);
                    let sum = process_value_source_layout(value, context.process_ir)
                        .is_some_and(SourceLayout::is_overlay);
                    if call && sum {
                        capture_into_local(value, context, process, block)
                    } else {
                        value
                    }
                })
                .collect::<Vec<_>>();
            let format =
                lower_process_format(&operation, arguments, &lowered_arguments, process, context);
            process.blocks[block.0 as usize]
                .instructions
                .push(ProcessInstruction::Runtime {
                    operation,
                    arguments: lowered_arguments,
                    format,
                    span,
                });
            Some(block)
        }
    }
}

/// Whether `value` is a call. One left for the CFG (`v.pop()`, which writes
/// `v`) is laid out from its checked type, which keeps the arguments
/// (`Option<integer>`).
fn lay_out_call(value: ProcessValueId, context: &mut LoweringContext<'_>) -> bool {
    let node = &context.process_ir.values[value.0 as usize];
    let pending = matches!(node.kind, ProcessValueKind::Call { .. });
    let call = pending || matches!(node.kind, ProcessValueKind::InlineCall { .. });
    if pending && context.process_ir.value_layouts[value.0 as usize].is_none() {
        let applied = node
            .ty
            .clone()
            .and_then(|ty| struct_layout_with_arguments(&ty, node.span, context));
        if let Some(applied) = applied {
            context.process_ir.values[value.0 as usize].bit_width = applied.packed_width();
            context.process_ir.value_layouts[value.0 as usize] = Some(applied);
        }
    }
    call
}

/// `assert_eq!(l, r, "..", args)`: the arguments are `l`, `r`, their
/// comparison and the message (`lower_tuples` splits the comparison written).
///
/// Each operand that computes something is taken into a local first, so it is
/// evaluated once and one that fails stops the process there. The arguments of
/// the message are computed only when the comparison fails.
fn lower_equality_assertion(
    arguments: &[ast::Expr],
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let [left, right, comparison, message @ ..] = arguments else {
        return None;
    };
    let types = [left, right].map(|operand| operand_type(operand, process, context));
    let enclosing = context.captured.clone();
    // A call on the right may write what a place on the left reads.
    let settled = [
        is_plain_operand(left) && crate::types::call_spans(right).is_empty(),
        is_plain_operand(right),
    ];
    let others = types.iter().rev();
    for (((operand, own), other), settled) in [left, right]
        .into_iter()
        .zip(&types)
        .zip(others)
        .zip(settled)
    {
        if !settled {
            // `{ .x = 1 }` has no type but what it is compared with.
            let ty = own.as_ref().or(other.as_ref());
            let mut value = value_ref_with_type_inner(operand, process, context, ty);
            // `u + 1` wraps to its vector, as a `let` of it does.
            if matches!(
                ty,
                Some(crate::types::Ty::Array {
                    family: Some(_),
                    ..
                })
            ) {
                value = narrow_to_type(value, ty, context);
            }
            lay_out_call(value, context);
            let value = capture_into_local(value, context, process, block);
            context.captured.insert(ast::expr_span(operand), value);
        }
    }
    let condition = value_ref(comparison, process, context);
    let mut operands = Vec::new();
    for ((operand, own), other) in [left, right]
        .into_iter()
        .zip(&types)
        .zip(types.iter().rev())
    {
        // `3` beside an `unsigned<8>`, `'1'` beside a `Bit`: a literal has the
        // type of what it is compared with.
        let adopts = is_literal_operand(operand) && !matches!(operand, ast::Expr::SuffixLit { .. });
        let ty = if adopts {
            other.as_ref().or(own.as_ref())
        } else {
            own.as_ref()
        };
        let mut value = value_ref_with_type(operand, process, context, ty);
        // Text beside a vector (`"10X0"`) is the vector's symbols once stored,
        // and `5ns` a `time`.
        let vector = matches!(ty, Some(crate::types::Ty::Array { elem, .. })
            if !matches!(elem.as_ref(), crate::types::Ty::Char));
        if vector && matches!(operand, ast::Expr::StrLit { .. })
            || matches!(operand, ast::Expr::SuffixLit { .. })
        {
            value = capture_into_local(value, context, process, block);
        }
        operands.push((operand, Some(operand).filter(|_| !adopts), value));
    }
    context.captured = enclosing;

    // The message fails the test in a block of its own when it computes
    // something.
    let computes = message
        .iter()
        .skip(1)
        .any(|argument| !is_plain_operand(argument));
    let mut report = block;
    let mut checked = condition;
    let mut resume = block;
    if computes {
        report = process.push_block();
        resume = process.push_block();
        process.blocks[block.0 as usize].terminator = ProcessTerminator::Branch {
            condition,
            then_block: resume,
            else_block: report,
        };
        process.blocks[report.0 as usize].terminator = ProcessTerminator::Goto(resume);
        checked = push_value(
            span,
            bool_type(context.resolved),
            Some(1),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![0])),
            context,
        );
    }
    let mut lowered = vec![ProcessValueId(u32::MAX); message.len().min(1)];
    for argument in message.iter().skip(1) {
        let mut value = value_ref(argument, process, context);
        if !is_plain_operand(argument) {
            lay_out_call(value, context);
            value = capture_into_local(value, context, process, report);
        }
        lowered.push(value);
    }
    let mut format = Vec::new();
    if message.is_empty() {
        format.push(ProcessFormatPart::Text("assertion failed: ".into()));
    } else {
        let operation = ProcessRuntimeOp::Print;
        let Some(text) = lower_process_format(&operation, message, &lowered, process, context)
        else {
            reject_unprintable(&message[0], "an argument of this message", context);
            return Some(resume);
        };
        format.extend(text);
        format.push(ProcessFormatPart::Text(" (".into()));
    }
    let debug = crate::syntax::format::FormatSpec {
        kind: crate::syntax::format::FormatKind::Debug,
        ..Default::default()
    };
    for ((written, operand, value), name) in operands.into_iter().zip(["left: ", ", right: "]) {
        format.push(ProcessFormatPart::Text(name.into()));
        if lower_format_value(operand, value, &debug, &mut format, process, context).is_none() {
            reject_unprintable(written, "this operand", context);
            return Some(resume);
        }
    }
    if !message.is_empty() {
        format.push(ProcessFormatPart::Text(")".into()));
    }
    process.blocks[report.0 as usize]
        .instructions
        .push(ProcessInstruction::Runtime {
            operation: ProcessRuntimeOp::Assert,
            arguments: vec![checked],
            format: Some(format),
            span,
        });
    Some(resume)
}

/// `assert_eq!` was given a value nothing can print.
fn reject_unprintable(written: &ast::Expr, what: &str, context: &LoweringContext<'_>) {
    context.rejected.borrow_mut().push(
        crate::diag::Diagnostic::error(format!("{what} has no form to print"))
            .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
            .at(ast::expr_span(written))
            .help("compare the values with `assert!`, which does not print them"),
    );
}

/// A name, a field of one, or a literal: reading it computes nothing, and so
/// cannot fail.
fn is_plain_operand(expression: &ast::Expr) -> bool {
    match expression {
        ast::Expr::Path(_) => true,
        ast::Expr::Field { base, .. } => is_plain_operand(base),
        _ => is_literal_operand(expression),
    }
}

/// A literal, which takes its type from where it stands.
fn is_literal_operand(expression: &ast::Expr) -> bool {
    match expression {
        ast::Expr::Int { .. }
        | ast::Expr::CharLit { .. }
        | ast::Expr::StrLit { .. }
        | ast::Expr::BitStrLit { .. }
        | ast::Expr::SuffixLit { .. } => true,
        ast::Expr::Unary { rhs, .. } => is_literal_operand(rhs),
        ast::Expr::Array { elems, .. } | ast::Expr::Tuple { elems, .. } => {
            elems.iter().all(is_literal_operand)
        }
        _ => false,
    }
}

/// A call of the simulation runtime for its effect (`fs::write(path, text);`)
/// with each argument computed in an instruction of its own before it: one
/// that fails stops the process there, and the effect does not happen.
fn runtime_call_arguments(
    value: ProcessValueId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
    block: ProcessBlockId,
) -> ProcessValueId {
    let mut node = context.process_ir.values[value.0 as usize].clone();
    let ProcessValueKind::ForeignCall {
        arguments,
        runtime: true,
        ..
    } = &mut node.kind
    else {
        return value;
    };
    for argument in arguments {
        if !matches!(
            context.process_ir.values[argument.0 as usize].kind,
            ProcessValueKind::Local { .. } | ProcessValueKind::Number(_)
        ) {
            *argument = cfg_calls::frame_copy(*argument, process, context, block);
        }
    }
    push_value(node.span, node.ty, node.bit_width, node.kind, context)
}

/// Inline a side-effecting, no-return Siox call into the caller's Process CFG.
///
/// Phase 1 procedures are intentionally handled at the same typed lowering
/// boundary as value-returning functions: receiver and formal parameters are
/// aliases for caller places, so assignments become ordinary canonical
/// Process writes. The existing statement lowerer handles the body, including
/// branches, loops, suspension and early returns to the caller. Recursive calls
/// remain fail-closed instead of introducing a second runtime call convention.
fn inline_process_procedure_call(
    callee: &ast::Expr,
    arguments: &[ast::Expr],
    call_span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let first_value = context.process_ir.values.len();
    let (function, receiver) = match callee {
        ast::Expr::Field { base, field, .. } => {
            let receiver = value_ref(base, process, context);
            let owner = process_method_owner(receiver, process, context);
            let function = if let Some(id) = context
                .typed
                .specialized_calls()
                .get(&ast::expr_span(callee))
            {
                context.functions.impl_method(*id)?
            } else if field.text == "index_assign" {
                let argument_input = |index: usize| {
                    arguments
                        .get(index)
                        .and_then(|argument| context.typed.expr_type(ast::expr_span(argument)))
                        .and_then(|ty| process_operator_input(ty, context))
                };
                context.functions.get_index_assignment(
                    owner,
                    argument_input(0).as_ref(),
                    argument_input(1).as_ref(),
                )?
            } else {
                context.functions.get_associated_of(owner, &field.text)?
            };
            (function, Some(receiver))
        }
        _ => (context.functions.get(callee)?, None),
    };
    let body = function.body.as_ref()?;
    if function.params.iter().any(|parameter| parameter.is_self) != receiver.is_some() {
        truncate_process_values(context, first_value);
        return None;
    }
    // A method with a result called for its effect (`s.insert(x);`) is the
    // call's value, taken and dropped. Its receiver's method is found here,
    // where the statement fallback looked it up as a plain path and left
    // an opaque runtime call (#889).
    if function.ret.is_some() {
        truncate_process_values(context, first_value);
        receiver?;
        let call = ast::Expr::Call {
            callee: Box::new(callee.clone()),
            type_args: Vec::new(),
            qualifier: None,
            args: arguments.to_vec(),
            bang: false,
            span: call_span,
        };
        let value = value_ref(&call, process, context);
        cfg_calls::frame_copy(value, process, context, block);
        return Some(block);
    }
    let parameters = function
        .params
        .iter()
        .filter(|parameter| !parameter.is_self)
        .collect::<Vec<_>>();
    if parameters.len() != arguments.len() {
        truncate_process_values(context, first_value);
        return None;
    }

    if let Some(after) = cfg_calls::run_procedure_body(
        function, callee, arguments, call_span, block, process, context,
    ) {
        return Some(after);
    }
    let mut bindings = Vec::new();
    let receiver_types = receiver
        .and_then(|receiver| process_value_type(receiver, context))
        .map_or_else(Vec::new, |applied| {
            cfg_calls::qualified_impl_arguments(function, &applied, context)
        });
    for (parameter, argument) in parameters.into_iter().zip(arguments) {
        let Some(name) = parameter.name.as_ref() else {
            truncate_process_values(context, first_value);
            return None;
        };
        let Some(definition) = context.resolved.declared(name.span) else {
            truncate_process_values(context, first_value);
            return None;
        };
        let parameter_type = parameter.ty.as_ref().and_then(|ty| {
            declared_source_type(
                ty,
                &DeclaredTypes {
                    arguments: &receiver_types,
                    ..process_declared_types(context)
                },
            )
            .filter(|ty| !matches!(ty, crate::types::Ty::Error))
            .or_else(|| process_declared_type(ty, context))
        });
        let argument = value_ref_with_type(argument, process, context, parameter_type.as_ref());
        give_literal_parameter_layout(parameter, argument, process, context);
        bindings.push((definition, argument));
    }
    let values: Vec<_> = bindings.iter().map(|(_, value)| *value).collect();
    let formals: Vec<_> = function
        .params
        .iter()
        .filter(|parameter| !parameter.is_self)
        .collect();
    for (definition, value) in cfg_calls::length_generics(
        function, &formals, &values, call_span, None, process, context,
    ) {
        if !bindings.iter().any(|(bound, _)| *bound == definition) {
            bindings.push((definition, value));
        }
    }
    let key = InlineFunctionKey::plain(function);
    if !context.enter_function(key) {
        truncate_process_values(context, first_value);
        return None;
    }

    let first_block = process.blocks.len();
    let first_local = process.locals.len();
    let first_inline = process.inline_calls.len();
    let original_block = process.blocks[block.0 as usize].clone();
    // Evaluate non-place arguments and place selectors once, before callee
    // writes or suspension. Places themselves remain aliases, so later reads
    // observe immediate local writes but not uncommitted signal writes.
    let shrinks = context.functions.shrinks_arrays_named(&function.name.text);
    let receiver = receiver.map(|value| {
        let own = match shrinks {
            true => elements::own_result(value, value, process, block, context),
            false => value,
        };
        capture_call_argument(own, context, process, block)
    });
    // `swap(arr[0..1], arr[2..3])`: a slice of an unpacked array has no
    // element place to alias, so the parameter is a copy, written back
    // element by element when the call returns (#446).
    let mut write_backs = Vec::new();
    for (name, value) in &mut bindings {
        if shrinks {
            *value = elements::own_result(*value, *value, process, block, context);
        }
        if let Some(back) = unpacked_slice_argument(*value, context) {
            let copy = capture_into_local(*value, context, process, block);
            write_backs.push((back, copy));
            *value = copy;
            continue;
        }
        let parameter = function.params.iter().find(|parameter| {
            parameter
                .name
                .as_ref()
                .and_then(|n| context.resolved.declared(n.span))
                == Some(*name)
        });
        // Fixed text for a parameter the receiver binds to `String`
        // (`q.push_front("w")`) is stored as one, a fresh string it owns.
        let converted = match parameter {
            Some(parameter) => cfg_calls::text_for_string_parameter(
                function, parameter, *value, receiver, process, context,
            ),
            None => *value,
        };
        let owned = converted != *value;
        *value = converted;
        let written = function_writes_parameter(function, parameter) || owned;
        if !written {
            *value = ranges::declared(
                *value,
                parameter.and_then(|p| p.ty.as_ref()),
                process,
                context,
            );
        }
        *value = capture_parameter_argument(*value, written, context, process, block);
    }
    let bindings = bindings.into_iter().collect();
    let resume = process.push_block();
    let previous_scope = context.inline_scope;
    let scope = begin_inline_call(function, call_span, receiver, &bindings, process, context);
    let entry = process.push_block();
    process.blocks[block.0 as usize].terminator = ProcessTerminator::Goto(entry);
    context.value_bindings.push(bindings);
    context.inline_self_values.push(receiver);
    context.inline_return_types.push(None);
    context.inline_return_blocks.push((resume, None));
    let tail = lower_statements(&body.stmts, context, process, entry);
    finish_inline_call(scope, entry, first_local, process);
    context.inline_scope = previous_scope;
    context.inline_return_blocks.pop();
    context.inline_return_types.pop();
    context.inline_self_values.pop();
    context.value_bindings.pop();
    context.inline_functions.remove(&key);

    // A recursive/unknown statement call anywhere in this inline must fail
    // before its entry captures or earlier callee effects can run. Restore
    // only the caller block and newly appended frames, not the whole process.
    let unsupported = |instruction: &ProcessInstruction| {
        matches!(
            instruction,
            ProcessInstruction::Runtime {
                operation: ProcessRuntimeOp::Call(_),
                ..
            }
        )
    };
    if process.blocks[block.0 as usize].instructions[original_block.instructions.len()..]
        .iter()
        .any(unsupported)
        || process.blocks[first_block..]
            .iter()
            .any(|block| block.instructions.iter().any(unsupported))
    {
        process.blocks.truncate(first_block);
        process.locals.truncate(first_local);
        process.inline_calls.truncate(first_inline);
        process.blocks[block.0 as usize] = original_block;
        truncate_process_values(context, first_value);
        return None;
    }
    if let Some(tail) = tail {
        process.blocks[tail.0 as usize].terminator = ProcessTerminator::Goto(resume);
    }
    for ((places, semantics), copy) in write_backs {
        let copied = process_value_source_layout(copy, context.process_ir)
            .and_then(SourceLayout::index_range)
            .map(|range| crate::ir::loop_range(range.left, range.right))
            .unwrap_or_default();
        for (target, from) in places.into_iter().zip(copied) {
            let node = context.process_ir.values[target.0 as usize].clone();
            let layout = context.process_ir.value_layouts[target.0 as usize].clone();
            let index = push_value(
                node.span,
                Some(crate::types::Ty::Integer),
                Some(64),
                ProcessValueKind::Number(ProcessNumber::Integer(vec![from as u64])),
                context,
            );
            let value = push_value(
                node.span,
                node.ty.clone(),
                node.bit_width,
                ProcessValueKind::Index { base: copy, index },
                context,
            );
            context.process_ir.value_layouts[value.0 as usize] = layout;
            process.blocks[resume.0 as usize]
                .instructions
                .push(ProcessInstruction::Assign {
                    semantics,
                    driver_context: None,
                    target,
                    value,
                    span: node.span,
                });
        }
    }
    Some(resume)
}

/// A slice of an unpacked array place passed to a procedure (`arr[0..1]` of
/// an `integer[4]`): lowered as its element reads (`[arr[0], arr[1]]`), each
/// itself a place. Those places, in order, and how they are assigned.
fn unpacked_slice_argument(
    value: ProcessValueId,
    context: &LoweringContext<'_>,
) -> Option<(Vec<ProcessValueId>, ProcessAssignment)> {
    let ProcessValueKind::Array(elements) = &context.process_ir.values[value.0 as usize].kind
    else {
        return None;
    };
    let mut semantics = None;
    for element in elements {
        let ProcessValueKind::Index { base, .. } =
            context.process_ir.values[element.0 as usize].kind
        else {
            return None;
        };
        semantics = Some(process_place_assignment(base, context.process_ir)?);
    }
    Some((elements.clone(), semantics?))
}

fn begin_inline_call(
    function: &ast::FnDecl,
    call: crate::diag::Span,
    receiver: Option<ProcessValueId>,
    bindings: &std::collections::HashMap<crate::resolve::DefId, ProcessValueId>,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> u32 {
    let id = process.inline_calls.len() as u32;
    let name = context
        .resolved
        .declared(function.name.span)
        .and_then(|definition| context.resolved.qualified_name(definition))
        .unwrap_or_else(|| function.name.text.clone());
    process.inline_calls.push(crate::ir::ProcessInlineCall {
        parent: context.inline_scope,
        name,
        function: function.span,
        call,
        parameters: function
            .params
            .iter()
            .filter_map(|parameter| {
                let (name, value) = if parameter.is_self {
                    ("self".into(), receiver?)
                } else {
                    let name = parameter.name.as_ref()?;
                    (
                        name.text.clone(),
                        *bindings.get(&context.resolved.declared(name.span)?)?,
                    )
                };
                Some(crate::ir::ProcessInlineParameter {
                    name,
                    value,
                    span: parameter.span,
                })
            })
            .collect(),
        result: None,
        blocks: Vec::new(),
        locals: process.locals.len() as u32..process.locals.len() as u32,
    });
    context.inline_scope = Some(id);
    id
}

fn finish_inline_call(
    scope: u32,
    entry: ProcessBlockId,
    first_local: usize,
    process: &mut ProcessCfg,
) {
    let call = &mut process.inline_calls[scope as usize];
    call.blocks.push(entry.0..process.blocks.len() as u32);
    call.locals = first_local as u32..process.locals.len() as u32;
}

/// Keep a call's evaluation boundary in ordinary Process locals. Dynamic
/// selectors must survive CFG/cache boundaries without retargeting a place;
/// computed arguments must not repeat foreign calls or mutable reads.
fn capture_process_argument(
    value: ProcessValueId,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> ProcessValueId {
    let is_place = |id: ProcessValueId, context: &LoweringContext<'_>| {
        process_place_assignment(id, context.process_ir).is_some()
            || runtime_element_place(id, context).is_some()
    };
    let node = context.process_ir.values[value.0 as usize].clone();
    let kind = match node.kind {
        ProcessValueKind::Local { .. }
        | ProcessValueKind::Storage(_)
        | ProcessValueKind::Signal {
            state: ProcessSignalState::Current,
            ..
        }
        | ProcessValueKind::Number(_)
        | ProcessValueKind::BitString { .. }
        | ProcessValueKind::Char(_)
        | ProcessValueKind::String(_)
        | ProcessValueKind::Default => return value,
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::StringIndex,
            ref arguments,
        } if arguments.len() == 2
            && runtime_array_element(process_value_type(arguments[0], context).as_ref())
                .is_some() =>
        {
            let handle = capture_process_argument(arguments[0], context, process, block);
            let index = capture_process_operand(arguments[1], context, process, block);
            ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::StringIndex,
                arguments: vec![handle, index],
            }
        }
        ProcessValueKind::Field { base, field } if is_place(base, context) => {
            ProcessValueKind::Field {
                base: capture_process_argument(base, context, process, block),
                field,
            }
        }
        ProcessValueKind::Index { base, index } if is_place(base, context) => {
            ProcessValueKind::Index {
                base: capture_process_argument(base, context, process, block),
                index: capture_process_operand(index, context, process, block),
            }
        }
        ProcessValueKind::PackedSlice { base, left, right } if is_place(base, context) => {
            ProcessValueKind::PackedSlice {
                base: capture_process_argument(base, context, process, block),
                left,
                right,
            }
        }
        ProcessValueKind::Concat(parts) if is_place(value, context) => ProcessValueKind::Concat(
            parts
                .into_iter()
                .map(|part| capture_process_argument(part, context, process, block))
                .collect(),
        ),
        _ => return capture_process_operand(value, context, process, block),
    };
    let layout = context.process_ir.value_layouts[value.0 as usize].clone();
    let id = push_value(node.span, node.ty, node.bit_width, kind, context);
    if layout.is_some() {
        context.process_ir.value_layouts[id.0 as usize] = layout;
    }
    id
}

/// The type of `value` when it is a runtime array, whose elements a call may
/// take out where they are.
fn shrinkable(
    value: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    let element = store_element_type(value, process, context)?;
    (!matches!(element, crate::types::Ty::Char)).then(|| runtime_array_of(&element))
}

/// [`capture_process_operand`] of `value`, read before the calls in `later`: an
/// array one of them takes elements out of is what it was.
fn capture_before(
    value: ProcessValueId,
    later: &[ProcessValueId],
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> ProcessValueId {
    let mut value = value;
    if let Some(ty) = shrinkable(value, process, context) {
        let mut pending = later.to_vec();
        let mut shrinks = false;
        while let (Some(next), false) = (pending.pop(), shrinks) {
            let kind = &context.process_ir.values[next.0 as usize].kind;
            if let ProcessValueKind::Call { callee, .. } = kind {
                shrinks = match &context.process_ir.values[callee.0 as usize].kind {
                    ProcessValueKind::Field { field, .. } => {
                        context.functions.shrinks_arrays_named(field)
                    }
                    ProcessValueKind::Associated { name, .. } => {
                        context.functions.shrinks_arrays_named(name)
                    }
                    ProcessValueKind::Definition(definition) => (context.functions)
                        .get_definition(*definition)
                        .is_some_and(|it| context.functions.shrinks_arrays_named(&it.name.text)),
                    _ => false,
                };
            }
            pending.extend(crate::ir::process_value_dependencies(kind));
        }
        if shrinks {
            value = runtime_array_copy(value, Some(&ty), context);
        }
    }
    capture_process_operand(value, context, process, block)
}

fn capture_process_operand(
    value: ProcessValueId,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> ProcessValueId {
    let node = context.process_ir.values[value.0 as usize].clone();
    if matches!(
        node.kind,
        ProcessValueKind::Number(_)
            | ProcessValueKind::BitString { .. }
            | ProcessValueKind::Char(_)
            | ProcessValueKind::String(_)
            | ProcessValueKind::Default
    ) {
        return value;
    }
    // A computed constant (`0 - 128`) reads nothing a call could change, so
    // it needs no snapshot; captured, its local took a layout it did not fit
    // beside a metavalue comparison (#709).
    if arena_constant_integer(value, &context.process_ir.values).is_some() {
        return value;
    }
    capture_into_local(value, context, process, block)
}

/// A call's argument or receiver: as [`capture_process_argument`], but a
/// constant gets a local too, since the callee may write its parameter
/// (`inc(5)` with `x = x + 1`, `Counter::default().bumped()`) and a constant
/// is no place (#378).
/// Whether `function`'s body assigns its parameter `parameter` (`s = ..`,
/// `s[0] = ..`), anywhere.
fn function_writes_parameter(function: &ast::FnDecl, parameter: Option<&ast::FnParam>) -> bool {
    fn root(target: &ast::Expr) -> Option<&str> {
        match target {
            ast::Expr::Path(path) => match path.segments.as_slice() {
                [name] => Some(name.text.as_str()),
                _ => None,
            },
            ast::Expr::Index { base, .. } | ast::Expr::Field { base, .. } => root(base),
            _ => None,
        }
    }
    fn writes(statements: &[Stmt], name: &str) -> bool {
        statements.iter().any(|statement| match statement {
            Stmt::Assign { target, .. } => root(target) == Some(name),
            Stmt::If(chain) => {
                let mut link = Some(chain);
                let mut found = false;
                while let Some(current) = link.take() {
                    found |= writes(&current.then.stmts, name);
                    match current.else_.as_deref() {
                        Some(ast::ElseBranch::Block(block)) => found |= writes(&block.stmts, name),
                        Some(ast::ElseBranch::If(nested)) => link = Some(nested),
                        None => {}
                    }
                }
                found
            }
            Stmt::Match(m) => m.arms.iter().any(|arm| writes(&arm.body.stmts, name)),
            Stmt::For { body, .. } | Stmt::While { body, .. } => writes(&body.stmts, name),
            _ => false,
        })
    }
    let (Some(parameter), Some(body)) = (parameter, function.body.as_ref()) else {
        return false;
    };
    parameter
        .name
        .as_ref()
        .is_some_and(|name| writes(&body.stmts, &name.text))
}

/// `argument` bound to `parameter`, captured as [`capture_call_argument`]
/// does. A string literal for a parameter the callee writes is first a
/// local of its own, sized by its text as `let s: string = "hello";` makes
/// one: kept as the literal, the callee's write targeted a constant and
/// native code generation failed (#628). A callee that only reads it keeps
/// the literal, as it always has.
/// Write a struct literal into `base` field by field, as `layout_fields`
/// lays it out: a generic struct's construct has no field types of its own
/// (#196, #412), and a nested literal is written the same way (#408).
/// The elements of `let s: F = F([e0, e1, ..])` when `F` is a packed vector
/// over an encoded enum, a plain one's encoding synthesized (#561); a
/// bit-character array keeps its spelled-string path.
/// The family literals inside a statement's own expressions that are not
/// lifted yet: each one's span, family type and literal. A literal that is a
/// whole `let` or assignment value is written in place already; a `while`
/// condition is read on every iteration, so it is left alone, as are nested
/// blocks, which lower their own statements.
fn family_literals_in(
    statement: &Stmt,
    context: &LoweringContext<'_>,
) -> Vec<(crate::diag::Span, ast::Type, ast::Expr)> {
    let mut roots: Vec<&ast::Expr> = Vec::new();
    match statement {
        Stmt::Let(declaration) => {
            if let Some(value) = &declaration.value {
                match value {
                    ast::Expr::Call { args, .. }
                        if packed_enum_elements(value, context).is_some() =>
                    {
                        roots.extend(args.iter());
                    }
                    _ => roots.push(value),
                }
            }
        }
        Stmt::Assign { target, value, .. } => {
            roots.push(target);
            match value {
                ast::Expr::Call { args, .. } if packed_enum_elements(value, context).is_some() => {
                    roots.extend(args.iter());
                }
                _ => roots.push(value),
            }
        }
        Stmt::Expr(value)
        | Stmt::Return {
            value: Some(value), ..
        } => roots.push(value),
        Stmt::If(chain) => roots.push(&chain.cond),
        Stmt::Match(chain) => roots.push(&chain.scrutinee),
        _ => {}
    }
    let mut found = Vec::new();
    for root in roots {
        crate::syntax::walk::walk_expr(&mut root.clone(), &mut |e| {
            let ast::Expr::Call { callee, span, .. } = &*e else {
                return true;
            };
            if context.family_locals.contains_key(span)
                || packed_enum_elements(e, context).is_none()
            {
                return true;
            }
            let ty = match callee.as_ref() {
                ast::Expr::Path(path) => ast::Type::Path(path.clone()),
                ast::Expr::Index { base, index, span } => match base.as_ref() {
                    ast::Expr::Path(path) => ast::Type::Indexed {
                        base: Box::new(ast::Type::Path(path.clone())),
                        index: Some(index.clone()),
                        vector: true,
                        span: *span,
                    },
                    _ => return true,
                },
                _ => return true,
            };
            found.push((*span, ty, e.clone()));
            false
        });
    }
    found
}

/// Write a family literal's elements into the vector `base` names: element
/// `k` at label `low + k`, each through its own `Index` place, as `s[k] = ..`
/// lowers.
fn write_family_elements(
    base: impl Fn(&mut ProcessCfg, &mut LoweringContext<'_>) -> Option<ProcessValueId>,
    low: i64,
    elements: &[ast::Expr],
    process: &mut ProcessCfg,
    block: ProcessBlockId,
    context: &mut LoweringContext<'_>,
) -> Option<()> {
    for (position, element) in elements.iter().enumerate() {
        let span = ast::expr_span(element);
        let base = base(process, context)?;
        // A literal the checker left untyped (`'1'` of `Bits(['1', ..])`)
        // takes the vector's element type, not `Char`'s.
        let element_type = context.typed.expr_type(span).cloned().or_else(|| {
            match &context.process_ir.values.get(base.0 as usize)?.ty {
                Some(crate::types::Ty::Array { elem, .. }) => Some(elem.as_ref().clone()),
                _ => None,
            }
        });
        let index = push_value(
            span,
            Some(crate::types::Ty::Integer),
            Some(64),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![(low + position as i64) as u64])),
            context,
        );
        let value = value_ref_with_type(element, process, context, element_type.as_ref());
        let width = context.process_ir.values[value.0 as usize].bit_width;
        let place = push_value(
            span,
            element_type,
            width,
            ProcessValueKind::Index { base, index },
            context,
        );
        let semantics = process_place_assignment(place, context.process_ir)?;
        process.blocks[block.0 as usize]
            .instructions
            .push(ProcessInstruction::Assign {
                semantics,
                driver_context: None,
                target: place,
                value,
                span,
            });
    }
    Some(())
}

/// Whether `family` is a newtype over a sized array (`struct
/// States([State; 3]);`), which indexes as that array does, rather than a
/// vector family whose width a use gives (`unsigned<8>`).
fn sized_array_family(family: DefId, context: &LoweringContext<'_>) -> bool {
    context
        .functions
        .declarations()
        .structure(family)
        .and_then(|declaration| declaration.base.as_ref())
        .and_then(|base| context.functions.declarations().array_representation(base))
        .is_some_and(|ty| {
            matches!(
                ty.as_ref(),
                ast::Type::Indexed {
                    index: Some(_),
                    vector: false,
                    ..
                }
            )
        })
}

fn packed_enum_elements<'d>(
    value: &'d ast::Expr,
    context: &LoweringContext<'_>,
) -> Option<&'d [ast::Expr]> {
    let ast::Expr::Call { callee, args, .. } = value else {
        return None;
    };
    // `States([..])`, or an indexed unsized family `States[3]([..])` (#774).
    let path = match callee.as_ref() {
        ast::Expr::Path(path) => path,
        ast::Expr::Index { base, .. } => match base.as_ref() {
            ast::Expr::Path(path) => path,
            _ => return None,
        },
        _ => return None,
    };
    let [ast::Expr::Array { elems, .. }] = args.as_slice() else {
        return None;
    };
    if elems.is_empty() {
        return None;
    }
    let definition = context.resolved.resolved(path.span)?;
    let element = context.design.array_element_of_family.get(&definition)?;
    context
        .design
        .logic_encodings
        .contains_key(element)
        .then_some(elems.as_slice())
}

fn assign_construct_fields(
    base: ProcessValueId,
    fields: &[crate::ir::LayoutField],
    args: &[ast::ConnectArg],
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<()> {
    for arg in args {
        let (Some(field), Some(value)) = (&arg.field, &arg.value) else {
            continue;
        };
        let field_layout = fields.iter().find(|f| f.name == field.text)?.layout.clone();
        let field_type = process_type_from_layout(&field_layout, context.functions);
        let place = push_value(
            arg.span,
            field_type.clone(),
            field_layout.field_width(),
            ProcessValueKind::Field {
                base,
                field: field.text.clone(),
            },
            context,
        );
        context.process_ir.value_layouts[place.0 as usize] = Some(field_layout.clone());
        // A struct literal nested in one (`(Node { .data = [10, 20]
        // }, 3)` of `(Node<unsigned<8>, 2>, integer)`) is written
        // field by field into its place as well: lowered whole, its
        // generic fields had no types, and `[10, 20]` no width (#408).
        if let (
            ast::Expr::Construct {
                args: inner,
                spread: None,
                ..
            },
            LayoutKind::Struct {
                fields: inner_fields,
                ..
            },
        ) = (value, &field_layout.kind)
        {
            if !inner.is_empty()
                && inner
                    .iter()
                    .all(|arg| arg.field.is_some() && arg.value.is_some())
            {
                assign_construct_fields(place, inner_fields, inner, context, process, block)?;
                continue;
            }
        }
        let value = value_ref_with_type(value, process, context, field_type.as_ref());
        // A fixed value for a runtime field (`(42, "hello")` of `(integer,
        // String)`) becomes a runtime one, as a `let` of it does (#440).
        let value = if matches!(
            &field_type,
            Some(crate::types::Ty::Array {
                len: 0,
                family: None,
                ..
            })
        ) && (is_store(&field_layout)
            || !process_value_is_runtime_string(value, process, context))
        {
            runtime_array_copy(value, field_type.as_ref(), context)
        } else {
            value
        };
        // A struct literal for a generic field (`.inner = Packet {
        // .data = 42 }` of `Outer<Packet<8>>`) takes the field's
        // concrete layout: its own type, rebuilt from the layout,
        // lost `<8>`, and the literal had no width (#412).
        // So does one a call makes (`.o = None` of an `Option<integer>`).
        let mut made = vec![value];
        while let ProcessValueKind::InlineCall { operand, .. } =
            context.process_ir.values[made[made.len() - 1].0 as usize].kind
        {
            made.push(operand);
        }
        if matches!(
            context.process_ir.values[made[made.len() - 1].0 as usize].kind,
            ProcessValueKind::Construct { .. }
        ) && matches!(field_layout.kind, LayoutKind::Struct { .. })
        {
            for value in made {
                let index = value.0 as usize;
                if context.process_ir.values[index].bit_width.is_none() {
                    context.process_ir.values[index].bit_width = field_layout.packed_width();
                    context.process_ir.value_layouts[index] = Some(field_layout.clone());
                }
            }
        }
        let value = ranges::laid_out(value, &field_layout, process, context);
        let semantics = process_place_assignment(place, context.process_ir)?;
        process.blocks[block.0 as usize]
            .instructions
            .push(ProcessInstruction::Assign {
                semantics,
                driver_context: None,
                target: place,
                value,
                span: arg.span,
            });
        copy_store_fields(place, &field_layout, arg.span, process, block, context);
    }
    Some(())
}

fn capture_parameter_argument(
    argument: ProcessValueId,
    written: bool,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> ProcessValueId {
    let length = match &context.process_ir.values[argument.0 as usize].kind {
        _ if !written => None,
        ProcessValueKind::String(text) if !text.is_empty() => {
            u32::try_from(text.chars().count()).ok()
        }
        _ => None,
    };
    if let Some(len) = length {
        let sized = crate::types::Ty::Array {
            elem: Box::new(crate::types::Ty::Char),
            len,
            family: None,
            low: 0,
        };
        let span = context.process_ir.values[argument.0 as usize].span;
        let layout = process_layout_for_type(&sized, span, context);
        let node = &mut context.process_ir.values[argument.0 as usize];
        node.ty = Some(sized);
        node.bit_width = Some(len * 32);
        context.process_ir.value_layouts[argument.0 as usize] = layout;
        return capture_into_local(argument, context, process, block);
    }
    capture_call_argument(argument, context, process, block)
}

fn capture_call_argument(
    value: ProcessValueId,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> ProcessValueId {
    // ponytail: a string literal stays a constant, since a call local
    // initialized from one does not lower yet; a callee writing a string
    // parameter passed as a literal still fails as #378 did.
    let constant = matches!(
        context.process_ir.values[value.0 as usize].kind,
        ProcessValueKind::Number(_)
            | ProcessValueKind::BitString { .. }
            | ProcessValueKind::Char(_)
            | ProcessValueKind::Default
    );
    if constant {
        capture_into_local(value, context, process, block)
    } else {
        capture_process_argument(value, context, process, block)
    }
}

/// Declare a call local initialized to `value` and read it back.
fn capture_into_local(
    value: ProcessValueId,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> ProcessValueId {
    let node = context.process_ir.values[value.0 as usize].clone();
    let local = ProcessLocalId(process.locals.len() as u32);
    // A checked runtime index is the label it passed with, a plain word: as
    // the index's own `unsigned<2>` it needed metavalue planes it has none
    // of, and `swap(arr[i], arr[j])` did not lower (#348).
    let checked = matches!(node.kind, ProcessValueKind::CheckedIndex { .. });
    let layout = process_value_source_layout(value, context.process_ir)
        .cloned()
        .or_else(|| {
            node.ty
                .as_ref()
                .and_then(|ty| process_layout_for_type(ty, node.span, context))
        })
        .filter(|_| !checked);
    // A kernel integer wider than its word (`x << 6` keeps the operand's
    // bits) wraps to the word it is captured as, as any `integer` does.
    let word = layout.as_ref().and_then(SourceLayout::packed_width);
    let (value, width) = match (word, node.bit_width) {
        (Some(word), Some(width))
            if width > word && matches!(node.ty, Some(crate::types::Ty::Integer)) =>
        {
            let narrowed = push_value(
                node.span,
                node.ty.clone(),
                Some(word),
                ProcessValueKind::RawResize { operand: value },
                context,
            );
            context.process_ir.value_layouts[narrowed.0 as usize] = layout.clone();
            (narrowed, Some(word))
        }
        _ => (value, node.bit_width),
    };
    process.locals.push(ProcessLocal {
        id: local,
        name: format!("<call:{}>", local.0),
        source: None,
        span: node.span,
        scope: None,
        ty: node.ty.clone(),
        layout: layout.clone(),
        known: false,
    });
    process.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Declare {
            local,
            initializer: Some(value),
            span: node.span,
        });
    let id = push_value(
        node.span,
        node.ty,
        width,
        ProcessValueKind::Local {
            process: process.id,
            local,
        },
        context,
    );
    context.process_ir.value_layouts[id.0 as usize] = layout;
    id
}

fn lower_process_format(
    operation: &ProcessRuntimeOp,
    arguments: &[ast::Expr],
    lowered: &[ProcessValueId],
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<Vec<ProcessFormatPart>> {
    let message_index = match operation {
        ProcessRuntimeOp::Print => 0,
        ProcessRuntimeOp::Assert | ProcessRuntimeOp::Warn => 1,
        ProcessRuntimeOp::Seed | ProcessRuntimeOp::Call(_) => return None,
    };
    let ast::Expr::StrLit { text, .. } = arguments.get(message_index)? else {
        return None;
    };
    let mut values = arguments.iter().zip(lowered).skip(message_index + 1);
    let mut parts = Vec::new();
    for part in crate::syntax::format::parts(text) {
        match part {
            crate::syntax::format::FormatPart::Text(text) => {
                parts.push(ProcessFormatPart::Text(text));
            }
            crate::syntax::format::FormatPart::Placeholder(spec) => {
                let (expression, value) = values.next()?;
                lower_format_value(
                    Some(expression),
                    *value,
                    &spec,
                    &mut parts,
                    process,
                    context,
                )?;
            }
        }
    }
    Some(parts)
}

/// Append the parts that print `value` with `spec`. A width wraps the whole
/// output in `Open`/`Close`; numbers sit right by default, everything else
/// left, as in Rust. `expression` is the source argument, when there is one;
/// a field or element printed inside a composite has none.
fn lower_format_value(
    expression: Option<&ast::Expr>,
    value: ProcessValueId,
    spec: &crate::syntax::format::FormatSpec,
    parts: &mut Vec<ProcessFormatPart>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<()> {
    // A runtime array prints as `[a, b]` (vec phase 4, #439, #646): the
    // runtime renders its elements to a runtime string, printed as one.
    let debug = spec.kind == crate::syntax::format::FormatKind::Debug;
    if let Some(text) = runtime_array_text(expression, value, debug, context) {
        let mut plain = spec.clone();
        plain.kind = crate::syntax::format::FormatKind::Display;
        return lower_format_value(None, text, &plain, parts, process, context);
    }
    // A DUT's aggregate port read directly (`print!("{}", dut.z)`) is its
    // signals, untyped: take the checked type, as a `let` copy would.
    // Its layout too, which a `Logic[4]` port needs to print as symbols.
    if let Some(expression) = expression {
        let ty = process_value_type(value, context).or_else(|| {
            context
                .typed
                .expr_type(ast::expr_span(expression))
                .filter(|ty| !matches!(ty, crate::types::Ty::Error))
                .cloned()
        });
        let signals = matches!(
            context.process_ir.values[value.0 as usize].kind,
            ProcessValueKind::Signal { .. }
        );
        if let Some(ty) = ty.filter(|_| signals) {
            let span = ast::expr_span(expression);
            // Only an aggregate's: a scalar's (a ranged `integer<0..15>`,
            // 4 bits) would contradict the 64-bit word the read carries.
            if context.process_ir.value_layouts[value.0 as usize].is_none() {
                context.process_ir.value_layouts[value.0 as usize] =
                    process_aggregate_layout_for_type(&ty, span, context);
            }
            context.process_ir.values[value.0 as usize]
                .ty
                .get_or_insert(ty);
        }
    }
    let layout = operand_source_layout(value, process, context);
    // `-> [Char]` text with no fixed shape (`pick(b)` returning `"ab"` or
    // `"xyz"`) is runtime text, as a `let` of it is: each arm becomes a
    // runtime string. Printed directly, it had no layout and did not lower.
    if let Some(
        text @ crate::types::Ty::Array {
            elem,
            len: 0,
            family: None,
            ..
        },
    ) = expression.and_then(|expression| context.typed.expr_type(ast::expr_span(expression)))
    {
        if layout.is_none() && matches!(elem.as_ref(), crate::types::Ty::Char) {
            let text = text.clone();
            let handle = runtime_array_copy(value, Some(&text), context);
            if handle != value {
                return lower_format_value(None, handle, spec, parts, process, context);
            }
        }
    }
    let debug = spec.kind == crate::syntax::format::FormatKind::Debug;
    // `{:?}` is the built-in form, whatever `Display` says.
    let display = (!debug).then(|| display_function(value, context)).flatten();
    let composite = display.is_some()
        || layout
            .as_ref()
            .is_some_and(|layout| is_composite_layout(layout, context.functions));
    let kind = if composite {
        None
    } else {
        Some(match expression {
            Some(expression) => process_display_kind(expression, value, context)?,
            None => process_value_type(value, context)
                .and_then(|ty| process_display_kind_for_type(&ty, context))?,
        })
    };
    // A number-format family (`float`, `ufixed`) is a number even when its
    // `Display` writes it: it sits right in a width.
    let numeric = matches!(
        kind,
        Some(ProcessDisplayKind::Unsigned | ProcessDisplayKind::Signed | ProcessDisplayKind::Real)
    ) || display.is_some()
        && matches!(
            layout.as_ref().map(|layout| &layout.kind),
            Some(LayoutKind::Packed { .. })
        );
    if let Some(width) = spec.width {
        parts.push(ProcessFormatPart::Open {
            fill: spec.fill,
            align: spec.align.unwrap_or(if numeric {
                crate::syntax::format::FormatAlign::Right
            } else {
                crate::syntax::format::FormatAlign::Left
            }),
            width,
            zero: spec.zero && numeric,
        });
    }
    match (kind, layout) {
        _ if display.is_some() => {
            lower_format_display(value, display?, &spec.numeric(), parts, process, context)?
        }
        (Some(kind), _) => {
            // Rust's `Debug` quotes text: `"hi"`, `'a'`.
            let quote = match kind {
                ProcessDisplayKind::String if debug => Some("\""),
                ProcessDisplayKind::Character if debug => Some("'"),
                _ => None,
            };
            parts.extend(quote.map(|quote| ProcessFormatPart::Text(quote.to_owned())));
            parts.push(ProcessFormatPart::Value {
                value,
                kind,
                spec: spec.numeric(),
            });
            parts.extend(quote.map(|quote| ProcessFormatPart::Text(quote.to_owned())));
        }
        (None, Some(layout)) => {
            lower_format_composite(value, &layout, &spec.numeric(), parts, process, context)?
        }
        (None, None) => return None,
    }
    if spec.width.is_some() {
        parts.push(ProcessFormatPart::Close);
    }
    Some(())
}

/// The `Display::fmt` a value's type implements: a method `fmt(self, f:
/// Formatter)` with a body.
fn display_function<'a>(
    value: ProcessValueId,
    context: &LoweringContext<'a>,
) -> Option<&'a ast::FnDecl> {
    let ty = process_value_type(value, context)?;
    let owner = process_impl_owner(&ty, context)?;
    let function = context.functions.get_associated_of(Some(owner), "fmt")?;
    let formatter = function
        .params
        .iter()
        .find(|parameter| !parameter.is_self)
        .and_then(|parameter| parameter.ty.as_ref());
    let takes_formatter = formatter.is_some_and(|ty| {
        let declared = context.functions.declarations().scalar_type_id(ty);
        declared.is_some() && declared == context.resolved.lang("formatter")
    });
    (takes_formatter && function.body.is_some() && function.ret.is_none()).then_some(function)
}

/// Expand a `Display::fmt` body into format parts: each `write!` appends its
/// text and values, with `self` bound to `value`; `let`s bind as in any
/// inlined body. A plain `{}` inside takes the caller's numeric `spec`.
fn lower_format_display(
    value: ProcessValueId,
    function: &ast::FnDecl,
    spec: &crate::syntax::format::FormatSpec,
    parts: &mut Vec<ProcessFormatPart>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<()> {
    // A `fmt` that prints its own type would expand forever.
    let key = InlineFunctionKey::plain(function);
    if !context.enter_function(key) {
        return None;
    }
    context.inline_self_values.push(Some(value));
    context
        .value_bindings
        .push(std::collections::HashMap::new());
    let mut expanded = Some(());
    for statement in &function.body.as_ref()?.stmts {
        let done = match statement {
            Stmt::Let(declaration) => (|| {
                let declared = declaration
                    .ty
                    .as_ref()
                    .and_then(|ty| process_declared_type(ty, context));
                // `let s: string = if .. { "pos" } else { "neg" }` is the
                // `Char[3]` the checker binds `s` to: as a runtime string
                // its conversion had no block here to run in and printed
                // empty (#729).
                let fixed = context
                    .typed
                    .expr_type(ast::expr_span(declaration.value.as_ref()?))
                    .filter(|ty| {
                        matches!(ty, crate::types::Ty::Array { elem, len, family: None, .. }
                            if *len > 0 && matches!(elem.as_ref(), crate::types::Ty::Char))
                    })
                    .cloned();
                let runtime_string = matches!(&declared,
                    Some(crate::types::Ty::Array { elem, len: 0, family: None, .. })
                        if matches!(elem.as_ref(), crate::types::Ty::Char));
                let declared = if runtime_string {
                    fixed.or(declared)
                } else {
                    declared
                };
                let bound = value_ref_with_type(
                    declaration.value.as_ref()?,
                    process,
                    context,
                    declared.as_ref(),
                );
                let definition = context.resolved.declared(declaration.name.span)?;
                context.value_bindings.last_mut()?.insert(definition, bound);
                Some(())
            })(),
            Stmt::Expr(ast::Expr::Call {
                callee,
                args,
                bang: true,
                ..
            }) if matches!(callee.as_ref(), ast::Expr::Path(path) if path_name(path) == "write") => {
                lower_format_write(args, spec, parts, process, context)
            }
            _ => None,
        };
        if done.is_none() {
            expanded = None;
            break;
        }
    }
    context.value_bindings.pop();
    context.inline_self_values.pop();
    context.inline_functions.remove(&key);
    expanded
}

/// One `write!(f, "text {}", args)` inside a `Display::fmt`.
fn lower_format_write(
    args: &[ast::Expr],
    inherited: &crate::syntax::format::FormatSpec,
    parts: &mut Vec<ProcessFormatPart>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<()> {
    let ast::Expr::StrLit { text, .. } = args.get(1)? else {
        return None;
    };
    let mut values = args.iter().skip(2);
    for part in crate::syntax::format::parts(text) {
        match part {
            crate::syntax::format::FormatPart::Text(text) => {
                parts.push(ProcessFormatPart::Text(text));
            }
            crate::syntax::format::FormatPart::Placeholder(own) => {
                let expression = values.next()?;
                let value = value_ref(expression, process, context);
                let spec = if own.is_plain() {
                    inherited.clone()
                } else {
                    own
                };
                lower_format_value(Some(expression), value, &spec, parts, process, context)?;
            }
        }
    }
    Some(())
}

/// Whether a value of this layout prints as its parts rather than as one
/// number: a struct or view, an array, or a vector of logic symbols. The
/// integer words (`unsigned`, `signed`, by their lang roles) stay numbers.
fn is_composite_layout(
    layout: &crate::ir::SourceLayout,
    functions: &crate::ir::FunctionIndex<'_>,
) -> bool {
    // An array of vectors or structs prints as its elements, one signal or not.
    if layout.composite_element().is_some() {
        return true;
    }
    match &layout.kind {
        // A `Char` array is a string, printed as text.
        LayoutKind::Array { element, .. } => !matches!(
            element.kind,
            LayoutKind::Scalar {
                domain: crate::ir::ScalarDomain::Character,
                ..
            }
        ),
        LayoutKind::Struct { .. } => true,
        LayoutKind::Packed {
            owner,
            element_enum,
            ..
        } => {
            element_enum.is_some()
                && owner.is_none_or(|family| integer_word_signedness(family, functions).is_none())
        }
        _ => false,
    }
}

/// Print a composite value, Rust `Debug` style: `Name { field: value, .. }`
/// for a struct or view, `(a, b)` for a tuple, `[a, b]` for an array, and a
/// logic vector's symbols in declared order (`01XZ`). Numeric leaves inside
/// take `spec`.
/// A sum type's text (`syntax::sum` lays one out as a `tag` of its
/// `Name__Tag` enum, then `Variant_field` for each variant's fields): a
/// runtime string chosen by the tag, each variant's formatted from its own
/// fields. `None` for any other layout.
fn sum_type_text(
    value: ProcessValueId,
    layout: &crate::ir::SourceLayout,
    spec: &crate::syntax::format::FormatSpec,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let LayoutKind::Struct {
        fields, view: None, ..
    } = &layout.kind
    else {
        return None;
    };
    let tag = fields.first().filter(|field| field.name == "tag")?;
    let LayoutKind::Scalar {
        domain: crate::ir::ScalarDomain::Enum(key),
        ..
    } = &tag.layout.kind
    else {
        return None;
    };
    if !layout.is_overlay() {
        return None;
    }
    let mut variants: Vec<(u64, String)> = context
        .design
        .enum_syms
        .get(key)?
        .iter()
        .map(|(discriminant, name)| (*discriminant, name.clone()))
        .collect();
    variants.sort();
    let span = context.process_ir.values[value.0 as usize].span;
    let text_type = crate::types::Ty::Array {
        elem: Box::new(crate::types::Ty::Char),
        len: 0,
        family: None,
        low: 0,
    };
    let text_layout = process_layout_for_type(&text_type, span, context);
    let tag_value = push_projection(
        span,
        ProcessValueKind::Field {
            base: value,
            field: "tag".to_string(),
        },
        &tag.layout,
        process,
        context,
    );
    let mut arms = Vec::new();
    for (discriminant, variant) in variants {
        // The variant's fields are its struct's members (`syntax::sum`):
        // named ones as written, positional ones `v0`, `v1`, ...
        let held = fields.iter().skip(1).find(|field| field.name == variant);
        let members: Vec<&crate::ir::LayoutField> = match held.map(|field| &field.layout.kind) {
            Some(LayoutKind::Struct { fields, .. }) => fields.iter().collect(),
            _ => Vec::new(),
        };
        let positional = |name: &str| {
            name.strip_prefix('v')
                .is_some_and(|rest| rest.parse::<usize>().is_ok())
        };
        let named = members.iter().any(|member| !positional(&member.name));
        let mut parts = vec![ProcessFormatPart::Text(variant.clone())];
        if let (Some(held), false) = (held, members.is_empty()) {
            let variant_value = push_projection(
                span,
                ProcessValueKind::Field {
                    base: value,
                    field: held.name.clone(),
                },
                &held.layout,
                process,
                context,
            );
            parts.push(ProcessFormatPart::Text(
                if named { " { " } else { "(" }.to_string(),
            ));
            for (index, field) in members.iter().enumerate() {
                if index > 0 {
                    parts.push(ProcessFormatPart::Text(", ".to_string()));
                }
                if named {
                    parts.push(ProcessFormatPart::Text(format!("{}: ", field.name)));
                }
                let member = push_projection(
                    span,
                    ProcessValueKind::Field {
                        base: variant_value,
                        field: field.name.clone(),
                    },
                    &field.layout,
                    process,
                    context,
                );
                lower_format_value(None, member, spec, &mut parts, process, context)?;
            }
            parts.push(ProcessFormatPart::Text(
                if named { " }" } else { ")" }.to_string(),
            ));
        }
        let text = push_value(
            span,
            Some(text_type.clone()),
            Some(64),
            ProcessValueKind::Format { parts },
            context,
        );
        context.process_ir.value_layouts[text.0 as usize] = text_layout.clone();
        arms.push(ProcessValueMatchArm {
            pattern: ProcessPattern::Number(ProcessNumber::Integer(vec![discriminant])),
            value: text,
            span,
        });
    }
    let chosen = push_value(
        span,
        Some(text_type),
        Some(64),
        ProcessValueKind::Match {
            scrutinee: tag_value,
            arms,
        },
        context,
    );
    context.process_ir.value_layouts[chosen.0 as usize] = text_layout;
    Some(chosen)
}

fn lower_format_composite(
    value: ProcessValueId,
    layout: &crate::ir::SourceLayout,
    spec: &crate::syntax::format::FormatSpec,
    parts: &mut Vec<ProcessFormatPart>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<()> {
    let span = context.process_ir.values[value.0 as usize].span;
    // A sum type prints its variant as Rust's `Debug` does: `Some(3)`,
    // `Write { addr: 16, data: 255 }`, `None`.
    if let Some(text) = sum_type_text(value, layout, spec, process, context) {
        parts.push(ProcessFormatPart::Value {
            value: text,
            kind: ProcessDisplayKind::String,
            spec: crate::syntax::format::FormatSpec::default(),
        });
        return Some(());
    }
    match &layout.kind {
        LayoutKind::Struct {
            name,
            view: None,
            fields,
            ..
        } if crate::types::tuple_struct_arity(name).is_some() => {
            parts.push(ProcessFormatPart::Text("(".to_owned()));
            for (index, field) in fields.iter().enumerate() {
                if index > 0 {
                    parts.push(ProcessFormatPart::Text(", ".to_owned()));
                }
                let kind = ProcessValueKind::Field {
                    base: value,
                    field: field.name.clone(),
                };
                let member = push_projection(span, kind, &field.layout, process, context);
                lower_format_value(None, member, spec, parts, process, context)?;
            }
            parts.push(ProcessFormatPart::Text(")".to_owned()));
        }
        LayoutKind::Struct {
            name, view, fields, ..
        } => {
            let shown = view.as_deref().unwrap_or(name);
            let shown = shown.rsplit("::").next().unwrap_or(shown);
            if fields.is_empty() {
                parts.push(ProcessFormatPart::Text(shown.to_owned()));
                return Some(());
            }
            parts.push(ProcessFormatPart::Text(format!("{shown} {{ ")));
            for (index, field) in fields.iter().enumerate() {
                let separator = if index == 0 { "" } else { ", " };
                parts.push(ProcessFormatPart::Text(format!(
                    "{separator}{}: ",
                    field.name
                )));
                let kind = ProcessValueKind::Field {
                    base: value,
                    field: field.name.clone(),
                };
                let member = push_projection(span, kind, &field.layout, process, context);
                lower_format_value(None, member, spec, parts, process, context)?;
            }
            parts.push(ProcessFormatPart::Text(" }".to_owned()));
        }
        // A vector of character-literal enums (`Bit`, `Logic`) reads as its
        // symbols, `01XZ`, as VHDL's `to_string` writes it.
        LayoutKind::Array { range, element } if symbol_enum(element, context).is_some() => {
            let name = symbol_enum(element, context)?;
            for label in layout_labels((*range)?)? {
                let member = push_element(span, value, label, element, process, context);
                parts.push(ProcessFormatPart::Value {
                    value: member,
                    kind: ProcessDisplayKind::Symbol(name.clone()),
                    spec: crate::syntax::format::FormatSpec::default(),
                });
            }
        }
        LayoutKind::Array { range, element }
        | LayoutKind::Packed {
            range,
            element: Some(element),
            ..
        } => {
            lower_format_list(value, (*range)?, element, spec, parts, process, context)?;
        }
        LayoutKind::Packed {
            field,
            family,
            range,
            element_enum: Some(element),
            ..
        } => {
            // An element read is the element type's whole value (a `Logic`
            // discriminant, four bits), as in `element_match`: one bit made
            // `{:?}` of any newtype over `Logic[N]` fail to generate.
            let element_layout = packed_element_type(layout, context.functions)
                .and_then(|ty| process_layout_for_type(&ty, layout.span, context))
                .unwrap_or_else(|| crate::ir::SourceLayout {
                    span: layout.span,
                    kind: LayoutKind::Scalar {
                        width: *field,
                        domain: crate::ir::ScalarDomain::Enum(element.clone()),
                        nominal: Some(element.clone()),
                        owner: None,
                        value_range: None,
                    },
                });
            // An array prints the same however it is stored.
            if family.is_empty() && symbol_enum(&element_layout, context).is_none() {
                let range = (*range)?;
                return lower_format_list(
                    value,
                    range,
                    &element_layout,
                    spec,
                    parts,
                    process,
                    context,
                );
            }
            for label in layout_labels((*range)?)? {
                let member = push_element(span, value, label, &element_layout, process, context);
                parts.push(ProcessFormatPart::Value {
                    value: member,
                    kind: ProcessDisplayKind::Symbol(element.clone()),
                    spec: crate::syntax::format::FormatSpec::default(),
                });
            }
        }
        _ => return None,
    }
    Some(())
}

/// An array's elements as `[a, b]`.
fn lower_format_list(
    value: ProcessValueId,
    range: crate::ir::LayoutRange,
    element: &crate::ir::SourceLayout,
    spec: &crate::syntax::format::FormatSpec,
    parts: &mut Vec<ProcessFormatPart>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<()> {
    let span = context.process_ir.values[value.0 as usize].span;
    parts.push(ProcessFormatPart::Text("[".to_owned()));
    for (position, label) in layout_labels(range)?.into_iter().enumerate() {
        if position > 0 {
            parts.push(ProcessFormatPart::Text(", ".to_owned()));
        }
        let member = push_element(span, value, label, element, process, context);
        lower_format_value(None, member, spec, parts, process, context)?;
    }
    parts.push(ProcessFormatPart::Text("]".to_owned()));
    Some(())
}

/// The layout an element of an array has as a value of its own. `None` for a
/// vector, which keeps one bit of each element and a companion for the rest.
fn array_element_layout(layout: &SourceLayout) -> Option<SourceLayout> {
    if matches!(&layout.kind, LayoutKind::Packed { family, .. } if !family.is_empty()) {
        return None;
    }
    // An element of an array of vectors or structs is one as its type lays
    // it out, an array of them in it in one signal too.
    if let Some(element) = layout.composite_element() {
        return Some(element.clone());
    }
    let element = match &layout.kind {
        LayoutKind::Packed { .. } => layout.spread().kind,
        kind => kind.clone(),
    };
    match element {
        LayoutKind::Array { element, .. } => Some(*element),
        _ => None,
    }
}

/// The symbol-table key of an enum element whose every variant is a
/// character literal (`'0'`, `'X'`), so a vector of it prints as a word.
fn symbol_enum(element: &crate::ir::SourceLayout, context: &LoweringContext<'_>) -> Option<String> {
    let LayoutKind::Scalar {
        domain: crate::ir::ScalarDomain::Enum(name),
        ..
    } = &element.kind
    else {
        return None;
    };
    let symbols = context.design.enum_syms.get(name)?;
    symbols
        .values()
        // Three characters, not bytes: `'←'` is five (#647).
        .all(|symbol| {
            symbol.chars().count() == 3 && symbol.starts_with('\'') && symbol.ends_with('\'')
        })
        .then(|| name.clone())
}

/// A range's labels in declared order: `7..0` is 7, 6, ... 0.
fn layout_labels(range: crate::ir::LayoutRange) -> Option<Vec<i64>> {
    let length = i64::try_from(range.len()?).ok()?;
    let step = if range.ascending() { 1 } else { -1 };
    Some(
        (0..length)
            .map(|offset| range.left + step * offset)
            .collect(),
    )
}

/// Whether a part of a place with `layout` is read in that frame rather than
/// its type's: a scalar, and a fixed array of anything.
fn in_frame(layout: &SourceLayout) -> bool {
    matches!(
        layout.kind,
        LayoutKind::Scalar { .. } | LayoutKind::Array { range: Some(_), .. }
    )
}

/// A projection of `layout` from an existing value, typed and laid out as the
/// lowering of `value.field` would be.
fn push_projection(
    span: crate::diag::Span,
    kind: ProcessValueKind,
    layout: &crate::ir::SourceLayout,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let ty = process_type_from_layout(layout, context.functions);
    let width = match layout.holds_composite() {
        true => layout.packed_width(),
        false => source_value_width(&kind, ty.as_ref(), process, context),
    };
    let width = width
        .or_else(|| layout.packed_width())
        .or_else(|| runtime_handle_width(Some(layout)));
    let id = push_value(span, ty, width, kind, context);
    context.process_ir.value_layouts[id.0 as usize] = Some(layout.clone());
    id
}

/// Element `label` of an array or vector value.
fn push_element(
    span: crate::diag::Span,
    base: ProcessValueId,
    label: i64,
    element: &crate::ir::SourceLayout,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let index = push_value(
        span,
        Some(crate::types::Ty::Integer),
        Some(64),
        ProcessValueKind::Number(ProcessNumber::Integer(vec![label as u64])),
        context,
    );
    push_projection(
        span,
        ProcessValueKind::Index { base, index },
        element,
        process,
        context,
    )
}

/// Recover the recursive declaration layout of an arena projection while the
/// typed source lowerer is constructing Process IR. Expression
/// typing does not retain a standalone type for every field/index expression,
/// but the storage/local declaration does retain the authoritative layout.
/// The layout of `base.field`, `base` a struct of the process being lowered
/// (whose locals are not published yet) or of any other.
fn field_layout<'a>(
    base: ProcessValueId,
    field: &str,
    process: &'a ProcessCfg,
    process_ir: &'a ProcessIr,
) -> Option<&'a crate::ir::SourceLayout> {
    let layout = match &process_ir.values.get(base.0 as usize)?.kind {
        ProcessValueKind::Local {
            process: owner,
            local,
        } if *owner == process.id
            && process_ir
                .value_layouts
                .get(base.0 as usize)
                .is_none_or(Option::is_none) =>
        {
            process.locals.get(local.0 as usize)?.layout.as_ref()?
        }
        ProcessValueKind::Field {
            base: outer,
            field: name,
        } if process_ir
            .value_layouts
            .get(base.0 as usize)
            .is_none_or(Option::is_none) =>
        {
            field_layout(*outer, name, process, process_ir)?
        }
        _ => process_value_source_layout(base, process_ir)?,
    };
    let LayoutKind::Struct { fields, .. } = &layout.kind else {
        return None;
    };
    fields
        .iter()
        .find(|candidate| candidate.name == field)
        .map(|candidate| &candidate.layout)
}

/// The layout of a `Vec` or `String` read from a field (`q.items`) or a local:
/// its runtime handle, an unranged array. A field typed as an unsized array but
/// laid out with a length (`payload: unsigned<8>[N]` at `N = 3`) is not one.
fn store_layout<'a>(
    value: ProcessValueId,
    process: &'a ProcessCfg,
    process_ir: &'a ProcessIr,
) -> Option<&'a crate::ir::SourceLayout> {
    let layout = match &process_ir.values.get(value.0 as usize)?.kind {
        ProcessValueKind::Field { base, field } => field_layout(*base, field, process, process_ir),
        ProcessValueKind::Local { process: of, local } if *of == process.id => {
            process.locals.get(local.0 as usize)?.layout.as_ref()
        }
        _ => None,
    };
    layout.filter(|layout| matches!(layout.kind, LayoutKind::Array { range: None, .. }))
}

fn process_value_source_layout(
    value: ProcessValueId,
    process_ir: &ProcessIr,
) -> Option<&crate::ir::SourceLayout> {
    if let Some(layout) = process_ir
        .value_layouts
        .get(value.0 as usize)
        .and_then(Option::as_ref)
    {
        return Some(layout);
    }
    let value = process_ir.values.get(value.0 as usize)?;
    match &value.kind {
        ProcessValueKind::Storage(storage) => {
            process_ir.storages.get(storage.0 as usize)?.layout.as_ref()
        }
        ProcessValueKind::StorageState {
            storage,
            state: ProcessSignalState::Old,
        } => process_ir.storages.get(storage.0 as usize)?.layout.as_ref(),
        ProcessValueKind::Local { process, local } => process_ir
            .processes
            .get(process.0 as usize)?
            .locals
            .get(local.0 as usize)?
            .layout
            .as_ref(),
        ProcessValueKind::Field { base, field } => {
            let layout = process_value_source_layout(*base, process_ir)?;
            let LayoutKind::Struct { fields, .. } = &layout.kind else {
                return None;
            };
            fields
                .iter()
                .find(|candidate| candidate.name == *field)
                .map(|candidate| &candidate.layout)
        }
        ProcessValueKind::Index { base, .. } => {
            let layout = process_value_source_layout(*base, process_ir)?;
            let LayoutKind::Array { element, .. } = &layout.kind else {
                return None;
            };
            Some(element)
        }
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => {
            let then_layout = process_value_source_layout(*then_value, process_ir)?;
            let else_layout = process_value_source_layout(*else_value, process_ir)?;
            process_layout_same_shape(then_layout, else_layout).then_some(then_layout)
        }
        // An inlined call is its result: `front(d)` returning a generic
        // `Option<T>` the checker leaves without its argument (#889).
        // Only an aggregate of its width: a scalar result (an `integer`
        // word a float returns) is converted where it is used, by its type.
        ProcessValueKind::InlineCall { operand, source } => source
            .result_layout
            .as_ref()
            .or_else(|| process_value_source_layout(*operand, process_ir))
            .filter(|layout| {
                matches!(layout.kind, LayoutKind::Struct { .. })
                    && layout.packed_width() == value.bit_width
            }),
        _ => None,
    }
}

/// Resolve the written endpoints of a packed slice while source syntax still
/// distinguishes a full from a partial range. Missing endpoints inherit the
/// packed declaration's own left/right bounds.
fn packed_slice_bounds(
    index: &ast::Expr,
    layout: &crate::ir::SourceLayout,
    context: &LoweringContext<'_>,
) -> Option<(i64, i64)> {
    let LayoutKind::Packed {
        range: Some(declared),
        ..
    } = &layout.kind
    else {
        return None;
    };
    let evaluate = |expression: &ast::Expr| {
        crate::ir::eval_const_fns(expression, context.parameters, context.functions, 0)
    };
    match index {
        ast::Expr::Range { lo, hi, .. } => Some((evaluate(lo)?, evaluate(hi)?)),
        ast::Expr::PartialRange { lo, hi, .. } => {
            let left = match lo.as_deref() {
                Some(left) => evaluate(left)?,
                None => declared.left,
            };
            let right = match hi.as_deref() {
                Some(right) => evaluate(right)?,
                None => declared.right,
            };
            Some((left, right))
        }
        _ => None,
    }
}

fn packed_slice_layout(
    layout: &crate::ir::SourceLayout,
    left: i64,
    right: i64,
    span: crate::diag::Span,
) -> Option<crate::ir::SourceLayout> {
    let LayoutKind::Packed {
        field,
        family,
        owner,
        signed,
        element_enum,
        element,
        element_owner,
        ..
    } = &layout.kind
    else {
        return None;
    };
    let count = u32::try_from(left.abs_diff(right).checked_add(1)?).ok()?;
    // Part of a plain array is a `[T; N]`, labelled from zero.
    let range = if family.is_empty() {
        crate::ir::LayoutRange {
            left: 0,
            right: i64::from(count) - 1,
        }
    } else {
        crate::ir::LayoutRange { left, right }
    };
    Some(crate::ir::SourceLayout {
        span,
        kind: LayoutKind::Packed {
            width: count.checked_mul(*field)?,
            field: *field,
            family: family.clone(),
            owner: *owner,
            signed: *signed,
            range: Some(range),
            element_enum: element_enum.clone(),
            element: element.clone(),
            element_owner: *element_owner,
        },
    })
}

/// Preserve the declared domain on a source-level runtime index: the index
/// lies between the lowest and the highest label. The compare is ordered by
/// the values' own signs (a signed compare one bit wider than both), so it
/// holds for negative labels, unsigned index values and either range
/// direction. It was one equality per label, so an index into an array of a
/// thousand elements was checked with three thousand instructions.
/// A constant index or slice bound outside the labels of what it selects
/// from: `(left, right)` of an array's elements, or of a vector's bits.
/// Worded as the checker words it for a literal, so the two routes to the
/// same mistake read the same.
pub(in crate::ir) fn index_outside(
    value: i128,
    (left, right): (i64, i64),
    bit: bool,
    span: crate::diag::Span,
) -> crate::diag::Diagnostic {
    let (low, high) = (left.min(right), left.max(right));
    let length = i128::from(high) - i128::from(low) + 1;
    crate::diag::Diagnostic::error(match bit {
        true => format!("bit {value} is outside `{low}..{high}` of this {length}-bit vector"),
        false => {
            format!("index {value} is outside `{low}..{high}` of this {length}-element array")
        }
    })
    .with_code(crate::diag::codes::TYPE_MISMATCH)
    .at(span)
    .help(
        "the index is constant after elaboration — check the generate range or the \
         parameter it came from against the declared size",
    )
}

/// `bit`: whether `range` labels the bits of a vector, not an array's
/// elements.
fn checked_process_index(
    index: ProcessValueId,
    span: crate::diag::Span,
    range: crate::ir::LayoutRange,
    bit: bool,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    // `s.arr[5]` and `matrix[0][5]`: a constant index past the declared
    // labels, which the checker cannot see through a field or element. It
    // lowered to a block nothing could run (#198, #213).
    if let Some(value) = arena_constant_integer(index, &context.process_ir.values) {
        let (low, high) = (range.left.min(range.right), range.left.max(range.right));
        if value < i128::from(low) || value > i128::from(high) {
            (context.rejected.borrow_mut()).push(index_outside(
                value,
                (range.left, range.right),
                bit,
                span,
            ));
        }
    }
    if arena_constant_integer(index, &context.process_ir.values).is_some()
        || matches!(
            context
                .process_ir
                .values
                .get(index.0 as usize)
                .map(|value| &value.kind),
            Some(ProcessValueKind::Range { .. })
        )
    {
        return index;
    }
    checked_range(index, span, range, false, context)
}

/// `index`, stopping the run where it lies outside `range`. `value`: it is a
/// value of a ranged type, not an index.
fn checked_range(
    index: ProcessValueId,
    span: crate::diag::Span,
    range: crate::ir::LayoutRange,
    value: bool,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let Some((ty, width)) = context
        .process_ir
        .values
        .get(index.0 as usize)
        .map(|value| (value.ty.clone(), value.bit_width))
    else {
        return index;
    };
    let Some(width) = width else {
        return index;
    };

    let label = |label: i64, context: &mut LoweringContext<'_>| {
        // A kernel integer label reads as signed: in the two bits of an
        // `integer<0..2>` index, `2` was -2 and matched no value the index
        // can hold, so `vs[i]` with `i == 2` failed its range check.
        let label_width = match ty {
            Some(crate::types::Ty::Integer) => width.max(signed_bits(label)),
            _ => width,
        };
        push_value(
            span,
            ty.clone(),
            Some(label_width),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![label as u64])),
            context,
        )
    };
    let (low, high) = (range.left.min(range.right), range.left.max(range.right));
    // A ranged integer signal holds a value of its range: a settled value
    // outside it fails the run as it commits (spec 3.26).
    let declared = match &context.process_ir.values[index.0 as usize].kind {
        ProcessValueKind::Signal {
            signals,
            state: ProcessSignalState::Current | ProcessSignalState::Old,
        } if signals.len() == 1 => (context.design.signals.get(signals[0].0 as usize))
            .and_then(|signal| signal.range)
            .map(|(left, right)| (i128::from(left.min(right)), i128::from(left.max(right)))),
        _ => None,
    };
    // A bound the index cannot pass needs no compare. A sized index holds
    // the values of its own bits, and a label past them did not fit them:
    // `"hello"[idx]` with `idx: unsigned<2>` compared with 4 in two bits.
    let (least, most) = match (declared, &ty) {
        (Some(declared), _) => declared,
        (None, Some(crate::types::Ty::Integer)) => (i128::MIN, i128::MAX),
        _ if width >= 126 => (i128::MIN, i128::MAX),
        (None, Some(ty)) if process_type_is_signed(ty, context.resolved) => {
            (-(1i128 << (width - 1)), (1i128 << (width - 1)) - 1)
        }
        _ => (0, (1i128 << width) - 1),
    };
    let compare = |operation, bound: i64, context: &mut LoweringContext<'_>| {
        let bound = label(bound, context);
        push_value(
            span,
            bool_type(context.resolved),
            Some(1),
            ProcessValueKind::Binary {
                operation,
                left: index,
                right: bound,
            },
            context,
        )
    };
    let above = (i128::from(low) > least).then(|| compare(ProcessBinaryOp::SignedGe, low, context));
    let below =
        (i128::from(high) < most).then(|| compare(ProcessBinaryOp::SignedLe, high, context));
    let valid = match (above, below) {
        (Some(above), Some(below)) => push_value(
            span,
            bool_type(context.resolved),
            Some(1),
            ProcessValueKind::Binary {
                operation: ProcessBinaryOp::And,
                left: above,
                right: below,
            },
            context,
        ),
        (Some(check), None) | (None, Some(check)) => check,
        // Every value of the index is a label.
        (None, None) => return index,
    };

    push_value(
        span,
        ty,
        Some(width),
        ProcessValueKind::CheckedIndex {
            index,
            valid,
            left: range.left,
            right: range.right,
            span,
            value,
        },
        context,
    )
}

/// A struct literal written to a struct of signals is each field written to
/// its own: `w = TABLE[i]` stages each field's lookup, where the struct was
/// built whole, values and codes apart, and taken apart into its signals.
fn split_struct_writes(process_ir: &mut ProcessIr, design: &Design) {
    if process_ir.value_layouts.len() != process_ir.values.len() {
        process_ir
            .value_layouts
            .resize(process_ir.values.len(), None);
    }
    // The writes of `value` to the signals of `target`, field by field.
    fn split(
        process_ir: &mut ProcessIr,
        design: &Design,
        target: ProcessValueId,
        value: ProcessValueId,
        out: &mut Vec<(ProcessValueId, ProcessValueId)>,
    ) {
        let parts = (|| {
            let node = process_ir.values.get(target.0 as usize)?;
            let ProcessValueKind::Signal {
                signals,
                state: ProcessSignalState::Current,
            } = &node.kind
            else {
                return None;
            };
            if signals.len() < 2
                || !matches!(
                    process_ir.values.get(value.0 as usize)?.kind,
                    ProcessValueKind::Construct { .. }
                )
            {
                return None;
            }
            let LayoutKind::Struct { fields, .. } =
                &process_value_source_layout(target, process_ir)?.kind
            else {
                return None;
            };
            let mut at = 0usize;
            let mut parts = Vec::new();
            for field in fields {
                let count = usize::try_from(field.layout.leaf_count()?).ok()?;
                let leaves = signals.get(at..at + count)?.to_vec();
                at += count;
                let written = constructed_field(value, &field.name, process_ir)?;
                parts.push((leaves, field.layout.clone(), written));
            }
            (at == signals.len()).then_some((node.span, parts))
        })();
        let Some((span, parts)) = parts else {
            out.push((target, value));
            return;
        };
        for (leaves, layout, written) in parts {
            let width = leaves.iter().try_fold(0u32, |width, signal| {
                width.checked_add(design.signal_width(*signal)?)
            });
            let ty = process_ir.values[written.0 as usize].ty.clone();
            let id = ProcessValueId(process_ir.values.len() as u32);
            process_ir.values.push(ProcessValue {
                span,
                ty,
                bit_width: width,
                kind: ProcessValueKind::Signal {
                    signals: leaves,
                    state: ProcessSignalState::Current,
                },
            });
            process_ir.value_layouts.push(Some(layout));
            split(process_ir, design, id, written, out);
        }
    }
    let mut processes = std::mem::take(&mut process_ir.processes);
    for process in &mut processes {
        for block in &mut process.blocks {
            let instructions = std::mem::take(&mut block.instructions);
            for instruction in instructions {
                let ProcessInstruction::Assign {
                    semantics: ProcessAssignment::StagedSignal,
                    driver_context,
                    target,
                    value,
                    span,
                } = instruction
                else {
                    block.instructions.push(instruction);
                    continue;
                };
                let mut writes = Vec::new();
                split(process_ir, design, target, value, &mut writes);
                block
                    .instructions
                    .extend(
                        writes
                            .into_iter()
                            .map(|(target, value)| ProcessInstruction::Assign {
                                semantics: ProcessAssignment::StagedSignal,
                                driver_context,
                                target,
                                value,
                                span,
                            }),
                    );
            }
        }
    }
    process_ir.processes = processes;
}

/// Whether `value` and `other` are the same constant: literals, and what
/// resizes, joins and computes them, alike node for node.
fn same_constant(ir: &ProcessIr, value: ProcessValueId, other: ProcessValueId) -> bool {
    if value == other {
        return true;
    }
    let (Some(node), Some(other_node)) = (
        ir.values.get(value.0 as usize),
        ir.values.get(other.0 as usize),
    ) else {
        return false;
    };
    if !matches!(
        node.kind,
        ProcessValueKind::Number(_)
            | ProcessValueKind::Suffixed { .. }
            | ProcessValueKind::BitString { .. }
            | ProcessValueKind::Char(_)
            | ProcessValueKind::String(_)
            | ProcessValueKind::Default
            | ProcessValueKind::RawResize { .. }
            | ProcessValueKind::Unary { .. }
            | ProcessValueKind::Binary { .. }
            | ProcessValueKind::Concat(_)
            | ProcessValueKind::Array(_)
            | ProcessValueKind::Construct { .. }
    ) {
        return false;
    }
    // Its shape: a layout's span is the literal it was made for.
    let layout = |id: ProcessValueId| {
        (ir.value_layouts.get(id.0 as usize))
            .and_then(Option::as_ref)
            .map(|layout| &layout.kind)
    };
    if node.ty != other_node.ty
        || node.bit_width != other_node.bit_width
        || layout(value) != layout(other)
    {
        return false;
    }
    let (operands, others) = (
        crate::ir::process::process_value_dependencies(&node.kind),
        crate::ir::process::process_value_dependencies(&other_node.kind),
    );
    if operands.len() != others.len()
        || !(operands.iter().zip(&others)).all(|(a, b)| same_constant(ir, *a, *b))
    {
        return false;
    }
    // Alike but for the operands, which are alike.
    let mut kind = node.kind.clone();
    let mut by_position = others.into_iter();
    crate::ir::process::remap_process_value_dependencies(&mut kind, |_| {
        by_position.next().unwrap_or(ProcessValueId(u32::MAX))
    });
    kind == other_node.kind
}

/// How far lowering has filled each table that holds what it built: an
/// expression whose lowering moved only the first, the values, left nothing
/// behind that refers to them.
fn lowering_marks(context: &LoweringContext<'_>) -> [usize; 15] {
    let ir = &*context.process_ir;
    [
        ir.values.len(),
        ir.processes.len(),
        ir.tests.len(),
        ir.storages.len(),
        ir.functions.len(),
        ir.calls.len(),
        context.constant_lets.len(),
        context.shared_calls.len(),
        context.self_calls.borrow().len(),
        context.rejected.borrow().len(),
        context.value_bindings.iter().map(|scope| scope.len()).sum(),
        context.self_formats.len(),
        context.inline_value_locals.iter().map(Vec::len).sum(),
        context.inline_value_branches.iter().map(Vec::len).sum(),
        context.called_bodies.borrow().bodies.len(),
    ]
}

/// An element of an array literal that is a constant another element of it
/// already is (`["1111", "1XZ0", "1111"]`): the earlier one, with what its
/// lowering built taken back out of the arena, where nothing reads it.
fn repeated_literal(
    value: ProcessValueId,
    earlier: &[ProcessValueId],
    before: [usize; 15],
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let after = lowering_marks(context);
    if after[1..] != before[1..] || (value.0 as usize) < before[0] {
        return None;
    }
    let ir = &*context.process_ir;
    let same = (earlier.iter().copied()).find(|other| same_constant(ir, value, *other))?;
    context.process_ir.values.truncate(before[0]);
    context.process_ir.value_layouts.truncate(before[0]);
    context.cfg_call_cache.truncate(before[0]);
    context.shown_calls.truncate(before[0]);
    Some(same)
}

/// A field of a struct literal is the value written for it.
fn constructed_field(
    base: ProcessValueId,
    name: &str,
    process_ir: &ProcessIr,
) -> Option<ProcessValueId> {
    let ProcessValueKind::Construct { fields, .. } = &process_ir.values.get(base.0 as usize)?.kind
    else {
        return None;
    };
    if let Some(field) = fields
        .iter()
        .find(|field| field.name.as_deref() == Some(name))
    {
        return field.value;
    }
    // Positional fields in the order the struct declares them.
    let LayoutKind::Struct {
        fields: declared, ..
    } = &process_value_source_layout(base, process_ir)?.kind
    else {
        return None;
    };
    let position = declared.iter().position(|field| field.name == name)?;
    let field = fields.get(position).filter(|field| field.name.is_none())?;
    field.value
}

/// A table of struct literals read at a run-time index is a table per field,
/// as the evaluator reads one: the entry is built of a lookup of each field,
/// so `TABLE[i].v` looks up the `v`s alone. Looked up whole, an entry was
/// built, its values and codes apart, to be taken apart again.
fn tabulated_entry(
    table: ProcessValueId,
    index: ProcessValueId,
    span: crate::diag::Span,
    ty: &Option<crate::types::Ty>,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let ProcessValueKind::Concat(entries) = &context.process_ir.values.get(table.0 as usize)?.kind
    else {
        return None;
    };
    let entries = entries.clone();
    let layout = process_value_source_layout(table, context.process_ir)?;
    let (range, element) = match &layout.kind {
        LayoutKind::Packed {
            range,
            element: Some(element),
            ..
        } => (*range, &**element),
        _ => return None,
    };
    let LayoutKind::Struct { fields, .. } = &element.kind else {
        return None;
    };
    let fields: Vec<(String, SourceLayout)> = (fields.iter())
        .map(|field| (field.name.clone(), field.layout.clone()))
        .collect();
    // Every entry a literal of every field.
    let columns = (fields.iter())
        .map(|(name, _)| {
            (entries.iter())
                .map(|entry| constructed_field(*entry, name, context.process_ir))
                .collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?;
    let holds = crate::ir::storage::codes_held(&context.design.logic_encodings);
    let mut built = Vec::new();
    for ((name, field_layout), column) in fields.into_iter().zip(columns) {
        let element_type = context.process_ir.values[column[0].0 as usize].ty.clone();
        let column_layout =
            crate::ir::SourceLayout::array(span, range, field_layout.clone(), &holds);
        let column_type = element_type.clone().map(|element| crate::types::Ty::Array {
            elem: Box::new(element),
            len: column.len() as u32,
            family: None,
            low: range.map_or(0, |range| range.left.min(range.right)),
        });
        let width = column_layout.packed_width();
        // Elements that share a register are joined, the first one highest;
        // others are an array literal's, in source order.
        let column = match column_layout.kind {
            LayoutKind::Packed { .. } => ProcessValueKind::Concat(column),
            _ => ProcessValueKind::Array(column),
        };
        let column = push_value(span, column_type, width, column, context);
        context.process_ir.value_layouts[column.0 as usize] = Some(column_layout);
        context.process_ir.values[column.0 as usize].bit_width = width;
        let read = push_value(
            span,
            element_type,
            field_layout.packed_width(),
            ProcessValueKind::Index {
                base: column,
                index,
            },
            context,
        );
        context.process_ir.value_layouts[read.0 as usize] = Some(field_layout);
        built.push(crate::ir::ProcessAggregateField {
            name: Some(name),
            value: Some(read),
            span,
        });
    }
    Some(push_value(
        span,
        ty.clone(),
        None,
        ProcessValueKind::Construct {
            ty: ty.clone(),
            fields: built,
            spread: None,
        },
        context,
    ))
}

/// The bits `value` takes as a signed number, its sign among them.
fn signed_bits(value: i64) -> u32 {
    let magnitude = if value < 0 { !value } else { value };
    u64::BITS + 1 - magnitude.leading_zeros()
}

fn process_display_kind(
    expression: &ast::Expr,
    value: ProcessValueId,
    context: &LoweringContext<'_>,
) -> Option<ProcessDisplayKind> {
    let usable = |ty: &&crate::types::Ty| !matches!(ty, crate::types::Ty::Error);
    let process_value = context.process_ir.values.get(value.0 as usize)?;
    // A packed logic string (`const W: Word<4> = "10XZ"`) is its vector.
    if matches!(process_value.kind, ProcessValueKind::String(_))
        && !matches!(
            context.process_ir.value_layouts.get(value.0 as usize),
            Some(Some(SourceLayout {
                kind: LayoutKind::Packed { .. },
                ..
            }))
        )
    {
        return Some(ProcessDisplayKind::String);
    }
    let ty = context
        .typed
        .expr_type(ast::expr_span(expression))
        .filter(usable)
        .cloned()
        .or_else(|| process_value_type(value, context));
    // A port read keeps its signal's width: `integer<0..15>` is 4 bits,
    // which as signed printed 13 as -3.
    if let ProcessValueKind::Signal { signals, .. } = &process_value.kind {
        let natural = signals.iter().all(|signal| {
            context
                .design
                .signals
                .get(signal.0 as usize)
                .and_then(|signal| signal.range)
                .is_some_and(|(left, right)| left.min(right) >= 0)
        });
        if natural && matches!(ty, Some(crate::types::Ty::Integer)) {
            return Some(ProcessDisplayKind::Unsigned);
        }
    }
    // So does a testbench variable or element of such a type, which its
    // layout says: `i: integer<0..2>` holding 2 printed -2.
    let natural = matches!(
        process_value_source_layout(value, context.process_ir).map(|layout| &layout.kind),
        Some(LayoutKind::Scalar {
            domain: crate::ir::ScalarDomain::Integer,
            value_range: Some((left, right)),
            ..
        }) if *left.min(right) >= 0
    );
    if natural && matches!(ty, Some(crate::types::Ty::Integer)) {
        return Some(ProcessDisplayKind::Unsigned);
    }
    match ty.as_ref() {
        Some(ty) => process_display_kind_for_type(ty, context).or_else(|| {
            // A newtype over a scalar (`time`, `struct Meter(integer)`)
            // prints as its scalar when it has no `Display`, or under `{:?}`.
            // It left the process unlowered (#497).
            match &process_value_source_layout(value, context.process_ir)?.kind {
                LayoutKind::Scalar { domain, .. } => match domain {
                    crate::ir::ScalarDomain::Integer => Some(ProcessDisplayKind::Signed),
                    crate::ir::ScalarDomain::Natural | crate::ir::ScalarDomain::Bits => {
                        Some(ProcessDisplayKind::Unsigned)
                    }
                    crate::ir::ScalarDomain::Real => Some(ProcessDisplayKind::Real),
                    crate::ir::ScalarDomain::Character => Some(ProcessDisplayKind::Character),
                    crate::ir::ScalarDomain::Enum(name) => {
                        Some(ProcessDisplayKind::Enum(name.clone()))
                    }
                },
                _ => None,
            }
        }),
        None => process_display_kind_from_value(process_value, context),
    }
}

fn process_display_kind_for_type(
    ty: &crate::types::Ty,
    context: &LoweringContext<'_>,
) -> Option<ProcessDisplayKind> {
    match ty {
        crate::types::Ty::Integer => Some(ProcessDisplayKind::Signed),
        crate::types::Ty::Natural => Some(ProcessDisplayKind::Unsigned),
        crate::types::Ty::Real => Some(ProcessDisplayKind::Real),
        crate::types::Ty::Char => Some(ProcessDisplayKind::Character),
        crate::types::Ty::Array { elem, family, .. } => {
            if family.is_none() && matches!(elem.as_ref(), crate::types::Ty::Char) {
                Some(ProcessDisplayKind::String)
            } else if family
                .is_some_and(|family| crate::types::is_signed_word(context.resolved, family))
            {
                Some(ProcessDisplayKind::Signed)
            } else {
                Some(ProcessDisplayKind::Unsigned)
            }
        }
        crate::types::Ty::Named(definition, ..) => {
            if context.resolved.kind_of(*definition) != Some(crate::resolve::DefKind::Enum) {
                return None;
            }
            let key = context.functions.enum_id_key(*definition)?;
            context
                .design
                .enum_syms
                .contains_key(&key)
                .then_some(ProcessDisplayKind::Enum(key))
        }
        crate::types::Ty::Tuple(_) | crate::types::Ty::Void | crate::types::Ty::Error => None,
    }
}

/// Preserve presentation semantics when the typed AST has no entry for a
/// derived value synthesized while inlining constants or operators.
fn process_display_kind_from_value(
    value: &ProcessValue,
    context: &LoweringContext<'_>,
) -> Option<ProcessDisplayKind> {
    match &value.kind {
        ProcessValueKind::Number(ProcessNumber::Real(_)) => Some(ProcessDisplayKind::Real),
        ProcessValueKind::Number(ProcessNumber::Integer(_))
        | ProcessValueKind::BitString { .. }
        | ProcessValueKind::Char(_) => Some(ProcessDisplayKind::Unsigned),
        ProcessValueKind::String(_) => Some(ProcessDisplayKind::String),
        ProcessValueKind::Unary { operation, operand } => process_value_type(*operand, context)
            .as_ref()
            .and_then(|ty| process_display_kind_for_type(ty, context))
            .or(match operation {
                ProcessUnaryOp::Neg
                | ProcessUnaryOp::RealToInteger
                | ProcessUnaryOp::NaturalToInteger => Some(ProcessDisplayKind::Signed),
                ProcessUnaryOp::IntegerToReal
                | ProcessUnaryOp::NaturalToReal
                | ProcessUnaryOp::Real(_) => Some(ProcessDisplayKind::Real),
                ProcessUnaryOp::IntegerToNatural | ProcessUnaryOp::RealToNatural => {
                    Some(ProcessDisplayKind::Unsigned)
                }
                ProcessUnaryOp::Not => Some(ProcessDisplayKind::Unsigned),
            }),
        ProcessValueKind::Binary { operation, .. } => match operation {
            ProcessBinaryOp::FloatAdd
            | ProcessBinaryOp::FloatSub
            | ProcessBinaryOp::FloatMul
            | ProcessBinaryOp::FloatDiv
            | ProcessBinaryOp::FloatRem
            | ProcessBinaryOp::FloatPow => Some(ProcessDisplayKind::Real),
            ProcessBinaryOp::Eq
            | ProcessBinaryOp::Ne
            | ProcessBinaryOp::Lt
            | ProcessBinaryOp::Le
            | ProcessBinaryOp::Gt
            | ProcessBinaryOp::Ge
            | ProcessBinaryOp::SignedLt
            | ProcessBinaryOp::SignedLe
            | ProcessBinaryOp::SignedGt
            | ProcessBinaryOp::SignedGe
            | ProcessBinaryOp::FloatEq
            | ProcessBinaryOp::FloatNe
            | ProcessBinaryOp::FloatLt
            | ProcessBinaryOp::FloatLe
            | ProcessBinaryOp::FloatGt
            | ProcessBinaryOp::FloatGe => Some(ProcessDisplayKind::Unsigned),
            ProcessBinaryOp::SignedAdd
            | ProcessBinaryOp::SignedSub
            | ProcessBinaryOp::SignedMul
            | ProcessBinaryOp::SignedDiv
            | ProcessBinaryOp::SignedRem
            | ProcessBinaryOp::ArithmeticShr => Some(ProcessDisplayKind::Signed),
            _ => Some(ProcessDisplayKind::Unsigned),
        },
        _ => None,
    }
}

/// The source enum that owns a resolved variant. Variant paths lower to their
/// elaborated number, so this must be captured before the `DefId` disappears.
fn enum_variant_type(
    definition: crate::resolve::DefId,
    resolved: &Resolved,
) -> Option<crate::types::Ty> {
    let variant = resolved.def(definition)?;
    (variant.kind == crate::resolve::DefKind::EnumVariant)
        .then_some(variant.parent?)
        .map(crate::types::Ty::named)
}

/// Result type of a layout attribute. Attributes are compiler primitives, but
/// their Boolean values and symbols remain owned by `core::primitive::Bool`.
fn process_attribute_type(
    attribute: &str,
    base: ProcessValueId,
    context: &LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    match attribute {
        "old" => process_value_type(base, context),
        "event" | "ascending" => bool_type(context.resolved),
        "left" | "right" | "high" | "low" | "length" => Some(crate::types::Ty::Integer),
        _ => None,
    }
}

/// Element type selected by intrinsic indexing. Prefer the concrete recursive
/// layout, then fall back to the base value's checked array type for unsized
/// values such as a runtime `string`.
fn process_index_type(
    base: ProcessValueId,
    context: &LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    process_value_source_layout(base, context.process_ir)
        .and_then(|layout| match &layout.kind {
            LayoutKind::Array { element, .. }
            | LayoutKind::Packed {
                element: Some(element),
                ..
            } => process_type_from_layout(element, context.functions),
            LayoutKind::Packed { .. } => packed_element_type(layout, context.functions),
            _ => None,
        })
        .or_else(|| match process_value_type(base, context)? {
            crate::types::Ty::Array { elem, .. } => Some(*elem),
            _ => None,
        })
}

/// Recover a result type from already-lowered children when the typed AST has
/// no standalone entry for a derived expression.
fn process_kind_type(
    kind: &ProcessValueKind,
    context: &LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    match kind {
        ProcessValueKind::StorageState {
            storage,
            state: ProcessSignalState::Old,
        } => process_value_type_for_storage(*storage, context),
        ProcessValueKind::StorageState {
            state: ProcessSignalState::Event,
            ..
        }
        | ProcessValueKind::Signal {
            state: ProcessSignalState::Event,
            ..
        } => bool_type(context.resolved),
        ProcessValueKind::Definition(definition) => {
            enum_variant_type(*definition, context.resolved)
        }
        ProcessValueKind::Attribute { base, attribute } => {
            process_attribute_type(attribute, *base, context)
        }
        ProcessValueKind::Index { base, .. } => process_index_type(*base, context),
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => {
            let then_type = process_value_type(*then_value, context)?;
            (process_value_type(*else_value, context).as_ref() == Some(&then_type))
                .then_some(then_type)
        }
        _ => None,
    }
}

fn process_value_type_for_storage(
    storage: ProcessStorageId,
    context: &LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    context
        .process_ir
        .storages
        .get(storage.0 as usize)
        .and_then(|storage| {
            storage.ty.clone().or_else(|| {
                storage
                    .layout
                    .as_ref()
                    .and_then(|layout| process_type_from_layout(layout, context.functions))
            })
        })
}

/// Recover the source type of an already-lowered Process value from its own
/// annotation or its canonical storage/signal layout. The temporary typed AST
/// omits types for projections such as `instance.port`; every consumer must
/// use the same recovery rule so character literals, formatting, and operator
/// selection cannot disagree about the value's enum domain.
/// The type an operand is known by. That is its checked type, except inside
/// an inlined generic body: the checker types `v` in `fn abs<T>(v: T)` as the
/// abstract `T` (each call is checked, not the body), so there the operand is
/// lowered and takes the type of the value it is bound to. Without this a
/// signed argument compared unsigned and dispatched no operator impl.
fn operand_type(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    let span = ast::expr_span(expression);
    if !context.widening.contains(&span) {
        if let Some(promoted) = context.typed.promotion(span) {
            return Some(promoted.clone());
        }
    }
    // A shared trait default is checked at the same spans for multiple impls.
    // Its currently bound parameters own the concrete types at this call site.
    if let ast::Expr::Path(path) = expression {
        if let Some(ty) = inline_bound_value(path, context)
            .and_then(|value| process_value_type(value, context))
            .filter(|ty| is_concrete_type(ty, context))
        {
            return Some(ty);
        }
    }
    let checked = context
        .typed
        .expr_type(ast::expr_span(expression))
        .filter(|ty| is_concrete_type(ty, context))
        .cloned();
    if checked.is_some() {
        return checked;
    }
    // `lower_tuples` rewrites `l == r` into `l.0 == r.0 and ...` with fresh
    // spans that are not in `typed.expr_type`; recover the element type from
    // the base tuple so custom `Eq` / nested aggregates still dispatch (#852).
    if let ast::Expr::Field { base, field, .. } = expression {
        if let Ok(index) = field.text.parse::<usize>() {
            if let Some(crate::types::Ty::Tuple(elems)) = operand_type(base, process, context) {
                if let Some(elem) = elems.get(index) {
                    if is_concrete_type(elem, context) {
                        return Some(elem.clone());
                    }
                }
            }
        }
    }
    if context.value_bindings.is_empty() {
        return None;
    }
    let first_value = context.process_ir.values.len();
    let value = value_ref(expression, process, context);
    let ty = process_value_type(value, context).or_else(|| {
        // An element read from a `Vec<T>` store inside a generic collection
        // (`self.items[index]`, `self.keys[index]`, `self.data[parent]`)
        // carries its concrete element type on the store itself (#843).
        match &context.process_ir.values.get(value.0 as usize)?.kind {
            ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::StringIndex,
                arguments,
            } => arguments
                .first()
                .and_then(|store| store_element_type(*store, process, context)),
            _ => None,
        }
    });
    truncate_process_values(context, first_value);
    ty
}

/// A value stored where an `impl Into` converts it: the impl's `into`,
/// inlined with the value as `self` (conversions proposal). The span is held
/// while the receiver lowers, so it lowers unconverted.
fn process_converted_value(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let span = ast::expr_span(expression);
    if context.widening.contains(&span) {
        return None;
    }
    let conversion = context.typed.conversion(span)?.clone();
    let function = context.functions.get_into(conversion.function)?;
    context.widening.insert(span);
    let receiver = value_ref_with_type(expression, process, context, Some(&conversion.source));
    context.widening.remove(&span);
    inline_process_function(
        function,
        span,
        Some(receiver),
        &[],
        process,
        context,
        Some(&conversion.target),
    )
}

/// `expression` widened to its promoted type (spec 3.17) through std's
/// `From<Source>` impl for that type, inlined with `Self` as the promoted
/// format. `None` when it does not widen.
fn process_promoted_operand(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let span = ast::expr_span(expression);
    if context.widening.contains(&span) {
        return None;
    }
    let target = context.typed.promotion(span)?.clone();
    context.widening.insert(span);
    let result = widen_operand(expression, &target, span, process, context);
    context.widening.remove(&span);
    result
}

fn widen_operand(
    expression: &ast::Expr,
    target: &crate::types::Ty,
    span: crate::diag::Span,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let crate::types::Ty::Array {
        len,
        family: Some(family),
        low,
        ..
    } = target
    else {
        return None;
    };
    let source_type = operand_type(expression, process, context)?;
    let source = process_type_identity(&source_type, context)?;
    let Some(function) = context.functions.get_conversion(target, &source_type) else {
        // Within one family with no `From` of its own (`unsigned`), widening
        // is the kernel's raw resize, as `unsigned<32>(x)` is: `total +
        // arr[0]` took the wider type with the element's layout (#407).
        if context.functions.impl_owner_of(*family).0 != source {
            return None;
        }
        let operand = value_ref_with_type(expression, process, context, Some(&source_type));
        return Some(push_converted(
            span,
            target.clone(),
            *len,
            ProcessValueKind::RawResize { operand },
            context,
        ));
    };
    let first_value = context.process_ir.values.len();
    let operand = value_ref_with_type(expression, process, context, Some(&source_type));
    let number = |value: i64| {
        let literal = ast::Expr::Int {
            text: value.unsigned_abs().to_string(),
            span,
        };
        if value < 0 {
            ast::Expr::Unary {
                op: ast::UnOp::Neg,
                rhs: Box::new(literal),
                span,
            }
        } else {
            literal
        }
    };
    let index = ast::Expr::Range {
        lo: Box::new(number(low + i64::from(*len) - 1)),
        hi: Box::new(number(*low)),
        span,
    };
    inline_with_self_format(
        function,
        *family,
        &index,
        &[operand],
        span,
        first_value,
        process,
        context,
        Some(target),
        context.resolved.declared(function.name.span),
    )
}

/// Whether a checked type says something: not an error, and not a generic
/// body's abstract type parameter.
/// The signals of `field` among the leaves of the struct signal `base`:
/// `b.tag`'s, for `self.tag` in a method called on `b`. A leaf's path is the
/// struct's, then the field's name. The struct's own path is the longest
/// prefix of every leaf's after which each goes on with one of its fields;
/// its fields are as it was declared there (a port seen through a view), or
/// as its type gives them.
fn field_signals(
    base: ProcessValueId,
    field: &str,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
) -> Option<(Vec<SignalId>, ProcessSignalState)> {
    let value = context.process_ir.values.get(base.0 as usize)?;
    let ProcessValueKind::Signal { signals, state } = &value.kind else {
        return None;
    };
    let paths = signals
        .iter()
        .map(|id| Some(context.design.signals.get(id.0 as usize)?.path.as_str()))
        .collect::<Option<Vec<_>>>()?;
    let first = *paths.first()?;
    // A struct of one field is read as that field's one signal, whose own
    // layout is the field's: the type's layout is the struct's.
    let typed = value
        .ty
        .as_ref()
        .and_then(|ty| process_layout_for_type(ty, span, context))
        .filter(|layout| matches!(layout.kind, LayoutKind::Struct { .. }));
    let component = |rest: &str| rest[..rest.find(['.', '[']).unwrap_or(rest.len())].to_string();
    let fields_of = |layout: &crate::ir::SourceLayout| match &layout.kind {
        LayoutKind::Struct { fields, .. } => Some(
            fields
                .iter()
                .map(|member| member.name.clone())
                .collect::<Vec<_>>(),
        ),
        _ => None,
    };
    let (struct_path, _) = first
        .match_indices('.')
        .map(|(at, _)| at)
        .rev()
        .find_map(|at| {
            let prefix = &first[..at];
            let fields = context
                .design
                .source_layouts
                .get(prefix)
                .and_then(fields_of)
                .or_else(|| typed.as_ref().and_then(fields_of))?;
            paths
                .iter()
                .all(|path| {
                    path.strip_prefix(prefix)
                        .and_then(|rest| rest.strip_prefix('.'))
                        .is_some_and(|rest| fields.contains(&component(rest)))
                })
                .then_some((at, fields))
        })
        .filter(|(_, fields)| fields.iter().any(|name| name == field))?;
    let leaves: Vec<SignalId> = signals
        .iter()
        .zip(&paths)
        .filter(|(_, path)| component(&path[struct_path + 1..]) == field)
        .map(|(id, _)| *id)
        .collect();
    (!leaves.is_empty()).then_some((leaves, *state))
}

/// `ty` with the type parameters the active inline binds put in: `self.v`
/// of a `Box<T>` method, checked as `T`, is an `unsigned<8>` on a
/// `Box<unsigned<8>>`.
fn bind_type_parameters(ty: crate::types::Ty, context: &LoweringContext<'_>) -> crate::types::Ty {
    use crate::types::{Ty, TypeArgument};
    fn bind(ty: Ty, bound: &[(crate::resolve::DefId, TypeArgument)]) -> Ty {
        let argument = |parameter| {
            (bound.iter().rev())
                .find_map(|(definition, argument)| (*definition == parameter).then_some(argument))
        };
        match ty {
            Ty::Named(id, None) => match argument(id) {
                Some(TypeArgument::Type(bound)) => bound.clone(),
                _ => Ty::Named(id, None),
            },
            Ty::Named(id, Some(arguments)) => Ty::Named(
                id,
                Some(
                    (arguments.iter())
                        .map(|(parameter, argument)| {
                            let argument = match argument {
                                TypeArgument::Type(ty) => {
                                    TypeArgument::Type(bind(ty.clone(), bound))
                                }
                                value => value.clone(),
                            };
                            (*parameter, argument)
                        })
                        .collect(),
                ),
            ),
            Ty::Array {
                elem,
                len,
                family,
                low,
            } => Ty::Array {
                elem: Box::new(bind(*elem, bound)),
                len,
                family,
                low,
            },
            Ty::Tuple(items) => {
                Ty::Tuple(items.into_iter().map(|item| bind(item, bound)).collect())
            }
            other => other,
        }
    }
    match context.generic_arguments.last() {
        Some(bound) if !bound.is_empty() => bind(ty, bound),
        _ => ty,
    }
}

fn is_concrete_type(ty: &crate::types::Ty, context: &LoweringContext<'_>) -> bool {
    match ty {
        crate::types::Ty::Error => false,
        crate::types::Ty::Named(id, ..) => {
            context.resolved.kind_of(*id) != Some(crate::resolve::DefKind::Param)
        }
        _ => true,
    }
}

fn process_value_type(
    value: ProcessValueId,
    context: &LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    let usable = |ty: &&crate::types::Ty| !matches!(ty, crate::types::Ty::Error);
    let process_value = context.process_ir.values.get(value.0 as usize)?;
    process_value
        .ty
        .as_ref()
        .filter(usable)
        .cloned()
        .or_else(|| match &process_value.kind {
            ProcessValueKind::Storage(storage) => process_value_type_for_storage(*storage, context),
            ProcessValueKind::StorageState { storage, state } => match state {
                ProcessSignalState::Old => process_value_type_for_storage(*storage, context),
                ProcessSignalState::Event => bool_type(context.resolved),
                ProcessSignalState::Current => None,
            },
            ProcessValueKind::Local { process, local } => context
                .process_ir
                .processes
                .get(process.0 as usize)
                .and_then(|process| process.locals.get(local.0 as usize))
                .and_then(|local| {
                    local.ty.clone().or_else(|| {
                        local
                            .layout
                            .as_ref()
                            .and_then(|layout| process_type_from_layout(layout, context.functions))
                    })
                }),
            ProcessValueKind::Signal {
                state: ProcessSignalState::Event,
                ..
            } => bool_type(context.resolved),
            ProcessValueKind::Signal { signals, .. } => {
                let [signal] = signals.as_slice() else {
                    return None;
                };
                let path = &context.design.signals.get(signal.0 as usize)?.path;
                context
                    .design
                    .source_layouts
                    .get(path)
                    .and_then(|layout| process_type_from_layout(layout, context.functions))
            }
            kind => process_kind_type(kind, context).or_else(|| {
                process_value_source_layout(value, context.process_ir)
                    .and_then(|layout| process_type_from_layout(layout, context.functions))
            }),
        })
}

/// In an inlined body, record a local that holds a constant: `let f:
/// integer = 0 - self::low;` with nothing after it writing `f`. A condition
/// on it (`if f + f + 6 > 62` in `float`'s `sqrt`) then folds, through
/// [`if_condition`], and only the branch it takes is built.
fn bind_constant_let(
    declaration: &ast::LetDecl,
    rest: &[Stmt],
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
) {
    let Some(value) = declaration.value.as_ref() else {
        return;
    };
    let Some(definition) = context.resolved.declared(declaration.name.span) else {
        return;
    };
    let key = (context.value_bindings.len(), definition);
    // A previous inline of the same body at this depth recorded its own.
    context.constant_lets.remove(&key);
    if context.value_bindings.is_empty()
        || !plain_arithmetic(value)
        || !matches!(
            declaration
                .ty
                .as_ref()
                .and_then(|ty| process_declared_type(ty, context)),
            Some(crate::types::Ty::Integer)
        )
    {
        return;
    }
    if may_write(rest, definition, context.resolved, context.functions, 0) {
        return;
    }
    let lowered = value_ref_with_type(value, process, context, Some(&crate::types::Ty::Integer));
    let Some(constant) = arena_constant_integer(lowered, &context.process_ir.values)
        .and_then(|constant| i64::try_from(constant).ok())
        .and_then(|constant| u64::try_from(constant).ok())
    else {
        return;
    };
    let bound = push_value(
        declaration.span,
        Some(crate::types::Ty::Integer),
        Some(64),
        ProcessValueKind::Number(ProcessNumber::Integer(vec![constant])),
        context,
    );
    context.constant_lets.insert(key, bound);
}

/// Lower an `if`'s condition. One of plain arithmetic that does not fold as
/// read is lowered again with this body's constant locals in place of the
/// locals: if that folds, the `if` is decided.
fn if_condition(
    condition: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let read = value_ref(condition, process, context);
    if arena_constant_integer(read, &context.process_ir.values).is_some()
        || !plain_arithmetic(condition)
    {
        return read;
    }
    let depth = context.value_bindings.len();
    let constants = context
        .constant_lets
        .iter()
        .filter(|((at, _), _)| *at == depth)
        .map(|((_, definition), value)| (*definition, *value))
        .collect::<std::collections::HashMap<_, _>>();
    if constants.is_empty() {
        return read;
    }
    context.value_bindings.push(constants);
    let decided = value_ref(condition, process, context);
    context.value_bindings.pop();
    if arena_constant_integer(decided, &context.process_ir.values).is_some() {
        decided
    } else {
        read
    }
}

/// Whether `expression` is plain integer arithmetic over literals, names
/// and type attributes, which lowers again to the same values and nothing
/// else: no call, index or division whose run-time check a second lowering
/// would repeat.
fn plain_arithmetic(expression: &ast::Expr) -> bool {
    match expression {
        ast::Expr::Int { .. } | ast::Expr::Path(_) | ast::Expr::SysAttr { .. } => true,
        ast::Expr::Unary { rhs, .. } => plain_arithmetic(rhs),
        ast::Expr::Binary { op, lhs, rhs, .. } => {
            !matches!(op, ast::BinOp::Div | ast::BinOp::Rem)
                && plain_arithmetic(lhs)
                && plain_arithmetic(rhs)
        }
        _ => false,
    }
}

/// Whether `statements` may write the local `definition`: an assignment
/// whose target names it, a loop variable or declaration that shadows it, a
/// method called on it, or a call handed it whose function writes that
/// parameter (a parameter is a place: `fn put(t: integer) { t = 1; }`) or
/// cannot be looked into. Errs toward "may".
fn may_write(
    statements: &[Stmt],
    definition: crate::resolve::DefId,
    resolved: &Resolved,
    functions: &crate::ir::FunctionIndex<'_>,
    depth: u32,
) -> bool {
    if depth > 8 {
        return true;
    }
    // Whether `function` may write its parameter at `index`.
    let writes_parameter = |function: &ast::FnDecl, index: usize| {
        let (Some(body), Some(parameter)) = (
            function.body.as_ref(),
            function
                .params
                .iter()
                .filter(|parameter| !parameter.is_self)
                .nth(index)
                .and_then(|parameter| parameter.name.as_ref()),
        ) else {
            return true;
        };
        let Some(parameter) = resolved.declared(parameter.span) else {
            return true;
        };
        may_write(&body.stmts, parameter, resolved, functions, depth + 1)
    };
    let names = |expression: &ast::Expr| {
        let mut found = false;
        crate::syntax::walk::visit_expr(&mut expression.clone(), &mut |e: &mut ast::Expr| {
            found |= matches!(e, ast::Expr::Path(path) if resolved.resolved(path.span) == Some(definition));
            !found
        });
        found
    };
    // In an expression: a call that is handed the local or called on it, and
    // any statement inside a `match` arm.
    let expression_writes = |expression: &ast::Expr| {
        let mut writes = false;
        crate::syntax::walk::visit_expr(&mut expression.clone(), &mut |e: &mut ast::Expr| {
            match e {
                ast::Expr::Call { callee, args, .. } => {
                    let function = matches!(callee.as_ref(), ast::Expr::Path(_))
                        .then(|| functions.get(callee))
                        .flatten();
                    // `unsigned<8>(x)`, `integer(x)`: a conversion takes a value.
                    let conversion = function.is_none()
                        && match callee.as_ref() {
                            ast::Expr::Path(path) => Some(path),
                            ast::Expr::Index { base, .. } => match base.as_ref() {
                                ast::Expr::Path(path) => Some(path),
                                _ => None,
                            },
                            _ => None,
                        }
                        .and_then(|path| resolved.resolved(path.span))
                        .and_then(|id| resolved.kind_of(id))
                        .is_some_and(|kind| {
                            matches!(
                                kind,
                                crate::resolve::DefKind::Builtin
                                    | crate::resolve::DefKind::Struct
                                    | crate::resolve::DefKind::Enum
                                    | crate::resolve::DefKind::TypeAlias
                                    | crate::resolve::DefKind::Param
                            )
                        });
                    writes |= matches!(callee.as_ref(), ast::Expr::Field { base, .. } if names(base))
                        || !conversion
                            && args.iter().enumerate().any(|(index, argument)| {
                                names(argument)
                                    && function
                                        .is_none_or(|function| writes_parameter(function, index))
                            });
                }
                ast::Expr::Match { arms, .. } => {
                    writes |= arms.iter().any(|arm| {
                        may_write(&arm.body.stmts, definition, resolved, functions, depth)
                    });
                }
                _ => {}
            }
            !writes
        });
        writes
    };
    let block =
        |block: &ast::Block| may_write(&block.stmts, definition, resolved, functions, depth);
    statements.iter().any(|statement| match statement {
        Stmt::Let(declaration) => {
            resolved.declared(declaration.name.span) == Some(definition)
                || declaration.value.as_ref().is_some_and(&expression_writes)
        }
        Stmt::Use(_) => false,
        Stmt::Process(process) => block(&process.body),
        Stmt::Assign {
            target,
            value,
            after,
            ..
        } => {
            names(target)
                || expression_writes(value)
                || after.as_ref().is_some_and(&expression_writes)
        }
        Stmt::If(chain) => {
            let mut chain = Some(chain);
            let mut writes = false;
            while let Some(link) = chain {
                writes |= expression_writes(&link.cond) || block(&link.then);
                chain = match link.else_.as_deref() {
                    Some(ElseBranch::If(next)) => Some(next),
                    Some(ElseBranch::Block(last)) => {
                        writes |= block(last);
                        None
                    }
                    None => None,
                };
            }
            writes
        }
        Stmt::Match(m) => {
            expression_writes(&m.scrutinee) || m.arms.iter().any(|arm| block(&arm.body))
        }
        Stmt::For {
            var, range, body, ..
        } => {
            resolved.declared(var.span) == Some(definition)
                || expression_writes(range)
                || block(body)
        }
        Stmt::While { cond, body, .. } => expression_writes(cond) || block(body),
        Stmt::Expr(expression) => expression_writes(expression),
        Stmt::Return { value, .. } => value.as_ref().is_some_and(&expression_writes),
    })
}

/// Lower an `if` chain into a two-way branch plus a join block, returning
/// the join.
fn lower_if(
    statement: &ast::IfStmt,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let condition = if_condition(&statement.cond, process, context);
    // A condition on formats (`self::high - self::low + 1 > 64` in `float`'s
    // `sqrt`) is constant: only the branch it takes is lowered. Both were,
    // so every call carried the other format's path: `float_sqrt_test`'s
    // testbench held 769k LLVM instructions, most of them a 256-bit root
    // that never ran.
    if let Some(taken) = arena_constant_integer(condition, &context.process_ir.values) {
        let branch = process.push_block();
        process.blocks[block.0 as usize].terminator = ProcessTerminator::Goto(branch);
        return match (taken != 0, statement.else_.as_deref()) {
            (true, _) => lower_statements(&statement.then.stmts, context, process, branch),
            (false, Some(ElseBranch::Block(block))) => {
                lower_statements(&block.stmts, context, process, branch)
            }
            (false, Some(ElseBranch::If(statement))) => {
                lower_if(statement, context, process, branch)
            }
            (false, None) => Some(branch),
        };
    }
    let then_block = process.push_block();
    let else_block = process.push_block();
    process.blocks[block.0 as usize].terminator = ProcessTerminator::Branch {
        condition,
        then_block,
        else_block,
    };

    let then_tail = lower_statements(&statement.then.stmts, context, process, then_block);
    let else_tail = match statement.else_.as_deref() {
        Some(ElseBranch::Block(block)) => {
            lower_statements(&block.stmts, context, process, else_block)
        }
        Some(ElseBranch::If(statement)) => lower_if(statement, context, process, else_block),
        None => Some(else_block),
    };

    if then_tail.is_none() && else_tail.is_none() {
        return None;
    }
    let join = process.push_block();
    if let Some(tail) = then_tail {
        process.blocks[tail.0 as usize].terminator = ProcessTerminator::Goto(join);
    }
    if let Some(tail) = else_tail {
        process.blocks[tail.0 as usize].terminator = ProcessTerminator::Goto(join);
    }
    Some(join)
}

/// The value of an assignment: source to lower against the target's type, or
/// a value already lowered (one position of a tuple).
enum AssignedValue<'e> {
    Source(&'e ast::Expr),
    Lowered(ProcessValueId),
}

/// `{x, y} = v` where every part is a signal: each part takes its elements
/// of `v`, from the top of its bits (the highest label) down, as a write of
/// its own, as a concatenation is read. The writes are staged, so
/// no part sees another's. `None` where a part is not a signal, or the
/// elements do not divide by label.
fn assign_signal_parts(
    target: &ast::Expr,
    parts: &[ast::Expr],
    value: &AssignedValue<'_>,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<Option<ProcessBlockId>> {
    if parts.is_empty()
        || parts.iter().any(|part| {
            !matches!(
                assignment_semantics(part, process, context),
                ProcessAssignment::StagedSignal
            )
        })
    {
        return None;
    }
    let counts = (parts.iter())
        .map(
            |part| match context.typed.expr_type(ast::expr_span(part))? {
                crate::types::Ty::Array { len, .. } if *len > 0 => Some(*len),
                crate::types::Ty::Named(..) => Some(1),
                _ => None,
            },
        )
        .collect::<Option<Vec<u32>>>()?;
    // A place is read as it is stored, its bits split from the top, as the
    // evaluator splits it: converted to the concatenation's type, an array's
    // leftmost element would be the top instead. Any other value is worked
    // out as the concatenation's type.
    let whole = context.typed.expr_type(ast::expr_span(target)).cloned();
    let assigned = match value {
        AssignedValue::Source(value) if process_connection_is_place(value) => {
            let span = ast::expr_span(value);
            let held = !context.widening.insert(span);
            let place = value_ref(value, process, context);
            if !held {
                context.widening.remove(&span);
            }
            place
        }
        AssignedValue::Source(value) => {
            value_ref_with_type(value, process, context, whole.as_ref())
        }
        AssignedValue::Lowered(value) => *value,
    };
    let whole_layout = process_value_source_layout(assigned, context.process_ir)
        .cloned()
        .or_else(|| {
            whole
                .as_ref()
                .and_then(|ty| process_layout_for_type(ty, span, context))
        });
    let range = match whole_layout.as_ref()?.kind {
        LayoutKind::Packed {
            range: Some(range), ..
        }
        | LayoutKind::Array {
            range: Some(range), ..
        } => range,
        _ => return None,
    };
    if u32::try_from(range.len()?).ok()? != counts.iter().sum::<u32>() {
        return None;
    }
    let step = |label: i64, by: u32| label - i64::from(by);
    let mut label = range.left.max(range.right);
    let mut slices = Vec::with_capacity(parts.len());
    for (part, count) in parts.iter().zip(&counts) {
        let ty = context.typed.expr_type(ast::expr_span(part)).cloned();
        let place = value_ref(part, process, context);
        let width = context.process_ir.values[place.0 as usize].bit_width;
        let last = step(label, count - 1);
        // A slice is written in the direction its value is declared.
        let (left, right) = match range.ascending() {
            true => (last, label),
            false => (label, last),
        };
        let kind = match count {
            1 => ProcessValueKind::Index {
                base: assigned,
                index: push_value(
                    span,
                    Some(crate::types::Ty::Integer),
                    Some(64),
                    ProcessValueKind::Number(ProcessNumber::Integer(vec![label as u64])),
                    context,
                ),
            },
            _ => ProcessValueKind::PackedSlice {
                base: assigned,
                left,
                right,
            },
        };
        slices.push(push_value(span, ty, width, kind, context));
        label = step(last, 1);
    }
    let mut block = block;
    for (part, slice) in parts.iter().zip(slices) {
        match assign_process_value(
            part,
            AssignedValue::Lowered(slice),
            None,
            span,
            context,
            process,
            block,
        ) {
            Some(next) => block = next,
            None => return Some(None),
        }
    }
    Some(Some(block))
}

/// Assign `value` to the place `target` names: a staged signal write, an
/// immediate local store, or a scheduled one with `after`; a write that
/// drives the design at time zero settles before the process continues.
fn assign_process_value(
    target: &ast::Expr,
    value: AssignedValue<'_>,
    after: Option<&ast::Expr>,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    if let (ast::Expr::Concat { parts, .. }, None) = (target, after) {
        if let Some(next) =
            assign_signal_parts(target, parts, &value, span, context, process, block)
        {
            return next;
        }
    }
    let source_semantics = assignment_semantics(target, process, context);
    let target_type = context.typed.expr_type(ast::expr_span(target)).cloned();
    let source_target = target;
    let target = value_ref(source_target, process, context);
    let target_type = target_type
        .filter(|ty| !matches!(ty, crate::types::Ty::Error))
        // A connected port: no expression names it, so it has the type it was
        // declared with.
        .or_else(|| declared_signal_type(source_target, target, context))
        .or_else(|| process_value_type(target, context));
    // A `string` parameter bound to a fixed `Char[N]` argument writes that
    // argument's storage: `s = "world"` is a `Char[5]`, not a runtime handle
    // written over it (#737).
    let fixed_string = |ty: &crate::types::Ty| {
        matches!(ty, crate::types::Ty::Array { elem, len, family: None, .. }
            if *len > 0 && matches!(elem.as_ref(), crate::types::Ty::Char))
    };
    let runtime_string = |ty: &crate::types::Ty| {
        matches!(ty, crate::types::Ty::Array { elem, len: 0, family: None, .. }
            if matches!(elem.as_ref(), crate::types::Ty::Char))
    };
    // A generic struct's field (`v.e: [T; N]` of a `V<integer, 3>`) is typed as
    // declared, its parameters open; the place holds what they bound.
    let open = |ty: &crate::types::Ty| match ty {
        crate::types::Ty::Array { elem, len, .. } => {
            *len == 0
                || holds_open_vector(elem)
                || matches!(elem.as_ref(), crate::types::Ty::Named(id, _)
                    if context.resolved.kind_of(*id) == Some(crate::resolve::DefKind::Param))
        }
        _ => false,
    };
    let target_type = match (target_type, process_value_type(target, context)) {
        (Some(declared), Some(place)) if runtime_string(&declared) && fixed_string(&place) => {
            Some(place)
        }
        (Some(declared), _) if !runtime_string(&declared) && open(&declared) => {
            process_value_source_layout(target, context.process_ir)
                .and_then(|layout| process_type_from_layout(layout, context.functions))
                .filter(|place| matches!(place, crate::types::Ty::Array { len, .. } if *len > 0))
                .or(Some(declared))
        }
        (declared, _) => declared,
    };
    // The text a source value spells, by its own checked type: lowered, a
    // literal takes the place's length.
    let written = match &value {
        AssignedValue::Source(value) => context.typed.expr_type(ast::expr_span(value)).cloned(),
        AssignedValue::Lowered(_) => None,
    };
    let semantics =
        process_place_assignment(target, context.process_ir).unwrap_or(source_semantics);
    let settle = after.is_none()
        && matches!(process.activation, ProcessActivation::TimeZero)
        && (assignment_drives_design_value(target, context.process_ir)
            || assignment_drives_design_source(source_target, process, context));
    let value = match value {
        AssignedValue::Source(value) => {
            let ty = literal_type(value, target_type.as_ref());
            let lowered = value_ref_with_type(
                value,
                process,
                context,
                ty.as_ref().or(target_type.as_ref()),
            );
            // A literal for a runtime array is built in a local first.
            if ty.is_some() {
                cfg_calls::frame_copy(lowered, process, context, block)
            } else {
                lowered
            }
        }
        AssignedValue::Lowered(value) => value,
    };
    // `fixed = xs`: a runtime array copied element by element (#457).
    if let Some(crate::types::Ty::Array {
        elem,
        len,
        family: None,
        ..
    }) = target_type.as_ref()
    {
        if *len > 0
            && !matches!(elem.as_ref(), crate::types::Ty::Char)
            && process_value_is_runtime_string(value, process, context)
        {
            let (element, length) = (elem.as_ref().clone(), *len);
            copy_runtime_into_fixed(
                |process, context| Some(value_ref(source_target, process, context)),
                length,
                &element,
                value,
                span,
                process,
                block,
                context,
            )?;
            return Some(block);
        }
    }
    // A `Char[]` parameter is its argument, length and all: `s = "hi"` into
    // a 5-character argument wrote 2 into 5 and stopped the run (#778).
    if let (Some(crate::types::Ty::Array { len: place, .. }), Some(written)) =
        (target_type.as_ref(), written)
    {
        if let crate::types::Ty::Array { len, .. } = &written {
            if target_type.as_ref().is_some_and(fixed_string)
                && fixed_string(&written)
                && len != place
            {
                context.rejected.borrow_mut().push(
                    crate::diag::Diagnostic::error(format!(
                        "`{}` holds {place} characters here, but this writes {len}",
                        crate::syntax::pretty::expr_string(source_target)
                    ))
                    .with_code(crate::diag::codes::TYPE_MISMATCH)
                    .at(span)
                    .help(
                        "a `[Char]` parameter is its argument, with its length; write text \
                         of that length, or return a new value instead",
                    ),
                );
                return None;
            }
        }
    }
    // `xs[i] = v` on a runtime array writes the element in place; a write
    // into part of one (`xs[i][j] = v`) updates a copy of the element first.
    if let Some((element, rest)) = runtime_element_place(target, context) {
        let ProcessValueKind::HostCall { arguments, .. } =
            &context.process_ir.values[element.0 as usize].kind
        else {
            unreachable!()
        };
        let (handle, index) = (arguments[0], arguments[1]);
        // In a generic body, that of the store this call has.
        let element_type = store_element_type(handle, process, context).or_else(|| {
            runtime_array_element(process_value_type(handle, context).as_ref()).cloned()
        });
        if after.is_none() && element_type.is_some() {
            let value = match element_type {
                Some(element_type) if rest.is_none() => {
                    let value = runtime_array_copy(value, Some(&element_type), context);
                    let value = elements::own(value, process, block, context);
                    ranges::stored(handle, value, process, context)
                }
                _ => value,
            };
            let value = match rest {
                None => value,
                Some(rest) => {
                    let copy = cfg_calls::frame_copy(element, process, context, block);
                    let place = rebase_place(rest, element, copy, context);
                    let value =
                        ranges::stored_part(handle, (rest, element), value, process, context);
                    process.blocks[block.0 as usize].instructions.push(
                        ProcessInstruction::Assign {
                            semantics: ProcessAssignment::ImmediateLocal,
                            driver_context: None,
                            target: place,
                            value,
                            span,
                        },
                    );
                    copy
                }
            };
            let store = push_value(
                span,
                Some(crate::types::Ty::Integer),
                Some(64),
                ProcessValueKind::HostCall {
                    operation: ProcessHostValueOp::ArrayStore,
                    arguments: vec![handle, index, value],
                },
                context,
            );
            cfg_calls::frame_copy(store, process, context, block);
            return Some(block);
        }
    }
    let value = runtime_array_copy(value, target_type.as_ref(), context);
    let value = ranges::written(target, value, process, context);
    let driver_context = matches!(
        semantics,
        ProcessAssignment::StagedSignal | ProcessAssignment::PerPlace
    )
    .then_some(process.id.0);
    let instruction = match after {
        Some(delay) => ProcessInstruction::Schedule {
            driver_context,
            target,
            value,
            delay: value_ref(delay, process, context),
            span,
        },
        None => ProcessInstruction::Assign {
            semantics,
            driver_context,
            target,
            value,
            span,
        },
    };
    let immediate = matches!(
        instruction,
        ProcessInstruction::Assign {
            semantics: ProcessAssignment::ImmediateLocal,
            ..
        }
    );
    process.blocks[block.0 as usize]
        .instructions
        .push(instruction);
    if immediate {
        if let Some(layout) = context.process_ir.value_layouts[target.0 as usize].clone() {
            copy_store_fields(target, &layout, span, process, block, context);
        }
    }
    if settle {
        let resume = process.push_block();
        process.blocks[block.0 as usize].terminator = ProcessTerminator::Suspend {
            operation: ProcessSuspendOp::Settle,
            arguments: Vec::new(),
            resume,
            span,
        };
        Some(resume)
    } else {
        Some(block)
    }
}

/// `(q, r) = e;` in a process: `e` is evaluated once into a hidden local of
/// the tuple's type, then each named position is assigned its part, so
/// `(a, b) = (b, a);` swaps.
fn lower_tuple_assign(
    target: &ast::Expr,
    value: &ast::Expr,
    after: Option<&ast::Expr>,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    // `(y1, _) = ('1', '0')`: position by position, `_` skipped, when no
    // target is read on the right (a swap must read first). A wildcard of a
    // tuple literal had no place to lower to (#263).
    if after.is_none() {
        if let Some(parts) = super::control::tuple_literal_parts(target, value) {
            let written: Vec<String> = parts
                .iter()
                .filter_map(|part| match part {
                    Stmt::Assign { target, .. } => Some(crate::syntax::pretty::expr_string(target)),
                    _ => None,
                })
                .collect();
            // By root name: `(arr[0], arr[1]) = (arr[1], arr[0])` and
            // `(s.a, s.b) = (s.b, s.a)` read what they write, which the
            // whole target's text (`arr[0]`) never matched as a word (#450).
            // Staging a pair that does not overlap only costs a local.
            let root = |text: &str| -> String {
                text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .next()
                    .unwrap_or("")
                    .to_string()
            };
            let read = crate::syntax::pretty::expr_string(value);
            let overlaps = written.iter().any(|name| {
                let name = root(name);
                read.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .any(|word| !word.is_empty() && word == name)
            });
            if !overlaps {
                let mut block = block;
                for part in &parts {
                    block = lower_statement(part, context, process, block)?;
                }
                return Some(block);
            }
        }
    }
    // Each position's type: the target's where it names one, the value's
    // where the target is `_`.
    fn merge(
        target: Option<&crate::types::Ty>,
        value: Option<&crate::types::Ty>,
    ) -> Option<crate::types::Ty> {
        match (target, value) {
            (Some(crate::types::Ty::Tuple(targets)), value) => {
                let values = match value {
                    Some(crate::types::Ty::Tuple(values)) => values.iter().map(Some).collect(),
                    _ => vec![None; targets.len()],
                };
                targets
                    .iter()
                    .zip(values)
                    .map(|(target, value)| merge(Some(target), value))
                    .collect::<Option<Vec<_>>>()
                    .map(crate::types::Ty::Tuple)
            }
            (Some(crate::types::Ty::Error) | None, value) => value.cloned(),
            (Some(target), _) => Some(target.clone()),
        }
    }
    // A position the checker could not type (a generic call's `T` under a
    // `_`) is read from the lowered value's own layout instead.
    fn complete(ty: &crate::types::Ty) -> bool {
        match ty {
            crate::types::Ty::Tuple(elems) => elems.iter().all(complete),
            crate::types::Ty::Error => false,
            _ => true,
        }
    }
    let checked = merge(
        context.typed.expr_type(ast::expr_span(target)),
        context.typed.expr_type(ast::expr_span(value)),
    )
    .filter(complete);
    let initializer = value_ref_with_type(value, process, context, checked.as_ref());
    let layout = checked
        .as_ref()
        .and_then(|ty| process_layout_for_type(ty, span, context))
        .or_else(|| operand_source_layout(initializer, process, context));
    let ty = checked.or_else(|| {
        layout
            .as_ref()
            .and_then(|layout| process_type_from_layout(layout, context.functions))
    });
    let (Some(ty), Some(layout)) = (ty, layout) else {
        // Fail closed: validation rejects the invalid value, rather than the
        // rest of the process silently disappearing.
        let invalid = unsupported_process_value(span, None, context);
        process.blocks[block.0 as usize]
            .instructions
            .push(ProcessInstruction::Runtime {
                operation: ProcessRuntimeOp::Call("<tuple assignment>".to_string()),
                arguments: vec![invalid],
                format: None,
                span,
            });
        return Some(block);
    };
    let local = ProcessLocalId(process.locals.len() as u32);
    process.locals.push(ProcessLocal {
        id: local,
        name: crate::syntax::pretty::expr_string(target),
        source: None,
        span,
        scope: None,
        ty: Some(ty.clone()),
        layout: Some(layout),
        known: false,
    });
    process.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Declare {
            local,
            initializer: Some(initializer),
            span,
        });
    let width = process.locals[local.0 as usize]
        .layout
        .as_ref()
        .and_then(SourceLayout::packed_width);
    let whole = push_value(
        span,
        Some(ty.clone()),
        width,
        ProcessValueKind::Local {
            process: process.id,
            local,
        },
        context,
    );
    assign_tuple_parts(target, whole, &ty, after, span, context, process, block)
}

/// Assign each named position of a tuple target its part of `whole`.
#[allow(clippy::too_many_arguments)]
fn assign_tuple_parts(
    target: &ast::Expr,
    whole: ProcessValueId,
    ty: &crate::types::Ty,
    after: Option<&ast::Expr>,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    mut block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let (ast::Expr::Tuple { elems, .. }, crate::types::Ty::Tuple(types)) = (target, ty) else {
        return None;
    };
    for (index, (position, ty)) in elems.iter().zip(types).enumerate() {
        if matches!(position, ast::Expr::Path(path)
            if matches!(path.segments.as_slice(), [only] if only.text == "_"))
        {
            continue;
        }
        let kind = ProcessValueKind::Field {
            base: whole,
            field: index.to_string(),
        };
        let width = process_layout_for_type(ty, span, context)
            .and_then(|layout| layout.packed_width())
            .or_else(|| source_value_width(&kind, Some(ty), process, context));
        let part = push_value(span, Some(ty.clone()), width, kind, context);
        block = match position {
            ast::Expr::Tuple { .. } => {
                assign_tuple_parts(position, part, ty, after, span, context, process, block)?
            }
            place => assign_process_value(
                place,
                AssignedValue::Lowered(part),
                after,
                span,
                context,
                process,
                block,
            )?,
        };
    }
    Some(block)
}

/// Lower a `match` into one block per arm plus a join block. A statement
/// match with no wildcard arm can fall through, so the terminator keeps a
/// continuation block for that case.
fn lower_match(
    statement: &ast::MatchStmt,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    // `match x {}` takes no arm, so control continues; a `Match` with no arms
    // has no native form and left the process unlowered (#145).
    // ponytail: the scrutinee is not evaluated, so a call in it is skipped.
    if statement.arms.is_empty() {
        return Some(block);
    }
    let scrutinee_type = context
        .typed
        .expr_type(ast::expr_span(&statement.scrutinee))
        .cloned();
    if match_needs_guards(&statement.arms, scrutinee_type.as_ref(), context) {
        return lower_guarded_match(statement, scrutinee_type.as_ref(), context, process, block);
    }
    let mut arms = Vec::with_capacity(statement.arms.len());
    for arm in &statement.arms {
        arms.push(ProcessMatchArm {
            pattern: lower_pattern(&arm.pattern, scrutinee_type.as_ref(), context),
            block: process.push_block(),
            span: arm.span,
        });
    }
    let exhaustive = statement
        .arms
        .iter()
        .any(|arm| pattern_has_wildcard(&arm.pattern));
    let fallback = (!exhaustive).then(|| process.push_block());
    let scrutinee = value_ref(&statement.scrutinee, process, context);
    process.blocks[block.0 as usize].terminator = ProcessTerminator::Match {
        scrutinee,
        arms: arms.clone(),
        fallback,
        covered: context.typed.covers_match(statement.span),
    };

    let mut tails = Vec::new();
    for (source, lowered) in statement.arms.iter().zip(&arms) {
        if let Some(tail) = lower_statements(&source.body.stmts, context, process, lowered.block) {
            tails.push(tail);
        }
    }
    if let Some(fallback) = fallback {
        tails.push(fallback);
    }
    if tails.is_empty() {
        return None;
    }

    let join = process.push_block();
    for tail in tails {
        process.blocks[tail.0 as usize].terminator = ProcessTerminator::Goto(join);
    }
    Some(join)
}

/// Convert an AST pattern into its process-IR form.
fn lower_pattern(
    pattern: &ast::Pattern,
    scrutinee_type: Option<&crate::types::Ty>,
    context: &LoweringContext<'_>,
) -> ProcessPattern {
    match pattern {
        ast::Pattern::Variant { .. } => ProcessPattern::Wildcard,
        ast::Pattern::Wildcard => ProcessPattern::Wildcard,
        ast::Pattern::Path(path) => {
            let definition = context.resolved.resolved(path.span);
            // By the enum it is named through: a type alias has its variants.
            (context.functions.declarations().enum_variant(path))
                .and_then(|(owner, variant)| variant_code(owner, variant, context))
                .map(|code| ProcessNumber::Integer(vec![code]))
                .or_else(|| definition_number(definition?, context))
                .map_or_else(
                    || ProcessPattern::Path {
                        definition,
                        segments: path
                            .segments
                            .iter()
                            .map(|segment| segment.text.clone())
                            .collect(),
                    },
                    ProcessPattern::Number,
                )
        }
        ast::Pattern::BitPattern { text, .. } => crate::syntax::bit_pattern_mask(text).map_or_else(
            || ProcessPattern::BitPattern(text.clone()),
            |(mask, value)| ProcessPattern::BitMask { mask, value },
        ),
        ast::Pattern::Or { alts, .. } => ProcessPattern::Or(
            alts.iter()
                .map(|pattern| lower_pattern(pattern, scrutinee_type, context))
                .collect(),
        ),
        ast::Pattern::Range { lo, hi, .. } => ProcessPattern::Range {
            left: *lo,
            right: *hi,
        },
        ast::Pattern::CharLit { ch, .. } => character_number(*ch, scrutinee_type, context)
            .map_or(ProcessPattern::Char(*ch), ProcessPattern::Number),
        // Expression bounds and tuples lower as guards
        // (`lower_guarded_match`); reaching here is a fail-closed unsupported
        // pattern.
        ast::Pattern::Bounds { .. } | ast::Pattern::Tuple { .. } => ProcessPattern::Path {
            definition: None,
            segments: Vec::new(),
        },
    }
}

/// Whether a match needs its arms as conditions rather than decoded
/// patterns: an expression range (through `Ord`), or a bit pattern on a type
/// that says how it matches (`Match`).
fn match_needs_guards(
    arms: &[ast::MatchArm],
    scrutinee_type: Option<&crate::types::Ty>,
    context: &LoweringContext<'_>,
) -> bool {
    fn guarded(pattern: &ast::Pattern, matches: bool) -> bool {
        match pattern {
            ast::Pattern::Bounds { .. } => true,
            ast::Pattern::BitPattern { .. } => matches,
            ast::Pattern::Or { alts, .. } => alts.iter().any(|pattern| guarded(pattern, matches)),
            _ => false,
        }
    }
    let matches = scrutinee_type
        .and_then(|ty| match ty {
            crate::types::Ty::Array { elem, .. } => process_impl_owner(elem, context),
            _ => None,
        })
        .and_then(|owner| context.functions.get_associated_of(Some(owner), "matches"))
        .is_some();
    matches!(scrutinee_type, Some(crate::types::Ty::Tuple(_)))
        || arms.iter().any(|arm| guarded(&arm.pattern, matches))
}

/// A `match` scrutinee lowered once: a value, or a tuple literal's
/// positions, which are matched one by one and never built.
enum MatchScrutinee {
    Value(ProcessValueId, Option<crate::types::Ty>),
    Tuple(Vec<MatchScrutinee>),
}

fn lower_scrutinee(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> MatchScrutinee {
    if let ast::Expr::Tuple { elems, .. } = expression {
        return MatchScrutinee::Tuple(
            elems
                .iter()
                .map(|elem| lower_scrutinee(elem, process, context))
                .collect(),
        );
    }
    let ty = context.typed.expr_type(ast::expr_span(expression)).cloned();
    MatchScrutinee::Value(value_ref(expression, process, context), ty)
}

/// Evaluate every value of a scrutinee once, in `block`, before the arms
/// read it.
fn capture_scrutinee(
    scrutinee: MatchScrutinee,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> MatchScrutinee {
    match scrutinee {
        MatchScrutinee::Value(value, ty) => {
            MatchScrutinee::Value(capture_process_operand(value, context, process, block), ty)
        }
        MatchScrutinee::Tuple(parts) => MatchScrutinee::Tuple(
            parts
                .into_iter()
                .map(|part| capture_scrutinee(part, context, process, block))
                .collect(),
        ),
    }
}

/// The condition `pattern` puts on a scrutinee: a tuple pattern is all of
/// its positions' conditions, a position of a tuple value read as `.i`.
fn scrutinee_condition(
    pattern: &ast::Pattern,
    scrutinee: &MatchScrutinee,
    span: crate::diag::Span,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    match (pattern, scrutinee) {
        (ast::Pattern::Wildcard, _) => Some(bool_value(true, span, context)),
        (ast::Pattern::Or { alts, .. }, _) => {
            let mut any = None;
            for alternative in alts {
                let condition =
                    scrutinee_condition(alternative, scrutinee, span, process, context)?;
                any = Some(match any {
                    Some(any) => bool_binary(ProcessBinaryOp::Or, any, condition, span, context),
                    None => condition,
                });
            }
            any
        }
        (ast::Pattern::Tuple { elems, .. }, MatchScrutinee::Tuple(parts))
            if elems.len() == parts.len() =>
        {
            let mut all = None;
            for (position, part) in elems.iter().zip(parts) {
                let condition = scrutinee_condition(position, part, span, process, context)?;
                all = Some(match all {
                    Some(all) => bool_binary(ProcessBinaryOp::And, all, condition, span, context),
                    None => condition,
                });
            }
            all
        }
        (
            ast::Pattern::Tuple { .. },
            MatchScrutinee::Value(value, Some(crate::types::Ty::Tuple(types))),
        ) => {
            let parts = types
                .iter()
                .enumerate()
                .map(|(index, ty)| {
                    let kind = ProcessValueKind::Field {
                        base: *value,
                        field: index.to_string(),
                    };
                    let width = process_layout_for_type(ty, span, context)
                        .and_then(|layout| layout.packed_width())
                        .or_else(|| source_value_width(&kind, Some(ty), process, context));
                    let field = push_value(span, Some(ty.clone()), width, kind, context);
                    MatchScrutinee::Value(field, Some(ty.clone()))
                })
                .collect();
            scrutinee_condition(
                pattern,
                &MatchScrutinee::Tuple(parts),
                span,
                process,
                context,
            )
        }
        (pattern, MatchScrutinee::Value(value, ty)) => {
            pattern_condition(pattern, *value, ty.as_ref(), span, process, context)
        }
        _ => None,
    }
}

/// A packed vector's element layout, its element type's `Match::matches`
/// (`std_match` for `Logic`), and its range: what a bit pattern matches
/// position by position.
fn element_match<'a>(
    scrutinee: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'a>,
) -> Option<(
    crate::ir::SourceLayout,
    &'a ast::FnDecl,
    crate::ir::LayoutRange,
)> {
    let layout = operand_source_layout(scrutinee, process, context)?;
    let LayoutKind::Packed {
        range: Some(range),
        element_enum: Some(_),
        ..
    } = &layout.kind
    else {
        return None;
    };
    let element_type = packed_element_type(&layout, context.functions)?;
    let owner = process_impl_owner(&element_type, context)?;
    let function = context
        .functions
        .get_associated_of(Some(owner), "matches")?;
    // An element read is the element type's whole value (a `Logic`
    // discriminant), not the vector's one value bit.
    let element_layout = process_layout_for_type(&element_type, layout.span, context)?;
    Some((element_layout, function, *range))
}

fn bool_value(
    value: bool,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    push_value(
        span,
        bool_type(context.resolved),
        Some(1),
        ProcessValueKind::Number(ProcessNumber::Integer(vec![u64::from(value)])),
        context,
    )
}

fn bool_binary(
    operation: ProcessBinaryOp,
    left: ProcessValueId,
    right: ProcessValueId,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    push_value(
        span,
        bool_type(context.resolved),
        Some(1),
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        },
        context,
    )
}

/// `left op right` over lowered values: the left type's `Eq`/`Ord` impl,
/// else the built-in comparison.
fn compare_values(
    operator: ast::BinOp,
    left: ProcessValueId,
    right: ProcessValueId,
    span: crate::diag::Span,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let left_type = process_value_type(left, context);
    let right_type = process_value_type(right, context);
    let symbol = crate::syntax::pretty::bin_op(&operator);
    if let Some(owner) = left_type
        .as_ref()
        .and_then(|ty| process_impl_owner(ty, context))
    {
        let input = right_type
            .as_ref()
            .and_then(|ty| process_operator_input(ty, context));
        if let Some(selected) = context
            .functions
            .select_binary_operator(symbol, owner, input.as_ref())
            .filter(|selected| {
                !context.active_function(FunctionInstance::operator(*selected).key())
            })
        {
            let result = bool_type(context.resolved);
            if let Some(value) = inline_selected_function(
                FunctionInstance::operator(selected),
                span,
                Some(left),
                &[right],
                process,
                context,
                result.as_ref(),
            ) {
                return Some(value);
            }
        }
    }
    let operation = lower_binary_operator(
        context.resolved,
        &operator,
        left_type.as_ref(),
        right_type.as_ref(),
    );
    Some(bool_binary(operation, left, right, span, context))
}

/// The condition one pattern puts on a lowered scrutinee.
fn pattern_condition(
    pattern: &ast::Pattern,
    scrutinee: ProcessValueId,
    scrutinee_type: Option<&crate::types::Ty>,
    span: crate::diag::Span,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    match pattern {
        ast::Pattern::Variant { .. } => None,
        ast::Pattern::Wildcard => Some(bool_value(true, span, context)),
        // A tuple pattern reaches here only against a non-tuple value; the
        // checker rejected it (`scrutinee_condition` takes the rest).
        ast::Pattern::Tuple { .. } => None,
        ast::Pattern::Or { alts, .. } => {
            let mut any = None;
            for alternative in alts {
                let condition = pattern_condition(
                    alternative,
                    scrutinee,
                    scrutinee_type,
                    span,
                    process,
                    context,
                )?;
                any = Some(match any {
                    Some(any) => bool_binary(ProcessBinaryOp::Or, any, condition, span, context),
                    None => condition,
                });
            }
            any
        }
        ast::Pattern::Bounds { lo, hi, .. } => {
            let mut low = lo
                .as_deref()
                .map(|bound| value_ref_with_type(bound, process, context, scrutinee_type));
            let mut high = hi
                .as_deref()
                .map(|bound| value_ref_with_type(bound, process, context, scrutinee_type));
            if let (Some(l), Some(h)) = (low, high) {
                use crate::types::consteval::RangeOrder;
                let owner = scrutinee_type.and_then(|ty| match ty {
                    crate::types::Ty::Named(owner, _)
                        if context.resolved.kind_of(*owner)
                            == Some(crate::resolve::DefKind::Enum) =>
                    {
                        Some(*owner)
                    }
                    _ => None,
                });
                let order = crate::ir::lower_helpers::eval_range_order_fns(
                    lo.as_deref()?,
                    hi.as_deref()?,
                    context.parameters,
                    context.functions,
                    owner,
                );
                match order {
                    Some(RangeOrder::Forward) => {}
                    Some(RangeOrder::Reversed) => std::mem::swap(&mut low, &mut high),
                    Some(RangeOrder::Unordered) => return Some(bool_value(false, span, context)),
                    None => {
                        let interval = |lower, upper, context: &mut LoweringContext<'_>| {
                            let direction = compare_values(
                                ast::BinOp::Le,
                                lower,
                                upper,
                                span,
                                process,
                                context,
                            )?;
                            let above = compare_values(
                                ast::BinOp::Le,
                                lower,
                                scrutinee,
                                span,
                                process,
                                context,
                            )?;
                            let below = compare_values(
                                ast::BinOp::Le,
                                scrutinee,
                                upper,
                                span,
                                process,
                                context,
                            )?;
                            let inside =
                                bool_binary(ProcessBinaryOp::And, above, below, span, context);
                            Some(bool_binary(
                                ProcessBinaryOp::And,
                                direction,
                                inside,
                                span,
                                context,
                            ))
                        };
                        let forward = interval(l, h, context)?;
                        let reversed = interval(h, l, context)?;
                        return Some(bool_binary(
                            ProcessBinaryOp::Or,
                            forward,
                            reversed,
                            span,
                            context,
                        ));
                    }
                }
            }
            let above = match low {
                Some(low) => Some(compare_values(
                    ast::BinOp::Le,
                    low,
                    scrutinee,
                    span,
                    process,
                    context,
                )?),
                None => None,
            };
            let below = match high {
                Some(high) => Some(compare_values(
                    ast::BinOp::Le,
                    scrutinee,
                    high,
                    span,
                    process,
                    context,
                )?),
                None => None,
            };
            Some(match (above, below) {
                (Some(above), Some(below)) => {
                    bool_binary(ProcessBinaryOp::And, above, below, span, context)
                }
                (Some(condition), None) | (None, Some(condition)) => condition,
                (None, None) => bool_value(true, span, context),
            })
        }
        ast::Pattern::BitPattern { text, .. } => {
            let (mask, value) = crate::syntax::bit_pattern_mask(text)?;
            let width = context
                .process_ir
                .values
                .get(scrutinee.0 as usize)?
                .bit_width?;
            if let Some((element, function, range)) = element_match(scrutinee, process, context) {
                // Each position the pattern fixes, by the element type's
                // `matches` (`std_match` for `Logic`): `scrutinee[k]
                // .matches('1')`, all together. A `-` adds nothing.
                let bit = |words: &[u64], index: u32| {
                    words
                        .get(index as usize / 64)
                        .is_some_and(|word| word >> (index % 64) & 1 == 1)
                };
                let mut all = None;
                for position in (0..width).filter(|position| bit(&mask, *position)) {
                    let symbol = if bit(&value, position) { '1' } else { '0' };
                    let member = push_element(
                        span,
                        scrutinee,
                        // Bit `position` counts from the right label (#853).
                        if range.ascending() {
                            range.right - i64::from(position)
                        } else {
                            range.right + i64::from(position)
                        },
                        &element,
                        process,
                        context,
                    );
                    let member_type = context.process_ir.values[member.0 as usize].ty.clone();
                    let member_width = context.process_ir.values[member.0 as usize].bit_width;
                    let number = character_number(symbol, member_type.as_ref(), context)?;
                    let character = push_value(
                        span,
                        member_type,
                        member_width,
                        ProcessValueKind::Number(number),
                        context,
                    );
                    let result = bool_type(context.resolved);
                    let matched = inline_process_function(
                        function,
                        span,
                        Some(member),
                        &[character],
                        process,
                        context,
                        result.as_ref(),
                    )?;
                    all = Some(match all {
                        Some(all) => bool_binary(ProcessBinaryOp::And, all, matched, span, context),
                        None => matched,
                    });
                }
                return Some(all.unwrap_or_else(|| bool_value(true, span, context)));
            }
            let number = |words: Vec<u64>, context: &mut LoweringContext<'_>| {
                push_value(
                    span,
                    None,
                    Some(width),
                    ProcessValueKind::Number(ProcessNumber::Integer(words)),
                    context,
                )
            };
            let (mask, value) = (number(mask, context), number(value, context));
            let selected = push_value(
                span,
                None,
                Some(width),
                ProcessValueKind::Binary {
                    operation: ProcessBinaryOp::And,
                    left: scrutinee,
                    right: mask,
                },
                context,
            );
            Some(bool_binary(
                ProcessBinaryOp::Eq,
                selected,
                value,
                span,
                context,
            ))
        }
        ast::Pattern::Range { lo, hi, .. } => {
            let (low, high) = ((*lo).min(*hi), (*lo).max(*hi));
            let number = |n: i64, context: &mut LoweringContext<'_>| {
                let literal = ast::Expr::Int {
                    text: n.unsigned_abs().to_string(),
                    span,
                };
                let magnitude = value_ref_with_type(&literal, process, context, scrutinee_type);
                if n >= 0 {
                    return magnitude;
                }
                let zero = value_ref_with_type(
                    &ast::Expr::Int {
                        text: "0".to_string(),
                        span,
                    },
                    process,
                    context,
                    scrutinee_type,
                );
                let kind = ProcessValueKind::Binary {
                    operation: lower_binary_operator(
                        context.resolved,
                        &ast::BinOp::Sub,
                        scrutinee_type,
                        scrutinee_type,
                    ),
                    left: zero,
                    right: magnitude,
                };
                let width = source_value_width(&kind, scrutinee_type, process, context);
                push_value(span, scrutinee_type.cloned(), width, kind, context)
            };
            let (low, high) = (number(low, context), number(high, context));
            let above = compare_values(ast::BinOp::Le, low, scrutinee, span, process, context)?;
            let below = compare_values(ast::BinOp::Le, scrutinee, high, span, process, context)?;
            Some(bool_binary(
                ProcessBinaryOp::And,
                above,
                below,
                span,
                context,
            ))
        }
        // An enum variant, a constant or a character: equality with the
        // value the decoded pattern names.
        ast::Pattern::Path(path) => {
            let value = match lower_pattern(pattern, scrutinee_type, context) {
                // The variant's number at the scrutinee's width, as a
                // character pattern's is below.
                ProcessPattern::Number(number) => {
                    let width = context
                        .process_ir
                        .values
                        .get(scrutinee.0 as usize)
                        .and_then(|value| value.bit_width);
                    push_value(
                        span,
                        scrutinee_type.cloned(),
                        width,
                        ProcessValueKind::Number(number),
                        context,
                    )
                }
                _ => value_ref_with_type(
                    &ast::Expr::Path(path.clone()),
                    process,
                    context,
                    scrutinee_type,
                ),
            };
            compare_values(ast::BinOp::Eq, scrutinee, value, span, process, context)
        }
        ast::Pattern::CharLit { .. } => {
            let ProcessPattern::Number(number) = lower_pattern(pattern, scrutinee_type, context)
            else {
                return None;
            };
            let width = context
                .process_ir
                .values
                .get(scrutinee.0 as usize)?
                .bit_width;
            let value = push_value(
                span,
                scrutinee_type.cloned(),
                width,
                ProcessValueKind::Number(number),
                context,
            );
            Some(bool_binary(
                ProcessBinaryOp::Eq,
                scrutinee,
                value,
                span,
                context,
            ))
        }
    }
}

/// The metavalue warning for a guarded match in a testbench: a scrutinee the
/// type's `Match::unknown` flags cannot match a bit pattern (as VHDL's
/// `std_match` reports). `None` when the type has no such check.
fn match_metavalue_warning(
    scrutinee: ProcessValueId,
    scrutinee_type: Option<&crate::types::Ty>,
    span: crate::diag::Span,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
    block: ProcessBlockId,
) -> Option<()> {
    if !bodies::warns(process, context) {
        return None;
    }
    let _ = scrutinee_type;
    let layout = operand_source_layout(scrutinee, process, context)?;
    let LayoutKind::Packed {
        range: Some(range),
        element_enum: Some(_),
        ..
    } = &layout.kind
    else {
        return None;
    };
    let element_type = packed_element_type(&layout, context.functions)?;
    let owner = process_impl_owner(&element_type, context)?;
    let check = context
        .functions
        .get_associated_of(Some(owner), "unknown")?;
    // An element read is the element type's whole value (a `Logic`
    // discriminant), not the vector's one value bit.
    let element_layout = process_layout_for_type(&element_type, layout.span, context)?;
    let result = bool_type(context.resolved);
    let mut unknown = None;
    for label in layout_labels(*range)? {
        let member = push_element(span, scrutinee, label, &element_layout, process, context);
        let flagged = inline_process_function(
            check,
            span,
            Some(member),
            &[],
            process,
            context,
            result.as_ref(),
        )?;
        unknown = Some(match unknown {
            Some(any) => bool_binary(ProcessBinaryOp::Or, any, flagged, span, context),
            None => flagged,
        });
    }
    let unknown = unknown?;
    let known = push_value(
        span,
        bool_type(context.resolved),
        Some(1),
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::Not,
            operand: unknown,
        },
        context,
    );
    let message = "match on a value holding a metavalue: its bit-pattern arms cannot match";
    let text = push_value(
        span,
        None,
        Some(u32::try_from(message.len() * 8).ok()?),
        ProcessValueKind::String(message.to_string()),
        context,
    );
    process.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Runtime {
            operation: ProcessRuntimeOp::Warn,
            arguments: vec![known, text],
            format: None,
            span,
        });
    Some(())
}

/// A match whose arms are conditions (`match_needs_guards`): a first-match
/// chain of branches, one block testing each arm. The scrutinee is evaluated
/// once, before the chain.
fn lower_guarded_match(
    statement: &ast::MatchStmt,
    scrutinee_type: Option<&crate::types::Ty>,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let scrutinee = lower_scrutinee(&statement.scrutinee, process, context);
    let scrutinee = capture_scrutinee(scrutinee, context, process, block);
    if let MatchScrutinee::Value(value, _) = &scrutinee {
        if statement.arms.iter().any(|arm| {
            matches!(
                arm.pattern,
                ast::Pattern::BitPattern { .. } | ast::Pattern::Or { .. }
            )
        }) {
            match_metavalue_warning(
                *value,
                scrutinee_type,
                statement.span,
                process,
                context,
                block,
            );
        }
    }
    let mut test = block;
    let mut tails = Vec::new();
    let mut fell_through = true;
    // A tuple match the checker proved covered has no fall-through: its
    // last arm is what remains.
    let covered = context.typed.covers_match(statement.span);
    for (index, arm) in statement.arms.iter().enumerate() {
        let body = process.push_block();
        let last = covered && index + 1 == statement.arms.len();
        if last || pattern_has_wildcard(&arm.pattern) {
            process.blocks[test.0 as usize].terminator = ProcessTerminator::Goto(body);
            fell_through = false;
        } else {
            let condition =
                scrutinee_condition(&arm.pattern, &scrutinee, arm.span, process, context)?;
            let next = process.push_block();
            process.blocks[test.0 as usize].terminator = ProcessTerminator::Branch {
                condition,
                then_block: body,
                else_block: next,
            };
            test = next;
        }
        if let Some(tail) = lower_statements(&arm.body.stmts, context, process, body) {
            tails.push(tail);
        }
        if !fell_through {
            break;
        }
    }
    if fell_through {
        tails.push(test);
    }
    if tails.is_empty() {
        return None;
    }
    let join = process.push_block();
    for tail in tails {
        process.blocks[tail.0 as usize].terminator = ProcessTerminator::Goto(join);
    }
    Some(join)
}

/// Whether a pattern matches everything, so a match needs no fall-through
/// continuation. An `Or` counts when any alternative does.
fn pattern_has_wildcard(pattern: &ast::Pattern) -> bool {
    match pattern {
        ast::Pattern::Wildcard => true,
        ast::Pattern::Or { alts, .. } => alts.iter().any(pattern_has_wildcard),
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
/// Lower a `for` loop into a dedicated header block plus body and exit
/// blocks. The header exists so the body's back-edge does not re-enter
/// instructions that ran before the loop.
fn lower_for(
    variable: &ast::Ident,
    iterable: &ast::Expr,
    body: &ast::Block,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    // `for b in v` over a packed vector's elements: one body per label, each
    // reading `b` as `v[label]`, as hardware lowers it. The native loop
    // iterates ranges and arrays only, so this left the process unlowered.
    // ponytail: the iterable is re-read per element; a stored `v` written by
    // the body would be seen mid-loop.
    if !matches!(iterable, ast::Expr::Range { .. }) && crate::ir::expr_path(iterable).is_some() {
        let first_value = context.process_ir.values.len();
        let value = value_ref(iterable, process, context);
        let range = match process_value_source_layout(value, context.process_ir).map(|l| &l.kind) {
            Some(LayoutKind::Packed {
                range: Some(range),
                family,
                ..
            }) if !family.is_empty() => Some(*range),
            _ => None,
        };
        truncate_process_values(context, first_value);
        if let Some(range) = range {
            let statements: Vec<Stmt> = crate::ir::loop_range(range.left, range.right)
                .into_iter()
                .flat_map(|label| {
                    let element = ast::Expr::Index {
                        base: Box::new(iterable.clone()),
                        index: Box::new(ast::Expr::Int {
                            text: label.to_string(),
                            span: variable.span,
                        }),
                        span: variable.span,
                    };
                    let map = std::collections::HashMap::from([(variable.text.clone(), element)]);
                    body.stmts
                        .iter()
                        .map(|statement| crate::ir::subst_stmt_paths(statement, &map))
                        .collect::<Vec<_>>()
                })
                .collect();
            return lower_statements(&statements, context, process, block);
        }
    }
    // `for x in q` through `IntoIterator`/`Iterator`: the checker recorded
    // the iterator's type at the loop and the item's at `x`.
    if let (Some(iterator), Some(item)) = (
        context.typed.expr_type(span).cloned(),
        context.typed.expr_type(variable.span).cloned(),
    ) {
        return lower_iterator_for(
            variable, iterable, iterator, item, body, span, context, process, block,
        );
    }
    // `for b in f()`, `v[3..0]`, `(v and m)`: a packed iterable that is not a
    // name is evaluated once into a hidden local, and `b` is a local given
    // each element in turn. It left the process unlowered (#483).
    if !matches!(iterable, ast::Expr::Range { .. }) {
        if let Some(
            ty @ crate::types::Ty::Array {
                family: Some(_), ..
            },
        ) = context.typed.expr_type(ast::expr_span(iterable)).cloned()
        {
            return lower_packed_for(variable, iterable, ty, body, span, context, process, block);
        }
    }
    let local = ProcessLocalId(process.locals.len() as u32);
    let ty = if matches!(iterable, ast::Expr::Range { .. }) {
        Some(crate::types::Ty::Integer)
    } else {
        match context.typed.expr_type(ast::expr_span(iterable)) {
            Some(crate::types::Ty::Array { elem, .. }) => Some((**elem).clone()),
            _ => None,
        }
    };
    process.locals.push(ProcessLocal {
        id: local,
        name: variable.text.clone(),
        source: context.resolved.declared(variable.span),
        span: variable.span,
        scope: Some(span),
        ty,
        layout: None,
        known: false,
    });
    if let (ast::Expr::Range { lo, hi, .. }, false) = (iterable, context.frames.is_empty()) {
        return lower_framed_range_for(local, lo, hi, body, span, context, process, block);
    }
    if let ast::Expr::Range { lo, hi, .. } = iterable {
        let bounds = (ast::expr_span(lo), ast::expr_span(hi));
        (context.notes.borrow_mut().loop_bounds).insert(span, bounds);
    }

    let source = iterable;
    let iterable = value_ref(iterable, process, context);
    let (block, iterable) = cfg_calls::lower_loop_iterable(iterable, block, process, context);
    // A loop goes over the elements there are when it starts, though its body
    // takes some out.
    let iterable = match shrinkable(iterable, process, context) {
        Some(ty) if context.functions.shrinks_array_of(source, body) => {
            let copy = runtime_array_copy(iterable, Some(&ty), context);
            capture_process_operand(copy, context, process, block)
        }
        _ => iterable,
    };
    // The iterable's own element type, when it is concrete: `for e in self`
    // in `impl<T> Vec<T>` checked `e` as a `T`, while this call's `self` is
    // a `Vec<String>`, whose elements compare as text.
    if let Some(crate::types::Ty::Array { elem, .. }) = process_value_type(iterable, context) {
        if is_concrete_type(&elem, context) {
            process.locals[local.0 as usize].ty = Some(*elem);
        }
    }
    if let Some(element) =
        process_value_source_layout(iterable, context.process_ir).and_then(array_element_layout)
    {
        process.locals[local.0 as usize].layout = Some(element);
    }
    // Keep the loop control on a dedicated header. Reusing `block` here makes
    // the body back-edge replay every instruction that appeared before the
    // loop in that source block.
    let header = process.push_block();
    let body_block = process.push_block();
    let exit = process.push_block();
    process.blocks[block.0 as usize].terminator = ProcessTerminator::Goto(header);
    process.blocks[header.0 as usize].terminator = ProcessTerminator::For {
        local,
        iterable,
        body: body_block,
        exit,
        span,
    };
    own_loop_variable(variable, local, body, span, context, process, body_block);
    if let Some(tail) = lower_statements(&body.stmts, context, process, body_block) {
        process.blocks[tail.0 as usize].terminator = ProcessTerminator::Goto(header);
    }
    Some(exit)
}

/// Give the loop variable `local` its own copy of the arrays it holds when the
/// body takes elements out of them: they are the iterated value's.
fn own_loop_variable(
    variable: &ast::Ident,
    local: ProcessLocalId,
    body: &ast::Block,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) {
    let held = &process.locals[local.0 as usize];
    let ty = held.ty.clone();
    let Some(layout) = (held.layout.clone())
        .or_else(|| process_layout_for_type(ty.as_ref()?, span, context))
        .filter(holds_stores)
    else {
        return;
    };
    if !context.functions.shrinks_variable(&variable.text, body) {
        return;
    }
    let width = layout
        .packed_width()
        .or_else(|| runtime_handle_width(Some(&layout)));
    let kind = ProcessValueKind::Local {
        process: process.id,
        local,
    };
    let place = push_value(span, ty, width, kind, context);
    context.process_ir.value_layouts[place.0 as usize] = Some(layout.clone());
    copy_stores_where(place, &layout, &[], span, process, block, context);
}

/// `for x in c` through the iterator protocol, as Rust's:
/// `it = c.into_iter()` (or `c` itself, an iterator), then `step = it.next()`,
/// and while that is no `None`, `x` is what it holds, and the body. Each call
/// is a CFG call expanded with the rest; `next()` advances `it` through its
/// receiver.
#[allow(clippy::too_many_arguments)]
fn lower_iterator_for(
    variable: &ast::Ident,
    iterable: &ast::Expr,
    iterator: crate::types::Ty,
    item: crate::types::Ty,
    body: &ast::Block,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let collection_type = context.typed.expr_type(ast::expr_span(iterable)).cloned();
    let value = value_ref(iterable, process, context);
    // `it = c.into_iter()`, or `c` itself when it is the iterator. The call
    // is expanded here, so the iterator takes the layout `into_iter` built:
    // a generic iterator's checked type does not carry its fields' layout.
    let start = if collection_type.as_ref() == Some(&iterator) {
        value
    } else {
        let callee = push_value(
            span,
            None,
            None,
            ProcessValueKind::Field {
                base: value,
                field: "into_iter".to_string(),
            },
            context,
        );
        push_value(
            span,
            Some(iterator.clone()),
            None,
            ProcessValueKind::Call {
                callee,
                type_arguments: Vec::new(),
                arguments: Vec::new(),
                bang: false,
            },
            context,
        )
    };
    let (block, start) = cfg_calls::lower_loop_iterable(start, block, process, context);
    let iterator_layout = operand_source_layout(start, process, context)
        .or_else(|| process_layout_for_type(&iterator, span, context));
    let iterator_width = iterator_layout
        .as_ref()
        .and_then(SourceLayout::packed_width)
        .or(context.process_ir.values[start.0 as usize].bit_width);
    let item_layout = process_layout_for_type(&item, span, context);
    let item_width = item_layout
        .as_ref()
        .and_then(SourceLayout::packed_width)
        .or_else(|| runtime_handle_width(item_layout.as_ref()));
    let process_id = process.id;
    let mut new_local = |name: String, source, ty, layout| {
        let id = ProcessLocalId(process.locals.len() as u32);
        process.locals.push(ProcessLocal {
            id,
            name,
            source,
            span,
            scope: Some(span),
            ty,
            layout,
            known: false,
        });
        id
    };
    let it = new_local(
        "<for-iterator>".to_string(),
        None,
        Some(iterator.clone()),
        iterator_layout.clone(),
    );
    let cursor = new_local(
        variable.text.clone(),
        context.resolved.declared(variable.span),
        Some(item.clone()),
        item_layout.clone(),
    );
    let read = |local,
                ty: Option<crate::types::Ty>,
                width,
                layout: Option<SourceLayout>,
                context: &mut LoweringContext<'_>| {
        let id = push_value(
            span,
            ty,
            width,
            ProcessValueKind::Local {
                process: process_id,
                local,
            },
            context,
        );
        context.process_ir.value_layouts[id.0 as usize] = layout;
        id
    };
    let assign = |process: &mut ProcessCfg, block: ProcessBlockId, target, value| {
        process.blocks[block.0 as usize]
            .instructions
            .push(ProcessInstruction::Assign {
                semantics: ProcessAssignment::ImmediateLocal,
                driver_context: None,
                target,
                value,
                span,
            });
    };
    let target = read(
        it,
        Some(iterator.clone()),
        iterator_width,
        iterator_layout.clone(),
        context,
    );
    assign(process, block, target, start);
    // As a loop over an array does.
    if let Some(layout) =
        (iterator_layout.as_ref()).filter(|_| context.functions.shrinks_array_of(iterable, body))
    {
        copy_store_fields(target, layout, span, process, block, context);
    }

    // check: `step = it.next()`, then leave when it holds nothing.
    let check = process.push_block();
    process.blocks[block.0 as usize].terminator = ProcessTerminator::Goto(check);
    let base = read(
        it,
        Some(iterator.clone()),
        iterator_width,
        iterator_layout.clone(),
        context,
    );
    let callee = push_value(
        span,
        None,
        None,
        ProcessValueKind::Field {
            base,
            field: "next".to_string(),
        },
        context,
    );
    let next = push_value(
        span,
        None,
        None,
        ProcessValueKind::Call {
            callee,
            type_arguments: Vec::new(),
            arguments: Vec::new(),
            bang: false,
        },
        context,
    );
    let (header, step) = cfg_calls::lower_loop_iterable(next, check, process, context);
    let step = match context.process_ir.values[step.0 as usize].kind {
        ProcessValueKind::Local { .. } => step,
        _ => cfg_calls::frame_copy(step, process, context, header),
    };
    // An `Option`: a sum of which one variant holds a value, the item.
    let LayoutKind::Struct { fields, .. } = operand_source_layout(step, process, context)?.kind
    else {
        return None;
    };
    let [tag, some] = fields.as_slice() else {
        return None;
    };
    let code = payload_code(&tag.layout, &some.name, context)?;
    let LayoutKind::Struct { fields, .. } = &some.layout.kind else {
        return None;
    };
    let [held] = fields.as_slice() else {
        return None;
    };
    let mut part = |base, field: &crate::ir::LayoutField, ty: Option<crate::types::Ty>| {
        let kind = ProcessValueKind::Field {
            base,
            field: field.name.clone(),
        };
        let width = field.layout.field_width();
        let part = push_value(span, ty, width, kind, context);
        context.process_ir.value_layouts[part.0 as usize] = Some(field.layout.clone());
        part
    };
    let selected = part(step, tag, None);
    let payload = part(step, some, None);
    let element = part(payload, held, Some(item.clone()));
    let body_block = process.push_block();
    let exit = process.push_block();
    process.blocks[header.0 as usize].terminator = ProcessTerminator::Match {
        scrutinee: selected,
        arms: vec![ProcessMatchArm {
            pattern: ProcessPattern::Number(ProcessNumber::Integer(vec![code])),
            block: body_block,
            span,
        }],
        fallback: Some(exit),
        covered: false,
    };
    // `x` is the item, then the body, then back to the check.
    let target = read(
        cursor,
        Some(item.clone()),
        item_width,
        item_layout.clone(),
        context,
    );
    assign(process, body_block, target, element);
    own_loop_variable(variable, cursor, body, span, context, process, body_block);
    if let Some(tail) = lower_statements(&body.stmts, context, process, body_block) {
        process.blocks[tail.0 as usize].terminator = ProcessTerminator::Goto(check);
    }
    Some(exit)
}

/// `for b in <packed expression>`: the expression is evaluated once into a
/// hidden local, then the body is unrolled once per element label with `b`
/// a local holding that element.
#[allow(clippy::too_many_arguments)]
fn lower_packed_for(
    variable: &ast::Ident,
    iterable: &ast::Expr,
    ty: crate::types::Ty,
    body: &ast::Block,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let crate::types::Ty::Array { elem, len, low, .. } = &ty else {
        return Some(block);
    };
    let elem = (**elem).clone();
    // An operator's result (`v and 15`) has no layout of its own: it runs
    // from its MSB down, as a vector declared with a count (`unsigned<8>`,
    // `7..0`) does (#853).
    let typed_range = crate::ir::LayoutRange {
        left: low + i64::from(*len) - 1,
        right: *low,
    };
    let value = value_ref(iterable, process, context);
    let (mut block, value) = cfg_calls::lower_loop_iterable(value, block, process, context);
    let layout = context.process_ir.value_layouts[value.0 as usize].clone();
    let range = match process_value_source_layout(value, context.process_ir).map(|l| &l.kind) {
        Some(LayoutKind::Packed {
            range: Some(range), ..
        }) => *range,
        _ => typed_range,
    };
    let width = context.process_ir.values[value.0 as usize].bit_width;
    let mut local = |name: String, source, ty, layout| {
        let id = ProcessLocalId(process.locals.len() as u32);
        process.locals.push(ProcessLocal {
            id,
            name,
            source,
            span,
            scope: Some(span),
            ty,
            layout,
            known: false,
        });
        id
    };
    let snapshot = local(
        "<for-vector>".to_string(),
        None,
        Some(ty.clone()),
        layout.clone(),
    );
    let process_id = process.id;
    let cursor = local(
        variable.text.clone(),
        context.resolved.declared(variable.span),
        Some(elem.clone()),
        None,
    );
    let local_value =
        |local, ty, width, layout: Option<SourceLayout>, context: &mut LoweringContext<'_>| {
            let id = push_value(
                span,
                ty,
                width,
                ProcessValueKind::Local {
                    process: process_id,
                    local,
                },
                context,
            );
            if layout.is_some() {
                context.process_ir.value_layouts[id.0 as usize] = layout;
            }
            id
        };
    let target = local_value(snapshot, Some(ty.clone()), width, layout.clone(), context);
    process.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Assign {
            semantics: ProcessAssignment::ImmediateLocal,
            driver_context: None,
            target,
            value,
            span,
        });
    for label in crate::ir::loop_range(range.left, range.right) {
        let base = local_value(snapshot, Some(ty.clone()), width, layout.clone(), context);
        let index = push_value(
            span,
            Some(crate::types::Ty::Integer),
            Some(64),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![label as u64])),
            context,
        );
        let kind = ProcessValueKind::Index { base, index };
        let element_width = source_value_width(&kind, Some(&elem), process, context).or(Some(1));
        let element = push_value(span, Some(elem.clone()), element_width, kind, context);
        let target = local_value(cursor, Some(elem.clone()), element_width, None, context);
        process.blocks[block.0 as usize]
            .instructions
            .push(ProcessInstruction::Assign {
                semantics: ProcessAssignment::ImmediateLocal,
                driver_context: None,
                target,
                value: element,
                span,
            });
        block = lower_statements(&body.stmts, context, process, block)?;
    }
    Some(block)
}

/// A range loop inside a recursive function's frame. The native loop keeps
/// its cursor in one global per loop, which a recursive call in the body
/// overwrote, so the outer activation's loop never ended (#389). Here the
/// cursor (the loop variable) and both bounds are integer process locals,
/// which each activation's frame saves; the direction is read from the
/// bounds.
#[allow(clippy::too_many_arguments)]
fn lower_framed_range_for(
    cursor: ProcessLocalId,
    lo: &ast::Expr,
    hi: &ast::Expr,
    body: &ast::Block,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let integer = Some(crate::types::Ty::Integer);
    let local = |name: &str, ty: Option<crate::types::Ty>, process: &mut ProcessCfg| {
        let id = ProcessLocalId(process.locals.len() as u32);
        process.locals.push(ProcessLocal {
            id,
            name: name.to_string(),
            source: None,
            span,
            scope: Some(span),
            ty,
            layout: None,
            known: false,
        });
        id
    };
    let end = local("<for-end>", integer.clone(), process);
    let origin = local("<for-start>", integer.clone(), process);
    let read = |local: ProcessLocalId,
                ty: Option<crate::types::Ty>,
                width: u32,
                process: &ProcessCfg,
                context: &mut LoweringContext<'_>| {
        push_value(
            span,
            ty,
            Some(width),
            ProcessValueKind::Local {
                process: process.id,
                local,
            },
            context,
        )
    };
    let compare = |operation: ProcessBinaryOp,
                   left: ProcessValueId,
                   right: ProcessValueId,
                   context: &mut LoweringContext<'_>| {
        push_value(
            span,
            bool_type(context.resolved),
            Some(1),
            ProcessValueKind::Binary {
                operation,
                left,
                right,
            },
            context,
        )
    };
    let start = value_ref_with_type(lo, process, context, integer.as_ref());
    let bound = value_ref_with_type(hi, process, context, integer.as_ref());
    let first = read(cursor, integer.clone(), 64, process, context);
    for (local, value) in [(cursor, start), (end, bound), (origin, first)] {
        process.blocks[block.0 as usize]
            .instructions
            .push(ProcessInstruction::Declare {
                local,
                initializer: Some(value),
                span,
            });
    }
    let rising = |process: &ProcessCfg, context: &mut LoweringContext<'_>| {
        let first = read(origin, integer.clone(), 64, process, context);
        let last = read(end, integer.clone(), 64, process, context);
        compare(ProcessBinaryOp::SignedLe, first, last, context)
    };
    let [header, rises, falls, body_block, step, increment, decrement, exit] =
        std::array::from_fn(|_| process.push_block());
    process.blocks[block.0 as usize].terminator = ProcessTerminator::Goto(header);
    let direction = rising(process, context);
    process.blocks[header.0 as usize].terminator = ProcessTerminator::Branch {
        condition: direction,
        then_block: rises,
        else_block: falls,
    };
    for (check, operation) in [
        (rises, ProcessBinaryOp::SignedLe),
        (falls, ProcessBinaryOp::SignedGe),
    ] {
        let at = read(cursor, integer.clone(), 64, process, context);
        let last = read(end, integer.clone(), 64, process, context);
        let condition = compare(operation, at, last, context);
        process.blocks[check.0 as usize].terminator = ProcessTerminator::Branch {
            condition,
            then_block: body_block,
            else_block: exit,
        };
    }
    if let Some(tail) = lower_statements(&body.stmts, context, process, body_block) {
        process.blocks[tail.0 as usize].terminator = ProcessTerminator::Goto(step);
    }
    let direction = rising(process, context);
    process.blocks[step.0 as usize].terminator = ProcessTerminator::Branch {
        condition: direction,
        then_block: increment,
        else_block: decrement,
    };
    for (next, operation) in [
        (increment, ProcessBinaryOp::SignedAdd),
        (decrement, ProcessBinaryOp::SignedSub),
    ] {
        let at = read(cursor, integer.clone(), 64, process, context);
        let one = push_value(
            span,
            integer.clone(),
            Some(64),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
            context,
        );
        let moved = push_value(
            span,
            integer.clone(),
            Some(64),
            ProcessValueKind::Binary {
                operation,
                left: at,
                right: one,
            },
            context,
        );
        let target = read(cursor, integer.clone(), 64, process, context);
        process.blocks[next.0 as usize]
            .instructions
            .push(ProcessInstruction::Assign {
                semantics: ProcessAssignment::ImmediateLocal,
                driver_context: None,
                target,
                value: moved,
                span,
            });
        process.blocks[next.0 as usize].terminator = ProcessTerminator::Goto(header);
    }
    Some(exit)
}

/// Add a local to the process, recording its resolved declaration so that
/// equal spellings in nested scopes stay distinct.
fn process_local_layout(
    declaration: &ast::LetDecl,
    ty: Option<&crate::types::Ty>,
    context: &LoweringContext<'_>,
) -> Option<crate::ir::SourceLayout> {
    // A view over a generic struct (`let s: Stream<unsigned<8>> Source;`)
    // is laid out as the struct it views (#413).
    let generic = match declaration.ty.as_ref() {
        Some(ast::Type::View { target, .. }) => Some(target.as_ref()),
        other => other,
    };
    if let Some(layout) =
        generic.and_then(|declared| generic_struct_layout(declared, declaration.span, context))
    {
        return Some(layout);
    }
    let mut layout = process_layout_for_type(ty?, declaration.span, context)?;
    if let Some(declared) = &declaration.ty {
        apply_process_declared_ranges(
            &mut layout,
            declared,
            context,
            &mut std::collections::HashSet::new(),
        )?;
    }
    Some(layout)
}

/// Recover record layouts not seeded by hardware storage, retaining source
/// applications, aliases and array labels rather than guessing a packed width.
fn generic_struct_layout(
    declared: &ast::Type,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
) -> Option<crate::ir::SourceLayout> {
    generic_struct_layout_inner(declared, span, context, &mut Default::default())
}

fn generic_struct_layout_inner(
    declared: &ast::Type,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
    active: &mut std::collections::HashSet<crate::types::Ty>,
) -> Option<SourceLayout> {
    let declarations = context.functions.declarations();
    let declared = declarations.normalize_type(declared)?;
    if let ast::Type::Indexed { base, index, .. } = declared.as_ref() {
        // A fieldless generic wrapper can apply the packed family's width
        // (`MyVec<4>` wraps `unsigned<4>`), not add an array dimension.
        if let Some(
            ty @ crate::types::Ty::Array {
                family: Some(_), ..
            },
        ) = process_declared_type(&declared, context)
        {
            let mut layout = process_layout_for_type(&ty, span, context)?;
            apply_process_declared_ranges(
                &mut layout,
                &declared,
                context,
                &mut Default::default(),
            )?;
            return Some(layout);
        }
        let element = generic_struct_layout_inner(base, span, context, active)?;
        let range = match index.as_deref() {
            Some(index) => {
                let (left, right) =
                    crate::ir::eval_range_fns(index, context.parameters, context.functions)
                        .or_else(|| {
                            let width = crate::ir::eval_const_fns(
                                index,
                                context.parameters,
                                context.functions,
                                0,
                            )?;
                            (width > 0).then(|| (0, width - 1))
                        })?;
                Some(crate::ir::LayoutRange { left, right })
            }
            None => None,
        };
        let holds = crate::ir::storage::codes_held(&context.design.logic_encodings);
        return Some(crate::ir::SourceLayout::array(span, range, element, &holds));
    }
    let (head, args) = match declared.as_ref() {
        ast::Type::Generic { base, args, .. } => (base.as_ref(), args.as_slice()),
        head @ ast::Type::Path(_) => (head, &[][..]),
        _ => return None,
    };
    if tuple_type_base(head).is_some() {
        let ty = process_declared_type(&declared, context)?;
        let mut layout = process_layout_for_type(&ty, span, context)?;
        apply_process_declared_ranges(&mut layout, &declared, context, &mut Default::default())?;
        return Some(layout);
    }
    let ast::Type::Path(path) = head else {
        return None;
    };
    let owner = context
        .resolved
        .resolved(path.span)
        .or_else(|| context.resolved.declared(path.span))?;
    let declaration = declarations.structure(owner)?;
    let arguments = declarations.arguments(&declaration.params, args).ok()?;
    // Concrete layouts already retain narrowed scalar fields and C float roles.
    if declaration.params.params.is_empty() {
        if let Some(layout) = context.design.type_layouts.get(&owner) {
            return Some(layout.clone());
        }
    }
    // A repeated owner alone is not a cycle: Box<Box<integer>> is finite.
    let identity = process_declared_type(&declared, context)?;
    if !active.insert(identity.clone()) {
        return None;
    }
    let result = (|| {
        if declaration.fields.is_empty() {
            let base = declarations.instantiate_type(&arguments, declaration.base.as_ref()?)?;
            return generic_struct_layout_inner(&base, span, context, active).or_else(|| {
                let mut layout = process_layout_for_type(
                    &process_declared_type(&base, context)?,
                    span,
                    context,
                )?;
                apply_process_declared_ranges(
                    &mut layout,
                    &base,
                    context,
                    &mut Default::default(),
                )?;
                Some(layout)
            });
        }
        let mut fields = if let Some(base) = &declaration.base {
            let base = declarations.instantiate_type(&arguments, base)?;
            let LayoutKind::Struct { fields, .. } =
                generic_struct_layout_inner(&base, span, context, active)?.kind
            else {
                return None;
            };
            fields
        } else {
            Vec::new()
        };
        for field in &declaration.fields {
            let ty = declarations.instantiate_type(&arguments, &field.ty)?;
            let layout = generic_struct_layout_inner(&ty, span, context, active).or_else(|| {
                let mut layout =
                    process_layout_for_type(&process_declared_type(&ty, context)?, span, context)?;
                apply_process_declared_ranges(&mut layout, &ty, context, &mut Default::default())?;
                Some(layout)
            })?;
            fields.push(crate::ir::LayoutField {
                name: field.name.text.clone(),
                direction: None,
                layout,
            });
        }
        if fields.is_empty() {
            return None;
        }
        Some(SourceLayout {
            span,
            kind: LayoutKind::Struct {
                name: context.functions.type_head_key(head)?,
                view: None,
                owner: context.functions.impl_owner(head),
                overlay: context.functions.is_sum_overlay(&fields),
                fields,
            },
        })
    })();
    active.remove(&identity);
    result
}

/// Checked types retain array lengths, not their written labels. Restore the
/// declaration's ranges recursively before local reads and metadata offsets
/// consume that representation. Alias cycles fail closed without a depth cap.
fn apply_process_declared_ranges(
    layout: &mut SourceLayout,
    declared: &ast::Type,
    context: &LoweringContext<'_>,
    aliases: &mut std::collections::HashSet<crate::resolve::DefId>,
) -> Option<()> {
    match declared {
        ast::Type::Path(path) => {
            if let Some((definition, aliased)) =
                context.resolved.resolved(path.span).and_then(|definition| {
                    context
                        .functions
                        .declarations()
                        .alias_target(definition)
                        .map(|ty| (definition, ty))
                })
            {
                if !aliases.insert(definition) {
                    return None;
                }
                apply_process_declared_ranges(layout, aliased, context, aliases)?;
                aliases.remove(&definition);
            } else if let Some((definition, base)) =
                context.resolved.resolved(path.span).and_then(|definition| {
                    sized_struct_base(definition, context).map(|base| (definition, base))
                })
            {
                // `W` for `struct W(Logic[7..0])` takes the wrapped range.
                if !aliases.insert(definition) {
                    return None;
                }
                apply_process_declared_ranges(layout, &base, context, aliases)?;
                aliases.remove(&definition);
            }
        }
        ast::Type::Indexed { base, index, .. } => {
            let bounds = match index.as_deref() {
                Some(ast::Expr::Range { lo, hi, .. }) => {
                    let declared = process_declared_types(context);
                    Some((declared.index_word(lo)?, declared.index_word(hi)?))
                }
                Some(index) => {
                    crate::ir::eval_range_fns(index, context.parameters, context.functions)
                }
                None => None,
            };
            if let Some((left, right)) = bounds {
                let declared_range = crate::ir::LayoutRange { left, right };
                match &mut layout.kind {
                    LayoutKind::Packed {
                        width,
                        field,
                        range,
                        ..
                    } => {
                        let length = u32::try_from(declared_range.len()?).ok()?;
                        *width = length.checked_mul(*field)?;
                        *range = Some(declared_range);
                    }
                    LayoutKind::Array { range, .. } => *range = Some(declared_range),
                    _ => {}
                }
            }
            // An array of vectors or structs in one signal too.
            if let LayoutKind::Array { element, .. }
            | LayoutKind::Packed {
                element: Some(element),
                ..
            } = &mut layout.kind
            {
                apply_process_declared_ranges(element, base, context, aliases)?;
            }
        }
        // A tuple's positions take their element types' ranges.
        ast::Type::Generic { base, args, .. } if tuple_type_base(base).is_some() => {
            if let LayoutKind::Struct { fields, .. } = &mut layout.kind {
                for (field, arg) in fields.iter_mut().zip(args) {
                    if let Some(ty) = arg.as_type() {
                        apply_process_declared_ranges(&mut field.layout, &ty, context, aliases)?;
                    }
                }
            }
        }
        // `integer<0..9>`: the checked type is `integer`, the range a
        // constraint the local keeps for its runtime check (#165).
        ast::Type::Generic { base, args, .. }
            if context.functions.declarations().scalar_type_id(base)
                == context.resolved.builtin("integer") =>
        {
            if let (
                [ast::GenericArg::Positional(ast::Expr::Range { lo, hi, .. })],
                LayoutKind::Scalar { value_range, .. },
            ) = (args.as_slice(), &mut layout.kind)
            {
                let bound = |bound: &ast::Expr| {
                    crate::ir::eval_const_fns(bound, context.parameters, context.functions, 0)
                };
                if let (Some(left), Some(right)) = (bound(lo), bound(hi)) {
                    *value_range = Some((left.min(right), left.max(right)));
                }
            }
        }
        // `Vec<Byte>`: a runtime array holds values of the range.
        ast::Type::Generic { args, .. }
            if matches!(layout.kind, LayoutKind::Array { range: None, .. }) =>
        {
            if let (LayoutKind::Array { element, .. }, Some(ty)) = (
                &mut layout.kind,
                args.first().and_then(ast::GenericArg::as_type),
            ) {
                apply_process_declared_ranges(element, &ty, context, aliases)?;
            }
        }
        // `Option<Byte>`: a field declared `T` has the argument's range.
        ast::Type::Generic { base, args, .. } => {
            let declarations = context.functions.declarations();
            let structure = match base.as_ref() {
                ast::Type::Path(path) => (context.resolved.resolved(path.span))
                    .and_then(|owner| declarations.structure(owner)),
                _ => None,
            };
            if let (Some(structure), LayoutKind::Struct { fields, .. }) =
                (structure, &mut layout.kind)
            {
                let arguments = declarations.arguments(&structure.params, args).ok()?;
                for declared in &structure.fields {
                    let ty = declarations.instantiate_type(&arguments, &declared.ty)?;
                    let field = (fields.iter_mut()).find(|field| field.name == declared.name.text);
                    if let Some(field) = field {
                        apply_process_declared_ranges(&mut field.layout, &ty, context, aliases)?;
                    }
                }
            } else {
                apply_process_declared_ranges(layout, base, context, aliases)?;
            }
        }
        ast::Type::View { target, .. } => {
            apply_process_declared_ranges(layout, target, context, aliases)?;
        }
        ast::Type::Tuple { .. } => {}
    }
    Some(())
}

/// A declaration whose width reads a bound value (`let r:
/// unsigned<value'length>` in an inlined body), with that width folded to a
/// literal: declared types evaluate only module constants.
fn sized_by_value(
    declaration: &ast::LetDecl,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ast::LetDecl> {
    // `let l: [Logic] = u.into();`: a `[T]` is never a runtime array (2026-11-05
    // ruling), so an unsized local is as long as its value (#542). It was
    // read as a runtime handle and the value's packed bits as one.
    if let Some(ast::Type::Indexed {
        base,
        index: None,
        vector,
        span,
    }) = declaration.ty.as_ref()
    {
        let text = is_kernel_char(base, context);
        let value = declaration.value.as_ref()?;
        if text {
            return None;
        }
        let first = context.process_ir.values.len();
        let lowered = value_ref(value, process, context);
        let length = operand_source_layout(lowered, process, context)
            .and_then(|layout| layout.index_range())
            .and_then(|range| range.len());
        truncate_process_values(context, first);
        let mut sized = declaration.clone();
        sized.ty = Some(ast::Type::Indexed {
            base: base.clone(),
            index: Some(Box::new(ast::Expr::Int {
                text: length?.to_string(),
                span: *span,
            })),
            vector: *vector,
            span: *span,
        });
        return Some(sized);
    }
    let Some(ast::Type::Indexed {
        base,
        index: Some(index),
        vector,
        span,
    }) = declaration.ty.as_ref()
    else {
        return None;
    };
    if matches!(
        index.as_ref(),
        ast::Expr::Int { .. } | ast::Expr::Range { .. }
    ) || crate::ir::eval_const_fns(index, context.parameters, context.functions, 0).is_some()
    {
        return None;
    }
    let first = context.process_ir.values.len();
    let value = value_ref_with_type(index, process, context, Some(&crate::types::Ty::Integer));
    let width = arena_constant_integer(value, &context.process_ir.values);
    truncate_process_values(context, first);
    let mut sized = declaration.clone();
    sized.ty = Some(ast::Type::Indexed {
        base: base.clone(),
        index: Some(Box::new(ast::Expr::Int {
            text: width?.to_string(),
            span: ast::expr_span(index),
        })),
        vector: *vector,
        span: *span,
    });
    Some(sized)
}

/// Whether `layout` is a runtime array other than text, which a copy of the
/// value holding it must copy too.
fn is_store(layout: &SourceLayout) -> bool {
    matches!(&layout.kind, LayoutKind::Array { range: None, element }
    if !matches!(
        element.kind,
        LayoutKind::Scalar {
            domain: crate::ir::ScalarDomain::Character,
            ..
        }
    ))
}

/// Whether a value of `layout` is a store or holds one.
fn holds_stores(layout: &SourceLayout) -> bool {
    is_store(layout)
        || match &layout.kind {
            LayoutKind::Struct { fields, .. } => {
                fields.iter().any(|field| holds_stores(&field.layout))
            }
            LayoutKind::Array {
                range: Some(_),
                element,
            } => holds_stores(element),
            _ => false,
        }
}

/// Give each `Vec` held in the struct or fixed array at `place`, however
/// deep, its own copy of the elements: both are values, and `let r: Q = q;`
/// shared `q.items` with `r` (alloc proposal). A `String` field stays
/// shared: runtime strings are never written in place.
fn copy_store_fields(
    place: ProcessValueId,
    layout: &SourceLayout,
    span: crate::diag::Span,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
    context: &mut LoweringContext<'_>,
) {
    // What is a `Vec` itself was copied when it was written.
    if !is_store(layout) {
        copy_stores_where(place, layout, &[], span, process, block, context);
    }
}

/// The code of the `tag` of a sum that selects its payload `name`.
fn payload_code(tag: &SourceLayout, name: &str, context: &LoweringContext<'_>) -> Option<u64> {
    let LayoutKind::Scalar {
        domain: crate::ir::ScalarDomain::Enum(key),
        ..
    } = &tag.kind
    else {
        return None;
    };
    let codes = context.design.enum_syms.get(key)?;
    codes
        .iter()
        .find_map(|(code, symbol)| (*symbol == name).then_some(*code))
}

/// [`copy_store_fields`] of a part a sum has only when each tag in `tags` has
/// the code beside it: the bits are another payload's otherwise.
fn copy_stores_where(
    place: ProcessValueId,
    layout: &SourceLayout,
    tags: &[(ProcessValueId, u64)],
    span: crate::diag::Span,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
    context: &mut LoweringContext<'_>,
) {
    if is_store(layout) {
        copy_store_where(place, layout, tags, span, process, block, context);
        return;
    }
    if let (LayoutKind::Struct { fields, .. }, true) = (&layout.kind, layout.is_overlay()) {
        let Some((tag, payloads)) = fields.split_first() else {
            return;
        };
        let part = |field: &crate::ir::LayoutField, context: &mut LoweringContext<'_>| {
            let kind = ProcessValueKind::Field {
                base: place,
                field: field.name.clone(),
            };
            push_projection(span, kind, &field.layout, process, context)
        };
        let parts: Vec<_> = (payloads.iter())
            .filter(|payload| holds_stores(&payload.layout))
            .filter_map(|payload| {
                let code = payload_code(&tag.layout, &payload.name, context)?;
                let read = part(tag, context);
                Some((read, code, part(payload, context), &payload.layout))
            })
            .collect();
        for (tag, code, payload, layout) in parts {
            let tags = [tags, &[(tag, code)]].concat();
            copy_stores_where(payload, layout, &tags, span, process, block, context);
        }
        return;
    }
    let parts: Vec<(ProcessValueKind, &SourceLayout)> = match &layout.kind {
        LayoutKind::Struct { fields, .. } => (fields.iter())
            .map(|field| {
                let kind = ProcessValueKind::Field {
                    base: place,
                    field: field.name.clone(),
                };
                (kind, &field.layout)
            })
            .collect(),
        // A fixed array of stores, or of structs that hold them.
        LayoutKind::Array {
            range: Some(range),
            element,
        } if holds_stores(element) => crate::ir::loop_range(range.left, range.right)
            .into_iter()
            .map(|label| {
                let index = push_value(
                    span,
                    Some(crate::types::Ty::Integer),
                    Some(64),
                    ProcessValueKind::Number(ProcessNumber::Integer(vec![label as u64])),
                    context,
                );
                (ProcessValueKind::Index { base: place, index }, &**element)
            })
            .collect(),
        _ => return,
    };
    for (kind, layout) in parts {
        if !holds_stores(layout) {
            continue;
        }
        let width = layout.field_width();
        let projected = push_value(span, None, width, kind, context);
        context.process_ir.value_layouts[projected.0 as usize] = Some(layout.clone());
        copy_stores_where(projected, layout, tags, span, process, block, context);
    }
}

/// The part of [`copy_stores_where`] that copies the store at `projected`.
fn copy_store_where(
    projected: ProcessValueId,
    layout: &SourceLayout,
    tags: &[(ProcessValueId, u64)],
    span: crate::diag::Span,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
    context: &mut LoweringContext<'_>,
) {
    // Nested stores (`Vec<Vec<T>>`) are copied as deep as they go.
    let mut levels = 0u64;
    let mut inner = layout;
    while let LayoutKind::Array {
        range: None,
        element,
    } = &inner.kind
    {
        inner = element;
        levels += u64::from(matches!(
            element.kind,
            LayoutKind::Array { range: None, .. }
        ));
    }
    let depth = push_value(
        span,
        Some(crate::types::Ty::Integer),
        Some(64),
        ProcessValueKind::Number(ProcessNumber::Integer(vec![levels])),
        context,
    );
    let copy = push_value(
        span,
        None,
        Some(64),
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::ArrayCopy,
            arguments: vec![projected, depth],
        },
        context,
    );
    context.process_ir.value_layouts[copy.0 as usize] = Some(layout.clone());
    let mut value = match &layout.kind {
        LayoutKind::Array { element, .. } => elements::owned_elements(copy, element, context),
        _ => copy,
    };
    for (tag, code) in tags.iter().rev() {
        let arm = |pattern, value| ProcessValueMatchArm {
            pattern,
            value,
            span,
        };
        let code = ProcessPattern::Number(ProcessNumber::Integer(vec![*code]));
        let kind = ProcessValueKind::Match {
            scrutinee: *tag,
            arms: vec![arm(code, value), arm(ProcessPattern::Wildcard, projected)],
        };
        value = push_value(span, None, Some(64), kind, context);
        context.process_ir.value_layouts[value.0 as usize] = Some(layout.clone());
    }
    let Some(semantics) = process_place_assignment(projected, context.process_ir) else {
        return;
    };
    process.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Assign {
            semantics,
            driver_context: None,
            target: projected,
            value,
            span,
        });
}

/// The element type of the store `receiver` (a `Vec` variable or field),
/// when it is concrete: what a store method's `-> T` is at this call.
fn store_element_type(
    receiver: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    let concrete = |ty: &crate::types::Ty| {
        runtime_array_element(Some(ty)).is_some_and(|element| is_concrete_type(element, context))
    };
    let store = process_value_type(receiver, context)
        .filter(concrete)
        .or_else(|| {
            let layout = store_layout(receiver, process, context.process_ir)?;
            process_type_from_layout(layout, context.functions).filter(concrete)
        })?;
    runtime_array_element(Some(&store)).cloned()
}

/// Whether a `let` declares std's `String` (lang `String`): growable text.
fn declares_string(declaration: &ast::LetDecl, context: &LoweringContext<'_>) -> bool {
    matches!(&declaration.ty, Some(ast::Type::Path(path))
        if context.resolved.resolved(path.span).is_some()
            && context.resolved.resolved(path.span) == context.resolved.lang("String"))
}

/// `ty` with each unconstrained (`T[]`) level sized by the array literal
/// `value` at that level, the first element standing for the rest.
fn literal_lengths(ty: &crate::types::Ty, value: &ast::Expr) -> Option<crate::types::Ty> {
    let (
        crate::types::Ty::Array {
            elem,
            len,
            family: None,
            low,
        },
        ast::Expr::Array { elems, .. },
    ) = (ty, value)
    else {
        return None;
    };
    let len = match len {
        0 => u32::try_from(elems.len()).ok()?,
        len => *len,
    };
    let elem = elems
        .first()
        .and_then(|first| literal_lengths(elem, first))
        .unwrap_or_else(|| elem.as_ref().clone());
    Some(crate::types::Ty::Array {
        elem: Box::new(elem),
        len,
        family: None,
        low: *low,
    })
}

fn push_local(
    process: &mut ProcessCfg,
    declaration: &ast::LetDecl,
    context: &LoweringContext<'_>,
) -> ProcessLocalId {
    let id = ProcessLocalId(process.locals.len() as u32);
    let declared = declaration
        .ty
        .as_ref()
        .and_then(|ty| process_declared_type(ty, context));
    // A sized declaration is the local's type: `let u: signed<8> = 0 - 100;`
    // is a `signed<8>`, not the `integer` its initializer computes in. A
    // width-generic one (`let r: unsigned = v;`) takes the initializer's.
    // A `String` is growable whatever initializes it (alloc proposal).
    let ty = declared
        .clone()
        .filter(|ty| {
            declares_string(declaration, context)
                || !matches!(ty, crate::types::Ty::Array { len: 0, .. })
                    && is_concrete_type(ty, context)
        })
        .or_else(|| match (&declared, declaration.value.as_ref()) {
            // `let xs: T[] = [a, b, c];` takes the literal's length.
            (
                Some(crate::types::Ty::Array {
                    len: 0,
                    family: None,
                    ..
                }),
                Some(ast::Expr::Array { elems, .. }),
            ) if elems.is_empty() => declared.clone(),
            // Every unconstrained level does: `integer[][] = [[1, 2], [3,
            // 4]]` is an `integer[2][2]` (#423).
            // A `Vec<T>` stays growable, whatever fills it.
            (Some(declared), Some(value @ ast::Expr::Array { .. }))
                if matches!(declaration.ty, Some(ast::Type::Indexed { .. })) =>
            {
                literal_lengths(declared, value)
            }
            _ => None,
        })
        .or_else(|| {
            declaration
                .value
                .as_ref()
                .and_then(|value| context.typed.expr_type(ast::expr_span(value)))
                // `Vec::default()` knows no element: the declaration does.
                .filter(|ty| match ty {
                    crate::types::Ty::Error => false,
                    crate::types::Ty::Array { elem, .. } => {
                        !matches!(**elem, crate::types::Ty::Error)
                    }
                    _ => true,
                })
                .cloned()
        })
        .or(declared);
    let layout = process_local_layout(declaration, ty.as_ref(), context);
    process.locals.push(ProcessLocal {
        id,
        name: declaration.name.text.clone(),
        source: context.resolved.declared(declaration.name.span),
        span: declaration.span,
        scope: None,
        ty,
        layout,
        known: false,
    });
    id
}

/// A function's `static let`: one storage per test root and declaration,
/// found again by every later call, plus a flag saying whether its
/// initializer has run. The first call to reach the declaration runs it.
fn lower_function_static(
    declaration: &ast::LetDecl,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
    block: ProcessBlockId,
) -> Option<ProcessBlockId> {
    let Some(definition) = context.resolved.declared(declaration.name.span) else {
        return Some(block);
    };
    let owner = process.owner;
    let existing = context
        .process_ir
        .storages
        .iter()
        .find(|storage| storage.owner == owner && storage.source == Some(definition))
        .map(|storage| storage.id);
    // The type and layout a local of this declaration would have; the local
    // stays while the initializer is lowered, so a generic struct keeps its
    // layout (#385).
    push_local(process, declaration, context);
    let local = process.locals.last().cloned()?;
    let (storage, flag) = match existing {
        Some(storage) => (storage, ProcessStorageId(storage.0 + 1)),
        None => {
            let storage = ProcessStorageId(context.process_ir.storages.len() as u32);
            context.process_ir.storages.push(ProcessStorage {
                id: storage,
                owner,
                // By its definition too: two functions may each have a
                // `static let n`.
                name: format!("<static:{}>{}", definition.0, declaration.name.text),
                source: Some(definition),
                span: declaration.span,
                ty: local.ty.clone(),
                layout: local.layout.clone(),
                initializer: None,
                bindings: Vec::new(),
            });
            // Whether the initializer has run: one bit of state beside it.
            let flag = ProcessStorageId(context.process_ir.storages.len() as u32);
            context.process_ir.storages.push(ProcessStorage {
                id: flag,
                owner,
                name: format!("<static-init:{}>{}", definition.0, declaration.name.text),
                source: None,
                span: declaration.span,
                ty: Some(crate::types::Ty::Integer),
                layout: None,
                initializer: None,
                bindings: Vec::new(),
            });
            (storage, flag)
        }
    };
    let Some(value) = &declaration.value else {
        process.locals.pop();
        return Some(block);
    };
    // Initialized on first reach, as an ordinary assignment of this process,
    // so a call in the initializer is lowered like any other (#385): the
    // name is not in scope before its declaration, so nothing can tell.
    let span = declaration.span;
    let integer = Some(crate::types::Ty::Integer);
    let initialized = push_value(
        span,
        integer.clone(),
        Some(64),
        ProcessValueKind::Storage(flag),
        context,
    );
    let first = process.push_block();
    let join = process.push_block();
    process.blocks[block.0 as usize].terminator = ProcessTerminator::Branch {
        condition: initialized,
        then_block: join,
        else_block: first,
    };
    let target = push_value(
        span,
        local.ty.clone(),
        (local.layout.as_ref().and_then(SourceLayout::packed_width))
            .or_else(|| runtime_handle_width(local.layout.as_ref())),
        ProcessValueKind::Storage(storage),
        context,
    );
    if let Some(layout) = &local.layout {
        context.process_ir.value_layouts[target.0 as usize] = Some(layout.clone());
    }
    // Text and array literals become a runtime `String` or `Vec` as in an
    // ordinary `let` (#953).
    let value = runtime_initializer(value, local.ty.as_ref(), process, context, first);
    let one = push_value(
        span,
        integer,
        Some(64),
        ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
        context,
    );
    let flag_target = push_value(
        span,
        Some(crate::types::Ty::Integer),
        Some(64),
        ProcessValueKind::Storage(flag),
        context,
    );
    for (target, value) in [(target, value), (flag_target, one)] {
        process.blocks[first.0 as usize]
            .instructions
            .push(ProcessInstruction::Assign {
                semantics: ProcessAssignment::ImmediateStorage,
                driver_context: None,
                target,
                value,
                span,
            });
    }
    process.blocks[first.0 as usize].terminator = ProcessTerminator::Goto(join);
    // Locals the initializer needed follow it, and are read by position: then
    // it stays, and answers to its name no more, which is the storage's.
    if process.locals.len() == local.id.0 as usize + 1 {
        process.locals.pop();
    } else {
        process.locals[local.id.0 as usize].source = None;
    }
    Some(join)
}

/// The code a variant is stored as; its declaration gives only its number.
fn variant_code(owner: DefId, variant: DefId, context: &LoweringContext<'_>) -> Option<u64> {
    let number = context.functions.enum_value(owner, variant)?;
    let key = context.functions.enum_id_key(owner)?;
    Some(context.design.enum_code(&key, number).unwrap_or(number))
}

/// Resolve an enum-variant declaration to its elaborated code while
/// the resolver is still available. Backends must not rediscover std/user enum
/// values from a `DefId`, and the compiler must not hardcode Bool or logic
/// variant numbers.
fn definition_number(
    definition: crate::resolve::DefId,
    context: &LoweringContext<'_>,
) -> Option<ProcessNumber> {
    let variant = context.resolved.def(definition)?;
    if variant.kind != crate::resolve::DefKind::EnumVariant {
        return None;
    }
    let discriminant = variant_code(variant.parent?, definition, context)?;
    Some(ProcessNumber::Integer(vec![discriminant]))
}

/// Resolve a context-typed character literal through the enum declaration's
/// elaborated table. A kernel `Char` remains its Unicode scalar value; a
/// library enum such as `Bit` or `Logic` uses the code its variant is stored as.
fn character_number(
    character: char,
    ty: Option<&crate::types::Ty>,
    context: &LoweringContext<'_>,
) -> Option<ProcessNumber> {
    let crate::types::Ty::Named(definition, ..) = ty? else {
        return None;
    };
    let variant = context
        .resolved
        .enum_variant(*definition, &format!("'{character}'"))
        .or_else(|| {
            context
                .resolved
                .enum_variant(*definition, &character.to_string())
        })?;
    let discriminant = variant_code(*definition, variant, context)?;
    Some(ProcessNumber::Integer(vec![discriminant]))
}

/// Resolve a function parameter or function-local value in the innermost
/// active inline. Resolver identity keeps equal spellings in nested calls and
/// modules distinct without minting synthetic AST declarations.
fn inline_bound_value(path: &ast::Path, context: &LoweringContext<'_>) -> Option<ProcessValueId> {
    if path.segments.len() == 1 && path.segments[0].text == "self" {
        return context
            .inline_self_values
            .iter()
            .rev()
            .find_map(|value| *value);
    }
    let definition = context.resolved.resolved(path.span)?;
    context
        .value_bindings
        .iter()
        .rev()
        .find_map(|bindings| bindings.get(&definition).copied())
}

/// A conversion's source: a type's own declaration, or for an anonymous
/// array (`Logic[]`, as `From<Logic[]>` registers it) its element's with
/// the array depth.
fn conversion_source(
    ty: &crate::types::Ty,
    context: &LoweringContext<'_>,
) -> Option<(DefId, usize)> {
    match ty {
        crate::types::Ty::Array {
            family: None, elem, ..
        } => conversion_source(elem, context).map(|(owner, depth)| (owner, depth + 1)),
        other => Some((process_type_identity(other, context)?, 0)),
    }
}

fn process_type_key(ty: &crate::types::Ty, context: &LoweringContext<'_>) -> Option<String> {
    context
        .functions
        .type_id_key(process_type_owner(ty, context)?)
}

/// The operand a checked value type is, for selecting an impl's input.
fn process_operator_input(
    ty: &crate::types::Ty,
    context: &LoweringContext<'_>,
) -> Option<crate::ir::OperatorInput> {
    Some(
        context
            .functions
            .type_input(process_type_owner(ty, context)?),
    )
}

/// The declaration a checked value type's implementations belong to: a
/// kernel number's builtin, a nominal type, or an array's family.
/// The declaration two checked types are compared by: an applied view's
/// overload group, a kernel builtin by its resolver id.
fn process_type_identity(ty: &crate::types::Ty, context: &LoweringContext<'_>) -> Option<DefId> {
    process_type_owner(ty, context).map(|owner| context.functions.impl_owner_of(owner).0)
}

fn process_type_owner(ty: &crate::types::Ty, context: &LoweringContext<'_>) -> Option<DefId> {
    match ty {
        crate::types::Ty::Integer => context.resolved.builtin("integer"),
        crate::types::Ty::Natural => context.resolved.builtin("natural"),
        crate::types::Ty::Real => context.resolved.builtin("real"),
        crate::types::Ty::Char => context.resolved.builtin("Char"),
        crate::types::Ty::Named(definition, ..) => Some(*definition),
        crate::types::Ty::Array {
            family: Some(family),
            ..
        } => Some(*family),
        // A runtime store of elements dispatches to std's `Vec` (proposal
        // `vec`); a fixed array and a string have no owner.
        crate::types::Ty::Array {
            elem,
            len: 0,
            family: None,
            ..
        } if !matches!(elem.as_ref(), crate::types::Ty::Char) => context.resolved.lang("vec"),
        // A runtime string dispatches to std's `String` (alloc proposal).
        crate::types::Ty::Array {
            len: 0,
            family: None,
            ..
        } => context.resolved.lang("String"),
        crate::types::Ty::Array { family: None, .. }
        | crate::types::Ty::Tuple(_)
        | crate::types::Ty::Void
        | crate::types::Ty::Error => None,
    }
}

/// [`process_type_owner`] as the owner implementations are registered under.
fn process_impl_owner(
    ty: &crate::types::Ty,
    context: &LoweringContext<'_>,
) -> Option<crate::ir::ImplOwner> {
    Some(
        context
            .functions
            .impl_owner_of(process_type_owner(ty, context)?),
    )
}

/// The value of the instance's generic parameter `path` names, in a hardware
/// item lowered as a process: `K` of `impl<K: integer> Adder<K>`.
fn instance_parameter(path: &ast::Path, context: &LoweringContext<'_>) -> Option<i128> {
    let [name] = path.segments.as_slice() else {
        return None;
    };
    let definition = context.resolved.resolved(path.span)?;
    if context.resolved.kind_of(definition) != Some(crate::resolve::DefKind::Param) {
        return None;
    }
    context
        .parameters
        .get(&name.text)
        .map(|&value| i128::from(value))
}

/// Method dispatch retains the applied view while value lowering retains the
/// backing struct's storage type. Borrow the layout rather than cloning it.
fn process_view_method_owner(
    receiver: ProcessValueId,
    process: &ProcessCfg,
    ir: &ProcessIr,
) -> Option<crate::ir::ImplOwner> {
    let layout = process_value_source_layout(receiver, ir).or_else(|| {
        match &ir.values.get(receiver.0 as usize)?.kind {
            ProcessValueKind::Local {
                process: owner,
                local,
            } if *owner == process.id => process.locals.get(local.0 as usize)?.layout.as_ref(),
            ProcessValueKind::Field { base, field } => field_layout(*base, field, process, ir),
            _ => None,
        }
    })?;
    match &layout.kind {
        LayoutKind::Struct {
            view: Some(_),
            owner,
            ..
        } => *owner,
        _ => None,
    }
}

fn process_method_owner(
    receiver: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<crate::ir::ImplOwner> {
    // The applied view a layout records, with its backing struct.
    if let Some(owner) = process_view_method_owner(receiver, process, context.process_ir) {
        return Some(owner);
    }
    // As the declared layout of the signals a hardware item reads together does.
    if let Some(SourceLayout {
        kind:
            LayoutKind::Struct {
                view: Some(_),
                owner: Some(owner),
                ..
            },
        ..
    }) = signal_group_layout(receiver, context)
    {
        return Some(owner);
    }
    let span = context.process_ir.values.get(receiver.0 as usize)?.span;
    if let Some(crate::types::Ty::Named(owner, _)) = context.typed.expr_type(span) {
        if context.resolved.kind_of(*owner) == Some(crate::resolve::DefKind::View) {
            return Some(context.functions.impl_owner_of(*owner));
        }
    }
    process_value_type(receiver, context)
        .and_then(|ty| process_impl_owner(&ty, context))
        .or_else(|| {
            // A runtime store in a generic body can still have an open
            // element type in the checker. Its storage supplies that shape.
            let layout = store_layout(receiver, process, context.process_ir)?;
            process_impl_owner(
                &process_type_from_layout(layout, context.functions)?,
                context,
            )
        })
    // None: a fixed array has the blanket impls' methods only.
}

fn inline_signal_state(
    expression: &ast::Expr,
    state: ProcessSignalState,
    context: &LoweringContext<'_>,
) -> Option<ProcessValueKind> {
    let ast::Expr::Path(path) = expression else {
        return None;
    };
    let value = inline_bound_value(path, context)?;
    match &context.process_ir.values.get(value.0 as usize)?.kind {
        ProcessValueKind::Signal { signals, .. } => Some(ProcessValueKind::Signal {
            signals: signals.clone(),
            state,
        }),
        ProcessValueKind::Storage(storage) => Some(ProcessValueKind::StorageState {
            storage: *storage,
            state,
        }),
        _ => None,
    }
}

fn process_value_is_real(id: ProcessValueId, context: &LoweringContext<'_>) -> bool {
    let layout_is_real = |layout: &crate::ir::SourceLayout| {
        matches!(
            layout.kind,
            LayoutKind::Scalar {
                domain: crate::ir::ScalarDomain::Real,
                ..
            }
        )
    };
    // The graph is a DAG: an unrolled loop's selects share their operands,
    // so a walk without `seen` revisits them exponentially.
    let mut pending = vec![id];
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(value) = context.process_ir.values.get(id.0 as usize) else {
            continue;
        };
        if matches!(value.ty, Some(crate::types::Ty::Real))
            || process_value_source_layout(id, context.process_ir).is_some_and(layout_is_real)
        {
            return true;
        }
        match &value.kind {
            ProcessValueKind::Number(ProcessNumber::Real(_)) => return true,
            ProcessValueKind::Storage(storage) | ProcessValueKind::StorageState { storage, .. } => {
                let Some(storage) = context.process_ir.storages.get(storage.0 as usize) else {
                    continue;
                };
                if matches!(storage.ty, Some(crate::types::Ty::Real))
                    || storage.layout.as_ref().is_some_and(layout_is_real)
                {
                    return true;
                }
            }
            ProcessValueKind::Local { process, local } => {
                let Some(local) = context
                    .process_ir
                    .processes
                    .get(process.0 as usize)
                    .and_then(|process| process.locals.get(local.0 as usize))
                else {
                    continue;
                };
                if matches!(local.ty, Some(crate::types::Ty::Real))
                    || local.layout.as_ref().is_some_and(layout_is_real)
                {
                    return true;
                }
            }
            ProcessValueKind::Signal { signals, .. } => {
                if signals.iter().any(|signal| {
                    context
                        .design
                        .signals
                        .get(signal.0 as usize)
                        .and_then(|signal| context.design.source_layouts.get(&signal.path))
                        .is_some_and(layout_is_real)
                }) {
                    return true;
                }
            }
            ProcessValueKind::Unary {
                operation: ProcessUnaryOp::Neg,
                operand,
            } => pending.push(*operand),
            ProcessValueKind::Unary {
                operation: ProcessUnaryOp::Real(_) | ProcessUnaryOp::IntegerToReal,
                ..
            } => return true,
            ProcessValueKind::Binary {
                operation:
                    ProcessBinaryOp::FloatAdd
                    | ProcessBinaryOp::FloatSub
                    | ProcessBinaryOp::FloatMul
                    | ProcessBinaryOp::FloatDiv
                    | ProcessBinaryOp::FloatRem
                    | ProcessBinaryOp::FloatPow,
                ..
            } => return true,
            ProcessValueKind::Select {
                then_value,
                else_value,
                ..
            } => {
                pending.push(*then_value);
                pending.push(*else_value);
            }
            ProcessValueKind::ForeignCall {
                float_result: true, ..
            } => return true,
            ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::Uniform,
                ..
            } => return true,
            _ => {}
        }
    }
    false
}

/// Lower compiler-kernel conversions before they can survive as executable
/// calls. Their resolved builtin identity, rather than the leaf spelling,
/// distinguishes them from an ordinary user function with a similar name.
/// `integer(real)` is a signed numeric conversion; the other currently
/// supported kernel crossings preserve the source bits at the target width.
fn lower_process_kernel_conversion(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let ast::Expr::Call {
        callee,
        type_args,
        qualifier: None,
        args,
        bang: false,
        span,
    } = expression
    else {
        return None;
    };
    if !type_args.is_empty() || args.len() != 1 {
        return None;
    }
    let ast::Expr::Path(path) = callee.as_ref() else {
        return None;
    };
    let definition = context.resolved.resolved(path.span)?;
    let definition = context.resolved.def(definition)?;
    if definition.kind != crate::resolve::DefKind::Builtin {
        return None;
    }
    let name = definition.name.clone();
    let target = match name.as_str() {
        "integer" => crate::types::Ty::Integer,
        "natural" => crate::types::Ty::Natural,
        "Char" => crate::types::Ty::Char,
        "real" => crate::types::Ty::Real,
        _ => return None,
    };
    let operand_type = context
        .typed
        .expr_type(ast::expr_span(&args[0]))
        .filter(|ty| !matches!(ty, crate::types::Ty::Error))
        .cloned();
    let mut operand = value_ref_with_type(&args[0], process, context, operand_type.as_ref());
    // `real(x)` for a type with `impl From<S> for real` (`real(ufixed)`) is
    // that conversion, not the kernel reading of its word.
    if let Some(function) = operand_type
        .clone()
        .or_else(|| process_value_type(operand, context))
        .and_then(|source| context.functions.get_conversion(&target, &source))
    {
        if let Some(value) = inline_process_function(
            function,
            ast::expr_span(expression),
            None,
            &[operand],
            process,
            context,
            Some(&target),
        ) {
            return Some(value);
        }
        // A body that is not one value (a loop, a reassigned local) expands
        // in the CFG, which finds it by the call's type: untyped, as a
        // format argument is, it stayed an unlowerable call (#921).
        let callee = value_ref(callee, process, context);
        let kind = ProcessValueKind::Call {
            callee,
            type_arguments: Vec::new(),
            arguments: vec![operand],
            bang: false,
        };
        let width = source_value_width(&kind, Some(&target), process, context);
        return Some(push_value(*span, Some(target), width, kind, context));
    }
    operand = enum_number(operand, operand_type.as_ref(), *span, context);
    let operand_is_real = matches!(operand_type, Some(crate::types::Ty::Real))
        || process_value_is_real(operand, context);
    let natural_operand = matches!(operand_type, Some(crate::types::Ty::Natural));
    let integer_operand = matches!(operand_type, Some(crate::types::Ty::Integer));
    let checked = |operation| ProcessValueKind::Unary { operation, operand };
    let kind = if name == "natural" && operand_is_real {
        checked(ProcessUnaryOp::RealToNatural)
    } else if name == "natural" && integer_operand {
        checked(ProcessUnaryOp::IntegerToNatural)
    } else if name == "integer" && natural_operand {
        checked(ProcessUnaryOp::NaturalToInteger)
    } else if name == "real" && natural_operand {
        checked(ProcessUnaryOp::NaturalToReal)
    } else if name == "integer" && operand_is_real {
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::RealToInteger,
            operand,
        }
    } else if name == "real" && !operand_is_real {
        // `real(n)`: the number n, not its bits read as an f64.
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::IntegerToReal,
            operand,
        }
    } else {
        ProcessValueKind::RawResize { operand }
    };
    let width = source_value_width(&kind, Some(&target), process, context)?;
    Some(push_value(*span, Some(target), Some(width), kind, context))
}

/// Whether a representation-preserving enum conversion is total. A nominal
/// derivation must connect the two types, and every source symbol must exist
/// in the target domain; an unrelated enum with the same width is never a
/// conversion route.
fn process_enum_conversion_is_total(
    context: &LoweringContext<'_>,
    target: DefId,
    source: DefId,
) -> bool {
    let declarations = context.functions.declarations();
    let ancestor = |ancestor: DefId, mut current: DefId| {
        let mut seen = std::collections::HashSet::new();
        while seen.insert(current) {
            let Some(base) = declarations.enum_base(current) else {
                return false;
            };
            if base == ancestor {
                return true;
            }
            current = base;
        }
        false
    };
    // Each variant by its symbol, as the waveform names it.
    let symbols = |owner: DefId| {
        context.functions.enum_members(owner).map(|members| {
            members
                .iter()
                .filter_map(|(variant, value)| {
                    (*value)?;
                    Some(context.resolved.def(*variant)?.name.as_str())
                })
                .collect::<Vec<_>>()
        })
    };
    let connected = ancestor(target, source) || ancestor(source, target);
    connected
        && symbols(source)
            .zip(symbols(target))
            .is_some_and(|(source, target)| source.iter().all(|symbol| target.contains(symbol)))
}

/// Lower a user-type conversion through the exact source-owned `From` body or
/// through a total enum derivation. The frontend has already rejected calls
/// with no route, so a miss here remains fail-closed instead of reinterpreting
/// unrelated nominal values by width.
fn lower_process_named_conversion(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let ast::Expr::Call {
        callee,
        type_args,
        qualifier: None,
        args,
        bang: false,
        span,
    } = expression
    else {
        return None;
    };
    if let Some(call) = context.typed.array_from_calls().get(span) {
        let [argument] = args.as_slice() else {
            return None;
        };
        let function = context.functions.impl_method(call.function)?;
        // The checker retains collection identities. Process values store
        // their handle layouts, including inside the fixed source array.
        let source = process_collection_type(&call.source, context.resolved);
        let target = process_collection_type(&call.target, context.resolved);
        let operand = value_ref_with_type(argument, process, context, Some(&source));
        let first = context.process_ir.values.len();
        if let Some(result) = inline_process_function(
            function,
            *span,
            None,
            &[operand],
            process,
            context,
            Some(&target),
        ) {
            return Some(result);
        }
        truncate_process_values(context, first);
        let callee = push_value(
            *span,
            None,
            None,
            ProcessValueKind::Definition(call.function),
            context,
        );
        let kind = ProcessValueKind::Call {
            callee,
            type_arguments: Vec::new(),
            arguments: vec![operand],
            bang: false,
        };
        let width = source_value_width(&kind, Some(&target), process, context);
        return Some(push_value(*span, Some(target), width, kind, context));
    }
    let [argument] = args.as_slice() else {
        return None;
    };
    let ast::Expr::Path(path) = callee.as_ref() else {
        return None;
    };
    let definition = context.resolved.resolved(path.span)?;
    if !matches!(
        context.resolved.kind_of(definition),
        Some(crate::resolve::DefKind::Struct | crate::resolve::DefKind::Enum)
    ) {
        return None;
    }
    let target_type = if type_args.is_empty() {
        return_type
            .filter(|ty| !matches!(ty, crate::types::Ty::Error))
            .cloned()
            .unwrap_or_else(|| crate::types::Ty::named(definition))
    } else {
        process_declared_type(
            &ast::Type::Generic {
                base: Box::new(ast::Type::Path(path.clone())),
                args: type_args.clone(),
                span: *span,
            },
            context,
        )?
    };
    // A string literal fills a newtype's field (`B("0110")`); the raw resize
    // shapes it there.
    if matches!(argument, ast::Expr::StrLit { .. })
        && process_layout_for_type(&target_type, *span, context)
            .is_some_and(|layout| matches!(layout.kind, LayoutKind::Struct { ref fields, .. } if fields.len() == 1))
    {
        return None;
    }
    let target = (process_type_identity(&target_type, context)?, 0);
    // Text into a packed family (`Byte("00000001")` of `struct
    // Byte([Bit; 8])`) is that family's value: its first character the
    // left label, the MSB (#853). Read as a plain array, it put the first
    // character in bit 0.
    if let (
        ast::Expr::StrLit { .. },
        crate::types::Ty::Array {
            family: Some(_), ..
        },
    ) = (argument, &target_type)
    {
        let probe = context.process_ir.values.len();
        let value = value_ref_with_type(argument, process, context, Some(&target_type));
        if matches!(
            context.process_ir.values[value.0 as usize].kind,
            ProcessValueKind::BitString { .. }
        ) {
            return Some(value);
        }
        truncate_process_values(context, probe);
    }
    // `Vec<String>(["a", "bc"])`: the literal's elements are the vector's,
    // as `let s: Vec<String> = ["a", "bc"];` types them.
    let vec_literal = match argument {
        ast::Expr::Array { elems, .. } => runtime_vec_element(&target_type, context.resolved)
            .and_then(|element| {
                Some(crate::types::Ty::Array {
                    elem: Box::new(element.clone()),
                    len: u32::try_from(elems.len()).ok()?,
                    family: None,
                    low: 0,
                })
            }),
        _ => None,
    };
    // The checker types an unsized conversion's argument as its target
    // (`unsigned(v)`); an anonymous array argument is the array it is.
    let probe = context.process_ir.values.len();
    let lowered = value_ref_with_type(argument, process, context, None);
    let own = process_value_type(lowered, context)
        .filter(|ty| matches!(ty, crate::types::Ty::Array { family: None, .. }));
    truncate_process_values(context, probe);
    let source_type = vec_literal.or(own).or_else(|| {
        context
            .typed
            .expr_type(ast::expr_span(argument))
            .filter(|ty| !matches!(ty, crate::types::Ty::Error))
            .cloned()
    })?;
    let first_value = context.process_ir.values.len();
    let operand = value_ref_with_type(argument, process, context, Some(&source_type));

    if let Some(function) = context.functions.get_conversion(&target_type, &source_type) {
        let result = inline_process_function(
            function,
            *span,
            None,
            &[operand],
            process,
            context,
            Some(&target_type),
        );
        if result.is_some() {
            return result;
        }
        // A body that is not one value (a loop, a statement `if`) expands in
        // the CFG as any call does; the raw resize below used to stand in for
        // it silently. The CFG finds the body by these two types.
        truncate_process_values(context, first_value);
        let callee = value_ref(callee, process, context);
        let operand = value_ref_with_type(argument, process, context, Some(&source_type));
        let kind = ProcessValueKind::Call {
            callee,
            type_arguments: Vec::new(),
            arguments: vec![operand],
            bang: false,
        };
        let width = source_value_width(&kind, Some(&target_type), process, context);
        return Some(push_value(*span, Some(target_type), width, kind, context));
    }

    // A newtype unwrapped to its base enum (`Mode(im)` of `struct
    // InnerMode(Mode)`) is the enum's own value (#712). A struct base
    // converts field by field elsewhere.
    let unwraps = context.resolved.kind_of(definition) == Some(crate::resolve::DefKind::Enum)
        && matches!(&source_type, crate::types::Ty::Named(source_definition, _)
        if context.modules.iter().flat_map(|module| &module.items).any(|item| matches!(
            item,
            ast::Item::Struct(declaration)
                if declaration.fields.is_empty()
                    && context.resolved.declared(declaration.name.span) == Some(*source_definition)
                    && matches!(&declaration.base, Some(ast::Type::Path(base))
                        if context.resolved.resolved(base.span) == Some(definition))
        )));
    let source = conversion_source(&source_type, context)?;
    if target == source
        || unwraps
        || (source.1 == 0 && process_enum_conversion_is_total(context, target.0, source.0))
    {
        // A width-generic target (`unsigned(v)` for a `v: signed`) keeps the
        // operand's width: only the family changes.
        let target_type = match (&target_type, &source_type) {
            (
                crate::types::Ty::Array {
                    len: 0,
                    elem,
                    family,
                    ..
                },
                crate::types::Ty::Array { len, .. },
            ) => crate::types::Ty::Array {
                elem: elem.clone(),
                len: *len,
                family: *family,
                low: 0,
            },
            _ => target_type,
        };
        let kind = ProcessValueKind::RawResize { operand };
        let width = source_value_width(&kind, Some(&target_type), process, context)
            .or(context.process_ir.values[operand.0 as usize].bit_width)?;
        return Some(push_value(
            *span,
            Some(target_type),
            Some(width),
            kind,
            context,
        ));
    }

    truncate_process_values(context, first_value);
    None
}

/// Lower a value-transparent conversion to the language's explicit raw resize
/// operation. Packed families (`unsigned<N>(value)`), nominal one-field
/// newtypes (`Byte(value)`), and the family-preserving `resize(value, width)`
/// intrinsic all preserve the operand's bits while changing its declared
/// type/width; resizing itself always truncates or zero-extends.
fn lower_process_raw_resize(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    target: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let ast::Expr::Call {
        callee,
        type_args,
        qualifier: None,
        args,
        span,
        ..
    } = expression
    else {
        return None;
    };
    // `Tagged<8>(5)` of a generic newtype: the written type is the target.
    let written = match callee.as_ref() {
        ast::Expr::Path(path) if !type_args.is_empty() => {
            match process_declared_type(
                &ast::Type::Generic {
                    base: Box::new(ast::Type::Path(path.clone())),
                    args: type_args.clone(),
                    span: *span,
                },
                context,
            )? {
                sized @ crate::types::Ty::Array {
                    family: Some(_), ..
                } if matches!(sized, crate::types::Ty::Array { len, .. } if len > 0) => Some(sized),
                // `Bits<2>(['1', '0'])` of a struct over an array: the type
                // it writes, as `Bits(..)` takes from where it goes (#973).
                named @ crate::types::Ty::Named(_, Some(_)) => Some(named),
                _ => return None,
            }
        }
        _ if !type_args.is_empty() => return None,
        // `T8(6)` of `type T8 = Tagged<8>`: the alias's sized family.
        ast::Expr::Path(path)
            if context
                .resolved
                .resolved(path.span)
                .is_some_and(|definition| {
                    context
                        .functions
                        .declarations()
                        .alias_target(definition)
                        .is_some()
                }) =>
        {
            match process_declared_type(&ast::Type::Path(path.clone()), context) {
                Some(
                    sized @ crate::types::Ty::Array {
                        family: Some(_), ..
                    },
                ) if matches!(sized, crate::types::Ty::Array { len, .. } if len > 0) => Some(sized),
                _ => None,
            }
        }
        _ => None,
    };
    if let ast::Expr::Path(path) = callee.as_ref() {
        let intrinsic_resize = path.segments.len() == 1
            && path.segments[0].text == "resize"
            && context
                .resolved
                .resolved(path.span)
                .is_none_or(|definition| {
                    context.resolved.def(definition).is_some_and(|definition| {
                        definition.kind == crate::resolve::DefKind::Builtin
                            && definition.name == "resize"
                    })
                });
        if intrinsic_resize {
            let [operand, width] = args.as_slice() else {
                return None;
            };
            let operand_type = context
                .typed
                .expr_type(ast::expr_span(operand))
                .filter(|ty| !matches!(ty, crate::types::Ty::Error))
                .cloned();
            let operand = value_ref_with_type(operand, process, context, operand_type.as_ref());
            let first_width_value = context.process_ir.values.len();
            let width =
                value_ref_with_type(width, process, context, Some(&crate::types::Ty::Integer));
            let width = arena_constant_integer(width, &context.process_ir.values)
                .and_then(|width| u32::try_from(width).ok())
                .filter(|width| *width != 0)?;
            truncate_process_values(context, first_width_value);

            let operand_type = process_value_type(operand, context);
            // A widening `resize(x, n)` is `F[n](x)` for `x`'s family `F`, as
            // in hardware: `From<signed> for signed` sign-extends.
            let widening = context.process_ir.values[operand.0 as usize]
                .bit_width
                .is_some_and(|operand_width| width > operand_width);
            if let (
                Some(crate::types::Ty::Array {
                    family: Some(family),
                    ..
                }),
                true,
            ) = (&operand_type, widening)
            {
                let ty = operand_type.as_ref()?;
                let function = context.functions.get_conversion(ty, ty);
                if let Some(function) = function {
                    if let Some(value) = inline_with_self_format(
                        function,
                        *family,
                        &args[1],
                        &[operand],
                        *span,
                        first_width_value,
                        process,
                        context,
                        target,
                        context.resolved.declared(function.name.span),
                    ) {
                        return Some(value);
                    }
                }
            }
            let scalar_input = !matches!(operand_type, Some(crate::types::Ty::Array { .. }));
            let target = match operand_type {
                Some(crate::types::Ty::Array { elem, family, .. }) => crate::types::Ty::Array {
                    elem,
                    family,
                    len: width,
                    low: 0,
                },
                Some(operand_type) => target.cloned().unwrap_or(operand_type),
                None => target.cloned()?,
            };
            if scalar_input && matches!(target, crate::types::Ty::Array { family: None, .. }) {
                return scalar_resize_elements(*span, operand, &target, width, context);
            }
            return Some(push_value(
                *span,
                Some(target),
                Some(width),
                ProcessValueKind::RawResize { operand },
                context,
            ));
        }
    }
    if args.len() != 1 {
        return None;
    }
    let declared = crate::ir::lower_helpers::expr_to_type(callee)?;
    let declared_target = process_declared_type(&declared, context);
    let target = declared_target
        .as_ref()
        .filter(|ty| matches!(ty, crate::types::Ty::Array { len, .. } if *len > 0))
        .or(target);
    // `Byte(['0', '1', ..])`: an array of bit characters is the bit string
    // it spells, which reads through the newtype's field; an unpacked array
    // into a packed newtype had no lowering (#405).
    let spelled = match &args[0] {
        ast::Expr::Array { elems, span }
            if !elems.is_empty()
                && elems
                    .iter()
                    .all(|elem| matches!(elem, ast::Expr::CharLit { .. })) =>
        {
            Some(ast::Expr::StrLit {
                text: elems
                    .iter()
                    .filter_map(|elem| match elem {
                        ast::Expr::CharLit { ch, .. } => Some(*ch),
                        _ => None,
                    })
                    .collect(),
                span: *span,
            })
        }
        _ => None,
    };
    let argument = spelled.as_ref().unwrap_or(&args[0]);
    if let (Some(target @ crate::types::Ty::Array { len, .. }), ast::Expr::Path(path)) =
        (&written, callee.as_ref())
    {
        if context
            .resolved
            .resolved(path.span)
            .is_some_and(|definition| {
                context
                    .functions
                    .declarations()
                    .alias_target(definition)
                    .is_some()
            })
        {
            let operand_type = context
                .typed
                .expr_type(ast::expr_span(argument))
                .filter(|ty| !matches!(ty, crate::types::Ty::Error))
                .cloned();
            let operand = value_ref_with_type(argument, process, context, operand_type.as_ref());
            return Some(push_converted(
                *span,
                target.clone(),
                *len,
                ProcessValueKind::RawResize { operand },
                context,
            ));
        }
    }
    let target = match callee.as_ref() {
        ast::Expr::Index { base, index, .. } => {
            let ast::Expr::Path(path) = base.as_ref() else {
                return None;
            };
            let definition = context.resolved.resolved(path.span)?;
            let family = definition;
            let element = context.functions.family_element_enum(definition)?;
            // A bound is a constant, or a function's value parameter bound
            // at its call (`unsigned<W>(v)` of `slice_lo<W>` with `W` taken
            // from the result, #564), which lowers to one.
            let mut eval = |bound: &ast::Expr| {
                crate::ir::eval_const_fns(bound, context.parameters, context.functions, 0).or_else(
                    || {
                        let first = context.process_ir.values.len();
                        let value = value_ref_with_type(
                            bound,
                            process,
                            context,
                            Some(&crate::types::Ty::Integer),
                        );
                        let constant = arena_constant_integer(value, &context.process_ir.values)
                            .and_then(|value| i64::try_from(value).ok());
                        truncate_process_values(context, first);
                        constant
                    },
                )
            };
            let (len, low) = match index.as_ref() {
                ast::Expr::Range { lo, hi, .. } => {
                    let (left, right) = eval(lo).zip(eval(hi))?;
                    (
                        u32::try_from(left.abs_diff(right).checked_add(1)?).ok()?,
                        left.min(right),
                    )
                }
                width => (u32::try_from(eval(width)?).ok()?, 0),
            };
            let (elem, family) = match target {
                Some(crate::types::Ty::Array {
                    elem,
                    family: Some(target_family),
                    ..
                }) => (elem.clone(), *target_family),
                _ => (Box::new(crate::types::Ty::named(element)), family),
            };
            crate::types::Ty::Array {
                elem,
                family: Some(family),
                len,
                low,
            }
        }
        ast::Expr::Path(path) => {
            let definition = context.resolved.resolved(path.span)?;
            if context.resolved.def(definition)?.kind != crate::resolve::DefKind::Struct {
                return None;
            }
            // `unsigned(v)` on a `signed`: a packed family without a width
            // changes the family and keeps the operand's width.
            let family = definition;
            let packed = context
                .design
                .array_element_of_family
                .contains_key(&definition);
            if packed {
                // A string literal is the vector under the family: `B("0110")`
                // for `struct B(Bit[4])` lowered "0110" as text.
                let operand_type = match (argument, target) {
                    (
                        ast::Expr::StrLit { text, .. },
                        Some(crate::types::Ty::Array {
                            elem,
                            len,
                            family,
                            low,
                        }),
                    ) => Some(crate::types::Ty::Array {
                        elem: elem.clone(),
                        len: if *len == 0 {
                            u32::try_from(text.chars().count()).ok()?
                        } else {
                            *len
                        },
                        family: *family,
                        low: *low,
                    }),
                    _ => context
                        .typed
                        .expr_type(ast::expr_span(argument))
                        .filter(|ty| !matches!(ty, crate::types::Ty::Error))
                        .cloned(),
                };
                let operand =
                    value_ref_with_type(argument, process, context, operand_type.as_ref());
                if let Some(target @ crate::types::Ty::Array { len, .. }) = written {
                    return Some(push_converted(
                        *span,
                        target,
                        len,
                        ProcessValueKind::RawResize { operand },
                        context,
                    ));
                }
                let width = context.process_ir.values[operand.0 as usize].bit_width?;
                if matches!(argument, ast::Expr::StrLit { .. }) {
                    // The contextual literal already has this nominal representation; a raw
                    // resize would turn its packed enum/meta encoding back into scalar text.
                    if let Some(layout) =
                        process_binding_layout(Some(&declared), *span, operand, process, context)
                            .filter(|layout| layout.packed_width() == Some(width))
                    {
                        context.process_ir.value_layouts[operand.0 as usize] = Some(layout);
                    }
                    context.process_ir.values[operand.0 as usize].span = *span;
                    return Some(operand);
                }
                let (elem, len) = match process_value_type(operand, context) {
                    Some(crate::types::Ty::Array { elem, len, .. }) if len > 0 => (elem, len),
                    _ => (Box::new(crate::types::Ty::Error), width),
                };
                let target = crate::types::Ty::Array {
                    elem,
                    family: Some(family),
                    len,
                    low: 0,
                };
                let value = push_converted(
                    *span,
                    target,
                    width,
                    ProcessValueKind::RawResize { operand },
                    context,
                );
                if let Some(layout) =
                    process_binding_layout(Some(&declared), *span, value, process, context)
                        .filter(|layout| layout.packed_width() == Some(width))
                {
                    context.process_ir.value_layouts[value.0 as usize] = Some(layout);
                }
                return Some(value);
            }
            let named = (written.as_ref())
                .filter(|written| matches!(written, crate::types::Ty::Named(..)))
                .or(target);
            match named {
                Some(target @ crate::types::Ty::Named(target_definition, _))
                    if *target_definition == definition =>
                {
                    target.clone()
                }
                // A newtype over a vector is checked as that vector of its
                // own family (`struct B(Bit[4])` is `B`-family `Bit[4]`).
                Some(
                    vector @ crate::types::Ty::Array {
                        family: Some(name), ..
                    },
                ) if *name == family => vector.clone(),
                None | Some(crate::types::Ty::Error) => crate::types::Ty::named(definition),
                _ => return None,
            }
        }
        _ => return None,
    };
    if !matches!(
        target,
        crate::types::Ty::Array {
            family: Some(_),
            ..
        } | crate::types::Ty::Named(..)
    ) {
        return None;
    }
    // A string literal is the family's own vector at its own length, its
    // first character the MSB (#853), as `let v: unsigned<4> = "1010";`
    // reads it; the constructor then resizes it like any operand
    // (`unsigned<8>("1010")` zero-extends). Read as a plain array, its first
    // character landed in bit 0: `unsigned<4>("1010")` was 1.
    let literal_length = match argument {
        ast::Expr::StrLit { text, .. } => u32::try_from(text.chars().count()).ok(),
        _ => None,
    };
    // A string literal reads through the newtype's field: `B("0110")` with
    // `struct B(Bit[4])` lowered "0110" as text, which no raw resize can
    // carry.
    let field_type = match (argument, &target) {
        (
            ast::Expr::StrLit { .. },
            crate::types::Ty::Array {
                elem, len, family, ..
            },
        ) if literal_length != Some(*len) => Some(crate::types::Ty::Array {
            elem: elem.clone(),
            len: literal_length?,
            family: *family,
            low: 0,
        }),
        (ast::Expr::StrLit { .. }, crate::types::Ty::Array { .. }) => Some(target.clone()),
        (ast::Expr::StrLit { .. }, _) => {
            process_layout_for_type(&target, *span, context).and_then(|layout| match layout.kind {
                LayoutKind::Struct { fields, .. } if fields.len() == 1 => {
                    process_type_from_layout(&fields[0].layout, context.functions)
                }
                _ => None,
            })
        }
        _ => None,
    };
    // An untyped aggregate literal, which a tuple (`Pair((1, 2))` of
    // `struct Pair((unsigned<8>, unsigned<8>))`) is after checking, takes
    // its fields' widths from the newtype: on its own it typed as plain
    // integers (#383).
    let tuple_literal = matches!(
        (argument, &target),
        (
            ast::Expr::Construct { ty: None, .. },
            crate::types::Ty::Named(..)
        )
    );
    // `Pair([2, 3])` of `struct Pair<T>([T; 2])`: a newtype over an
    // unpacked array is built from that one field, as `Pair { [2, 3] }` is.
    // A raw resize of the array into the record had no lowering.
    let array_field = match &target {
        crate::types::Ty::Named(..) => {
            process_layout_for_type(&target, *span, context).and_then(|layout| match layout.kind {
                LayoutKind::Struct { fields, .. }
                    if fields.len() == 1
                        && (is_plain_packed(&fields[0].layout)
                            || matches!(fields[0].layout.kind, LayoutKind::Array { .. })) =>
                {
                    process_type_from_layout(&fields[0].layout, context.functions)
                }
                _ => None,
            })
        }
        _ => None,
    };
    let operand_type = field_type
        .or_else(|| array_field.clone())
        .or_else(|| literal_arithmetic(argument).map(|_| target.clone()))
        .or_else(|| tuple_literal.then(|| target.clone()))
        .or_else(|| {
            context
                .typed
                .expr_type(ast::expr_span(argument))
                .filter(|ty| !matches!(ty, crate::types::Ty::Error))
                .cloned()
        });
    let operand = value_ref_with_type(argument, process, context, operand_type.as_ref());
    // A literal as wide as the family already is its value: a raw resize
    // would turn its metavalue companion back into text.
    if let (Some(length), crate::types::Ty::Array { len, .. }) = (literal_length, &target) {
        if length == *len {
            context.process_ir.values[operand.0 as usize].span = *span;
            return Some(operand);
        }
        // Resized, it carries its companion as a vector of its own length does.
        if let Some(layout) = operand_type
            .as_ref()
            .and_then(|ty| process_layout_for_type(ty, *span, context))
        {
            context.process_ir.value_layouts[operand.0 as usize] = Some(layout);
        }
    }
    // `Wrapper(Inner { .x = 42 })`, `Pair((1, 2))`: a newtype derives its
    // base's fields, so a constructed base is the newtype built from the same
    // fields. A raw resize of an aggregate construct did not lower (#176).
    if let (crate::types::Ty::Named(..), ProcessValueKind::Construct { fields, spread, .. }) =
        (&target, &context.process_ir.values[operand.0 as usize].kind)
    {
        let kind = ProcessValueKind::Construct {
            ty: Some(target.clone()),
            fields: fields.clone(),
            spread: *spread,
        };
        let width = context.process_ir.values[operand.0 as usize].bit_width;
        let layout = process_layout_for_type(&target, *span, context);
        let value = push_value(*span, Some(target), width, kind, context);
        context.process_ir.value_layouts[value.0 as usize] = layout;
        return Some(value);
    }
    if array_field.is_some() {
        let kind = ProcessValueKind::Construct {
            ty: Some(target.clone()),
            fields: vec![ProcessAggregateField {
                name: None,
                value: Some(operand),
                span: ast::expr_span(argument),
            }],
            spread: None,
        };
        let width = context.process_ir.values[operand.0 as usize].bit_width;
        let layout = process_layout_for_type(&target, *span, context);
        let value = push_value(*span, Some(target), width, kind, context);
        context.process_ir.value_layouts[value.0 as usize] = layout;
        return Some(value);
    }
    let operand = numeric_operand(operand, &target, *span, context);
    let kind = ProcessValueKind::RawResize { operand };
    let width = source_value_width(&kind, Some(&target), process, context)?;
    let value = push_converted(*span, target, width, kind, context);
    if let Some(layout) = process_binding_layout(Some(&declared), *span, value, process, context)
        .filter(|layout| layout.packed_width() == Some(width))
    {
        context.process_ir.value_layouts[value.0 as usize] = Some(layout);
    }
    Some(value)
}

/// Anonymous arrays store their elements' codes, not a packed family's value bits.
fn scalar_resize_elements(
    span: crate::diag::Span,
    operand: ProcessValueId,
    target: &crate::types::Ty,
    width: u32,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let crate::types::Ty::Array {
        elem, family: None, ..
    } = target
    else {
        return None;
    };
    let element = process_layout_for_type(elem, span, context)?;
    let LayoutKind::Scalar {
        domain: crate::ir::ScalarDomain::Enum(name),
        ..
    } = &element.kind
    else {
        return None;
    };
    let encoding = context.design.logic_encodings.get(name)?;
    let (low, high) = (encoding.binary_value(false)?, encoding.binary_value(true)?);
    let element_width = element.packed_width()?;
    let physical_width = width.checked_mul(element_width)?;
    let word_width = context
        .process_ir
        .values
        .get(operand.0 as usize)?
        .bit_width?
        .max(width);
    let word = push_value(
        span,
        None,
        Some(word_width),
        ProcessValueKind::RawResize { operand },
        context,
    );
    let digit = |discriminant, context: &mut LoweringContext<'_>| {
        let value = push_value(
            span,
            Some(elem.as_ref().clone()),
            Some(element_width),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![discriminant])),
            context,
        );
        context.process_ir.value_layouts[value.0 as usize] = Some(element.clone());
        value
    };
    let (low, high) = (digit(low, context), digit(high, context));
    let mut elements = Vec::with_capacity(width as usize);
    for position in (0..width).rev() {
        let index = push_value(
            span,
            Some(crate::types::Ty::Integer),
            crate::types::Ty::Integer.bit_width(),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![u64::from(position)])),
            context,
        );
        let shifted = push_inline_binary(
            span,
            ProcessBinaryOp::Shr,
            word,
            index,
            Some(word_width),
            context,
        );
        let bit = push_value(
            span,
            None,
            Some(1),
            ProcessValueKind::RawResize { operand: shifted },
            context,
        );
        let value = push_value(
            span,
            Some(elem.as_ref().clone()),
            Some(element_width),
            ProcessValueKind::Select {
                condition: bit,
                then_value: high,
                else_value: low,
            },
            context,
        );
        context.process_ir.value_layouts[value.0 as usize] = Some(element.clone());
        elements.push(value);
    }
    Some(push_value(
        span,
        Some(crate::types::Ty::Array {
            elem: elem.clone(),
            len: width,
            family: None,
            low: 0,
        }),
        Some(physical_width),
        ProcessValueKind::Array(elements),
        context,
    ))
}

/// `l == 3`: a number literal beside an enum stored as other codes is the
/// variant the source numbers so.
fn variant_numbered(
    literal: &ast::Expr,
    value: ProcessValueId,
    other: ProcessValueId,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let ast::Expr::Int { text, span } = literal else {
        return value;
    };
    let code = process_value_type(other, context)
        .and_then(|ty| process_type_key(&ty, context))
        .zip(crate::ir::lower_helpers::parse_int(text))
        .and_then(|(name, number)| context.design.enum_code(&name, number));
    let Some(code) = code else {
        return value;
    };
    let ty = process_value_type(other, context);
    let width = context.process_ir.values[other.0 as usize].bit_width;
    let width = width.map(|width| width.max(crate::ir::storage::bits_for(code)));
    let kind = ProcessValueKind::Number(ProcessNumber::Integer(vec![code]));
    push_value(*span, ty, width, kind, context)
}

/// `operand` as a number: an enum stored as other codes gives the number its
/// source gives the variant.
fn enum_number(
    operand: ProcessValueId,
    ty: Option<&crate::types::Ty>,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let ty = ty.cloned().or_else(|| process_value_type(operand, context));
    let Some(numbers) = ty
        .and_then(|ty| process_type_key(&ty, context))
        .and_then(|name| context.design.enum_numbers.get(&name))
    else {
        return operand;
    };
    let mut push = |width, kind| {
        let ty = Some(crate::types::Ty::Integer);
        push_value(span, ty, Some(width), kind, context)
    };
    let constant = |words| ProcessValueKind::Number(ProcessNumber::Integer(words));
    let (words, bits) = crate::ir::storage::number_table(numbers);
    let table_width = (words.len() as u32 * 64).max(64);
    let code = push(64, ProcessValueKind::RawResize { operand });
    let stride = push(64, constant(vec![u64::from(bits)]));
    let binary = |operation, left, right| ProcessValueKind::Binary {
        operation,
        left,
        right,
    };
    let offset = push(64, binary(ProcessBinaryOp::Mul, code, stride));
    let table = push(table_width, constant(words));
    let shifted = push(table_width, binary(ProcessBinaryOp::Shr, table, offset));
    let entry = push(bits, ProcessValueKind::RawResize { operand: shifted });
    push(64, ProcessValueKind::RawResize { operand: entry })
}

/// `unsigned<8>(3.7)`: a real converts to a vector by value, as hardware
/// does, not as its f64 bit pattern (#568); `core::intrinsics::to_bits`
/// reads the bits.
fn numeric_operand(
    operand: ProcessValueId,
    target: &crate::types::Ty,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let vector = matches!(
        target,
        crate::types::Ty::Array {
            family: Some(_),
            ..
        }
    );
    if vector {
        let number = enum_number(operand, None, span, context);
        if number != operand {
            return number;
        }
    }
    if !vector || !process_value_is_real(operand, context) {
        return operand;
    }
    push_value(
        span,
        Some(crate::types::Ty::Integer),
        Some(64),
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::RealToInteger,
            operand,
        },
        context,
    )
}

/// A conversion's result with its target's vector layout, which a method on
/// it reads (`unsigned<8>(x).reverse_bits()` slices `self[self'low..]`).
fn push_converted(
    span: crate::diag::Span,
    target: crate::types::Ty,
    width: u32,
    kind: ProcessValueKind,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    // A struct keeps its fields too: `Pair(w)` of a `struct W(Pair)` is read
    // by field (#383), which a bare resize has no layout for.
    let layout = matches!(
        target,
        crate::types::Ty::Array {
            family: Some(_),
            ..
        } | crate::types::Ty::Named(..)
    )
    .then(|| process_aggregate_layout_for_type(&target, span, context))
    .flatten()
    .filter(|layout| layout.packed_width() == Some(width));
    let value = push_value(span, Some(target), Some(width), kind, context);
    if layout.is_some() {
        context.process_ir.value_layouts[value.0 as usize] = layout;
    }
    value
}

/// Whether `base` is a struct with an `index_assign` method (`IndexAssign`).
fn index_assign_contract(base: &ast::Expr, context: &LoweringContext<'_>) -> bool {
    let Some(ty @ crate::types::Ty::Named(definition, ..)) =
        context.typed.expr_type(ast::expr_span(base)).cloned()
    else {
        return false;
    };
    context.resolved.kind_of(definition) == Some(crate::resolve::DefKind::Struct)
        && process_impl_owner(&ty, context).is_some_and(|owner| {
            context
                .functions
                .get_associated_of(Some(owner), "index_assign")
                .is_some()
        })
}

/// `base[index]` through the struct's own `Index` impl for the index's type
/// (`Index<integer, _>`, `Index<Range, _>`), inlined with `base` as `self`.
fn custom_index_value(
    expression: &ast::Expr,
    base: &ast::Expr,
    index: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    if matches!(index, ast::Expr::PartialRange { .. }) {
        return None;
    }
    let ty @ crate::types::Ty::Named(definition, ..) =
        context.typed.expr_type(ast::expr_span(base)).cloned()?
    else {
        return None;
    };
    if context.resolved.kind_of(definition) != Some(crate::resolve::DefKind::Struct) {
        return None;
    }
    let owner = process_impl_owner(&ty, context)?;
    let input = context
        .typed
        .expr_type(ast::expr_span(index))
        .and_then(|ty| process_operator_input(ty, context))
        .or_else(|| {
            (!matches!(index, ast::Expr::Range { .. }))
                .then(|| context.functions.kernel_input("integer"))
                .flatten()
        })?;
    let selected = context
        .functions
        .select_binary_operator("[]", owner, Some(&input))?;
    let span = ast::expr_span(expression);
    let receiver = value_ref(base, process, context);
    // Integer literals fill the parameter's ABI width; ranges fill the
    // registered record through the common contextual value lowerer.
    let argument_type = if Some(&input) == context.functions.kernel_input("integer").as_ref() {
        Some(crate::types::Ty::Integer)
    } else {
        context.typed.expr_type(ast::expr_span(index)).cloned()
    };
    let argument = value_ref_with_type(index, process, context, argument_type.as_ref());
    let result = context.typed.expr_type(span).cloned();
    inline_selected_function(
        FunctionInstance::operator(selected),
        span,
        Some(receiver),
        &[argument],
        process,
        context,
        result.as_ref(),
    )
}

/// `float<32, 23>(1.5)`: a family's `From<Source>` impl, inlined with `Self`
/// standing for the format being built, so the body can read `Self'high`.
/// `None` when the family has no impl for the argument's type, and the
/// conversion is the kernel's raw resize.
fn lower_process_family_from(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let ast::Expr::Call {
        callee,
        type_args,
        qualifier: None,
        args,
        bang: false,
        span,
    } = expression
    else {
        return None;
    };
    let (ast::Expr::Index { base, index, .. }, [argument], true) =
        (callee.as_ref(), args.as_slice(), type_args.is_empty())
    else {
        return None;
    };
    let ast::Expr::Path(path) = base.as_ref() else {
        return None;
    };
    let definition = context.resolved.resolved(path.span)?;
    let family = definition;
    let first_value = context.process_ir.values.len();
    // The checker reads `family[range](x)` as a kernel conversion and records
    // no type for a literal argument, so the value says what it is.
    let checked = operand_type(argument, process, context);
    if let Some(value) = lower_process_wide_packed_resize(
        family,
        index,
        argument,
        checked.as_ref(),
        *span,
        process,
        context,
        return_type,
    ) {
        return Some(value);
    }
    let operand = value_ref_with_type(argument, process, context, checked.as_ref());
    let source_type = checked
        .or_else(|| process_value_type(operand, context))
        .or_else(|| {
            Some(if process_value_is_real(operand, context) {
                crate::types::Ty::Real
            } else {
                crate::types::Ty::Integer
            })
        })?;
    let Some(function) = context
        .functions
        .get_written_conversion(&ast::Type::Path(path.clone()), &source_type)
    else {
        truncate_process_values(context, first_value);
        return None;
    };
    // From an anonymous array's elements: an ordinary call, as in hardware.
    // A body of statements (a loop of element writes) is a call the CFG
    // expands, found by its two types as `named_conversion`'s is.
    if matches!(source_type, crate::types::Ty::Array { family: None, .. }) {
        let target_type = return_type
            .filter(|ty| !matches!(ty, crate::types::Ty::Error))
            .cloned()?;
        // The body builds the operand's own width (`unsigned<value'length>`);
        // a wider or narrower format resizes that, as `resize(unsigned(a), 8)`
        // does. Typed as the format, `unsigned<8>(a)` of a `Logic[4]` did
        // not lower.
        let natural = match (&target_type, process_value_type(operand, context)) {
            (
                crate::types::Ty::Array {
                    elem,
                    family: family @ Some(_),
                    len,
                    ..
                },
                Some(crate::types::Ty::Array {
                    len: operand_len, ..
                }),
            ) if operand_len > 0 && operand_len != *len => Some(crate::types::Ty::Array {
                elem: elem.clone(),
                family: *family,
                len: operand_len,
                low: 0,
            }),
            _ => None,
        };
        if let Some(natural) = natural {
            let converted = lower_logic_vector_call(
                function, definition, operand, *span, &natural, process, context,
            )?;
            let width = source_value_width(
                &ProcessValueKind::RawResize { operand: converted },
                Some(&target_type),
                process,
                context,
            )?;
            return Some(push_converted(
                *span,
                target_type,
                width,
                ProcessValueKind::RawResize { operand: converted },
                context,
            ));
        }
        return lower_logic_vector_call(
            function,
            definition,
            operand,
            *span,
            &target_type,
            process,
            context,
        );
    }
    inline_with_self_format(
        function,
        family,
        index,
        &[operand],
        *span,
        first_value,
        process,
        context,
        return_type,
        Some(definition),
    )
}

/// Whether a family is one of the integer words, by its lang role
/// (`packed_word`/`signed_word`): `Some(signed)`. Never by its name.
pub(super) fn integer_word_signedness(
    family: DefId,
    functions: &crate::ir::FunctionIndex<'_>,
) -> Option<bool> {
    match crate::types::numeric_rung(functions.resolved(), family)? {
        (1, signed) => Some(signed),
        _ => None,
    }
}

/// `signed<N>(x)` / `unsigned<N>(x)` for a packed `signed`/`unsigned` `x`
/// when either side is wider than the 64-bit kernel word: zero-extend (or
/// truncate) the word itself. A signed widening is left to std's body.
#[allow(clippy::too_many_arguments)]
fn lower_process_wide_packed_resize(
    family: DefId,
    index: &ast::Expr,
    argument: &ast::Expr,
    checked: Option<&crate::types::Ty>,
    span: crate::diag::Span,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    integer_word_signedness(family, context.functions)?;
    let Some(crate::types::Ty::Array {
        family: Some(source_family),
        len: source_len,
        ..
    }) = checked
    else {
        return None;
    };
    let source_signed = integer_word_signedness(*source_family, context.functions)?;
    let eval = |bound: &ast::Expr| {
        crate::ir::eval_const_fns(bound, context.parameters, context.functions, 0)
    };
    let (left, right) = match index {
        ast::Expr::Range { lo, hi, .. } => eval(lo).zip(eval(hi))?,
        width => (eval(width)?.checked_sub(1)?, 0),
    };
    let target_width = u32::try_from(left.abs_diff(right).checked_add(1)?).ok()?;
    let first_value = context.process_ir.values.len();
    let operand = value_ref_with_type(argument, process, context, checked);
    let source_width = context.process_ir.values[operand.0 as usize]
        .bit_width
        .filter(|width| *width > 0)
        .unwrap_or(*source_len);
    // A signed widening is std's `From<signed> for signed`: its element
    // writes fill the sign element by element, metavalues included, where
    // `(x ^ s) - s` is arithmetic and read every element `'X'`.
    if source_width == 0
        || target_width.max(source_width) <= 64
        || (source_signed && target_width > source_width)
    {
        truncate_process_values(context, first_value);
        return None;
    }
    let elem = match return_type {
        Some(crate::types::Ty::Array { elem, .. }) => elem.clone(),
        _ => Box::new(crate::types::Ty::Error),
    };
    let target_type = crate::types::Ty::Array {
        elem,
        family: Some(family),
        len: target_width,
        low: left.min(right),
    };
    Some(push_converted(
        span,
        target_type,
        target_width,
        ProcessValueKind::RawResize { operand },
        context,
    ))
}

/// A conversion from an anonymous array's elements, typed `target`: inlined
/// where its body allows, else a call the CFG expands.
fn lower_logic_vector_call(
    function: &ast::FnDecl,
    definition: crate::resolve::DefId,
    operand: ProcessValueId,
    span: crate::diag::Span,
    target: &crate::types::Ty,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    if let Some(value) = inline_process_function(
        function,
        span,
        None,
        &[operand],
        process,
        context,
        Some(target),
    ) {
        return Some(value);
    }
    let callee = push_value(
        span,
        None,
        None,
        ProcessValueKind::Definition(definition),
        context,
    );
    let kind = ProcessValueKind::Call {
        callee,
        type_arguments: Vec::new(),
        arguments: vec![operand],
        bang: false,
    };
    let width = source_value_width(&kind, Some(target), process, context);
    Some(push_value(span, Some(target.clone()), width, kind, context))
}

/// A family result uses its Self format; kernel-number helpers do not.
fn returns_self_format(
    function: &ast::FnDecl,
    format: ProcessValueId,
    context: &LoweringContext<'_>,
) -> bool {
    let packed = process_value_source_layout(format, context.process_ir)
        .is_some_and(|layout| matches!(layout.kind, LayoutKind::Packed { .. }));
    match &context.process_ir.values[format.0 as usize].ty {
        Some(crate::types::Ty::Array {
            family: Some(family),
            ..
        }) if packed => context.functions.returns_owner(function, *family),
        _ => false,
    }
}

/// Inline `function` with `Self` standing for the format `family[index]`, as
/// a `From` conversion to that format and an associated call on it
/// (`ufixed<6, 2>::resize(x)`) both need. Values pushed from `first_value`
/// on are dropped when the format or the inlining fails.
#[allow(clippy::too_many_arguments)]
fn inline_with_self_format(
    function: &ast::FnDecl,
    family: DefId,
    index: &ast::Expr,
    operands: &[ProcessValueId],
    span: crate::diag::Span,
    first_value: usize,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
    conversion: Option<crate::resolve::DefId>,
) -> Option<ProcessValueId> {
    let eval = |bound: &ast::Expr| {
        crate::ir::eval_const_fns(bound, context.parameters, context.functions, 0)
    };
    let Some((left, right)) = (match index {
        ast::Expr::Range { lo, hi, .. } => eval(lo).zip(eval(hi)),
        width => eval(width).map(|width| (width - 1, 0)),
    }) else {
        truncate_process_values(context, first_value);
        return None;
    };
    let Some(len) = u32::try_from(left.abs_diff(right) + 1).ok() else {
        truncate_process_values(context, first_value);
        return None;
    };
    let elem = match return_type {
        Some(crate::types::Ty::Array { elem, .. }) => elem.clone(),
        _ => Box::new(crate::types::Ty::Error),
    };
    let target_type = crate::types::Ty::Array {
        elem,
        family: Some(family),
        len,
        low: 0,
    };
    let Some(mut layout) = process_layout_for_type(&target_type, span, context) else {
        truncate_process_values(context, first_value);
        return None;
    };
    if let LayoutKind::Packed { width, range, .. } = &mut layout.kind {
        *width = len;
        *range = Some(crate::ir::LayoutRange { left, right });
    }
    // Only a result of the type itself is a word of the requested format;
    // an integer helper keeps its declared inspection type.
    let in_format = context.functions.returns_owner(function, family);
    let format = push_value(
        span,
        Some(target_type.clone()),
        Some(len),
        ProcessValueKind::Number(ProcessNumber::Integer(vec![0])),
        context,
    );
    context.process_ir.value_layouts[format.0 as usize] = Some(layout);
    context.self_formats.push(format);
    let result = inline_process_function(
        function,
        span,
        None,
        operands,
        process,
        context,
        if in_format {
            Some(&target_type)
        } else {
            return_type
        },
    );
    context.self_formats.pop();
    match (result, conversion) {
        (Some(result), _) if in_format => {
            // Source result types retain the explicit target range, rather
            // than a generic width-only layout or the source operand's range.
            // The native result/argument widths remain executable decisions.
            let shared = context
                .process_ir
                .calls
                .last()
                .filter(|call| call.value == result)
                .map(|call| context.process_ir.functions[call.function.0 as usize].result);
            let layout = context.process_ir.value_layouts[format.0 as usize]
                .as_ref()
                .unwrap()
                .clone();
            for value in std::iter::once(result).chain(shared) {
                if let ProcessValueKind::InlineCall { source, .. } =
                    &mut context.process_ir.values[value.0 as usize].kind
                {
                    source.result_layout = Some(layout.clone());
                }
            }
            Some(inherit_receiver_layout(result, format, context))
        }
        (Some(result), _) => Some(result),
        (None, Some(conversion)) if in_format => {
            let layout = context.process_ir.value_layouts[format.0 as usize].clone();
            // Keep evaluated arguments; discard only the failed value expansion.
            truncate_process_values(context, format.0 as usize);
            let callee = push_value(
                span,
                None,
                None,
                ProcessValueKind::Definition(conversion),
                context,
            );
            let result = push_value(
                span,
                Some(target_type),
                Some(len),
                ProcessValueKind::Call {
                    callee,
                    type_arguments: Vec::new(),
                    arguments: operands.to_vec(),
                    bang: false,
                },
                context,
            );
            context.process_ir.value_layouts[result.0 as usize] = layout;
            Some(result)
        }
        (None, _) => {
            truncate_process_values(context, first_value);
            None
        }
    }
}

/// `ufixed<6, 2>::resize(x, ..)`: an associated function called on an
/// applied type, inlined with `Self` standing for that type's format.
fn lower_process_qualified_call(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let ast::Expr::Call {
        callee,
        qualifier: Some(qualifier),
        args,
        bang: false,
        span,
        ..
    } = expression
    else {
        return None;
    };
    let ast::Type::Indexed {
        base,
        index: Some(index),
        ..
    } = qualifier.as_ref()
    else {
        return None;
    };
    let ast::Type::Path(path) = base.as_ref() else {
        return None;
    };
    let function = context.functions.get(callee)?;
    let family = context.resolved.resolved(path.span)?;
    let first_value = context.process_ir.values.len();
    let operands: Vec<ProcessValueId> = args
        .iter()
        .map(|argument| {
            let checked = operand_type(argument, process, context);
            value_ref_with_type(argument, process, context, checked.as_ref())
        })
        .collect();
    inline_with_self_format(
        function,
        family,
        index,
        &operands,
        *span,
        first_value,
        process,
        context,
        return_type,
        None,
    )
}

/// Lower zero-argument type construction to the type's retained recursive
/// default rather than leaving `T()`/`T::new()` as an executable call. The
/// resolver check distinguishes constructors from ordinary zero-argument
/// functions, whose bodies still go through constant folding or call inlining.
fn lower_process_default(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    target: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let ast::Expr::Call {
        callee,
        type_args,
        qualifier,
        args,
        bang: false,
        span,
    } = expression
    else {
        return None;
    };
    if !args.is_empty() {
        return None;
    }
    let function = context.functions.get(callee);
    let source = context.functions.constant_source();
    let declared = source.default_target(callee, type_args).or_else(|| {
        // Preserve the deprecated T::new() spelling only when no function owns it.
        if function.is_some() {
            return None;
        }
        let ast::Expr::Path(path) = callee.as_ref() else {
            return None;
        };
        if path.segments.last()?.text != "new" || !type_args.is_empty() {
            return None;
        }
        let prefix = path.segments[..path.segments.len().checked_sub(1)?].to_vec();
        let span = prefix.last()?.span;
        source.default_target(
            &ast::Expr::Path(ast::Path {
                segments: prefix,
                span,
            }),
            &[],
        )
    })?;
    let declared = qualifier.as_deref().cloned().unwrap_or(declared);
    if let Some(function) = function {
        let owner = context.functions.declarations().scalar_type_id(&declared)?;
        if !source.default_function(owner).ok()??.is_function(function) {
            return None;
        }
    }
    let target = target
        .cloned()
        .or_else(|| process_declared_type(&declared, context))?;
    if matches!(target, crate::types::Ty::Error) {
        return None;
    }
    if let Ok(value) = crate::ir::lower_helpers::eval_default_value(
        &declared,
        context.parameters,
        context.functions,
    ) {
        if let Some(value) = constants::materialize(&value, &target, None, *span, context) {
            return Some(value);
        }
    }
    if let Some(owner) = context.functions.declarations().scalar_type_id(&declared) {
        match source.default_function(owner) {
            Ok(Some(selected)) => {
                if let Some((function, implementation)) = selected.closed_body() {
                    let first = context.process_ir.values.len();
                    if let Some(value) = inline_selected_function(
                        FunctionInstance {
                            function,
                            implementation,
                        },
                        *span,
                        None,
                        &[],
                        process,
                        context,
                        Some(&target),
                    ) {
                        return Some(value);
                    }
                    truncate_process_values(context, first);
                    if let Some(value) =
                        constants::selected_call(function, implementation, &target, *span, context)
                    {
                        return Some(value);
                    }
                }
                return Some(constants::unsupported(*span, &target, context));
            }
            Err(_) => return Some(constants::unsupported(*span, &target, context)),
            Ok(None) => {}
        }
    }
    if matches!(
        target,
        crate::types::Ty::Array {
            len: 0,
            family: None,
            ..
        }
    ) {
        let empty = ProcessValueKind::Number(ProcessNumber::Integer(vec![0]));
        return Some(push_value(*span, Some(target), Some(64), empty, context));
    }
    let kind = ProcessValueKind::Default;
    let width = source_value_width(&kind, Some(&target), process, context);
    Some(push_value(*span, Some(target), width, kind, context))
}

/// Normalize a resolver-selected `extern "C"` value call into its explicit
/// scalar ABI. The source declaration supplies the linker-visible symbol and
/// parameter count; checked expression types retain aliases and constraints as
/// their kernel `integer`/`real` representation. Keeping this in Process IR
/// prevents native lowering from revisiting an extern AST declaration.
fn lower_process_foreign_call(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let ast::Expr::Call {
        callee,
        type_args,
        qualifier: None,
        args,
        bang: false,
        span,
    } = expression
    else {
        return None;
    };
    if !type_args.is_empty() || !matches!(callee.as_ref(), ast::Expr::Path(_)) {
        return None;
    }
    let function = context.functions.get(callee)?;
    if function.body.is_some() || function.params.iter().any(|parameter| parameter.is_self) {
        return None;
    }
    // A `core::intrinsics` function is a native operation, not a call.
    if let Some(intrinsic) = context.functions.intrinsic(function) {
        let real = crate::types::Ty::Real;
        let operands = args
            .iter()
            .map(|argument| value_ref_with_type(argument, process, context, Some(&real)))
            .collect::<Vec<_>>();
        let kind = match (intrinsic, operands.as_slice()) {
            (crate::ir::Intrinsic::Real(function), [operand]) => ProcessValueKind::Unary {
                operation: ProcessUnaryOp::Real(function),
                operand: *operand,
            },
            (crate::ir::Intrinsic::Pow, [left, right]) => ProcessValueKind::Binary {
                operation: ProcessBinaryOp::FloatPow,
                left: *left,
                right: *right,
            },
            // The f64 word's bits, unconverted, as a `natural`.
            (crate::ir::Intrinsic::ToBits, [operand]) => {
                let kind = ProcessValueKind::RawResize { operand: *operand };
                return Some(push_value(
                    *span,
                    Some(crate::types::Ty::Natural),
                    Some(64),
                    kind,
                    context,
                ));
            }
            _ => return None,
        };
        return Some(push_value(*span, Some(real), Some(64), kind, context));
    }
    let parameters = function
        .params
        .iter()
        .filter(|parameter| !parameter.is_self)
        .collect::<Vec<_>>();
    if parameters.len() != args.len() {
        return None;
    }

    if let Some(symbol) = context.functions.runtime_symbol(function) {
        let name = symbol.to_owned();
        let string = crate::types::Ty::Array {
            elem: Box::new(crate::types::Ty::Char),
            len: 0,
            family: None,
            low: 0,
        };
        // Each argument is a word: a `String` its handle.
        let arguments = args
            .iter()
            .zip(&parameters)
            .map(|(argument, parameter)| {
                let text = parameter.ty.as_ref().is_some_and(|ty| {
                    context.functions.type_head_id(ty) == context.resolved.lang("String")
                });
                let ty = text.then_some(&string);
                let value = value_ref_with_type(argument, process, context, ty);
                match text {
                    true => runtime_array_copy(value, ty, context),
                    false => value,
                }
            })
            .collect::<Vec<_>>();
        let ty = return_type
            .cloned()
            .or_else(|| process_declared_type(function.ret.as_ref()?, context))
            .or(Some(crate::types::Ty::Integer));
        let kind = ProcessValueKind::ForeignCall {
            name,
            float_arguments: vec![false; arguments.len()],
            integer_arguments: vec![false; arguments.len()],
            arguments,
            float_result: false,
            integer_result: true,
            void_result: function.ret.is_none(),
            c_arguments: Vec::new(),
            c_result: None,
            pointer_arguments: Vec::new(),
            aggregate_result: false,
            runtime: true,
        };
        let layout = ty
            .as_ref()
            .and_then(|ty| process_layout_for_type(ty, *span, context));
        let call = push_value(*span, ty, Some(64), kind, context);
        context.process_ir.value_layouts[call.0 as usize] = layout;
        return Some(call);
    }

    // Whether the declared type is the kernel builtin `name`, by resolution
    // through any aliases (`std::ffi::c_double`): a user type spelled like
    // the kernel is not it.
    let declares_kernel = |declared: Option<&ast::Type>, name: &str| {
        declared
            .and_then(|ty| context.functions.declarations().scalar_type_id(ty))
            .is_some_and(|id| context.resolved.builtin(name) == Some(id))
    };
    let abi_kind = |declared: Option<&ast::Type>, actual: Option<&crate::types::Ty>| {
        (
            declares_kernel(declared, "real") || matches!(actual, Some(crate::types::Ty::Real)),
            declares_kernel(declared, "integer")
                || matches!(actual, Some(crate::types::Ty::Integer)),
        )
    };
    let c_scalar = |ty: Option<&ast::Type>| {
        crate::ir::CScalar::of(ty?, context.resolved, |path| {
            context
                .functions
                .declarations()
                .alias_target(context.resolved.resolved(path.span)?)
        })
    };
    let c_arguments = parameters
        .iter()
        .map(|parameter| c_scalar(parameter.ty.as_ref()))
        .collect();
    let c_result = c_scalar(function.ret.as_ref());
    let mut arguments = Vec::with_capacity(args.len());
    let mut float_arguments = Vec::with_capacity(args.len());
    let mut integer_arguments = Vec::with_capacity(args.len());
    let mut pointer_arguments = Vec::with_capacity(args.len());
    for (argument, parameter) in args.iter().zip(parameters) {
        let actual = context.typed.expr_type(ast::expr_span(argument)).cloned();
        let (float, integer) = abi_kind(parameter.ty.as_ref(), actual.as_ref());
        // A struct, fixed array or wide packed value crosses by pointer
        // (checked by the types pass).
        pointer_arguments.push(
            actual
                .as_ref()
                .is_some_and(|ty| ty.is_c_aggregate() && !is_c_handle(ty, context.resolved)),
        );
        arguments.push(value_ref_with_type(
            argument,
            process,
            context,
            actual.as_ref(),
        ));
        float_arguments.push(float);
        integer_arguments.push(integer);
    }
    let declared_return = function.ret.as_ref();
    // The C function returns what it declares: an `integer` where a real is
    // wanted (`labs(v) + 0.5`) is promoted by value after the call.
    let promoted = matches!(return_type, Some(crate::types::Ty::Real))
        && declares_kernel(declared_return, "integer");
    let return_type = match promoted {
        true => Some(&crate::types::Ty::Integer),
        false => return_type,
    };
    let (float_result, integer_result) = abi_kind(declared_return, return_type);
    // A C function with no result is called for its effect and reads as a
    // 0 word, which the statement that called it drops.
    let void_result = declared_return.is_none();
    let ty = if void_result {
        Some(crate::types::Ty::Integer)
    } else {
        return_type
            .cloned()
            .or_else(|| declared_return.and_then(|ty| declared_process_type(ty, context.resolved)))
    };
    let aggregate_result = ty
        .as_ref()
        .is_some_and(|ty| ty.is_c_aggregate() && !is_c_handle(ty, context.resolved));
    let kind = ProcessValueKind::ForeignCall {
        name: function.name.text.clone(),
        arguments,
        float_arguments,
        integer_arguments,
        float_result,
        integer_result,
        void_result,
        c_arguments,
        c_result,
        pointer_arguments,
        aggregate_result,
        runtime: false,
    };
    // A struct result is the whole aggregate, laid out by its type.
    let layout = aggregate_result
        .then(|| process_layout_for_type(ty.as_ref()?, *span, context))
        .flatten();
    let width = match &layout {
        Some(layout) => layout.packed_width(),
        None => source_value_width(&kind, ty.as_ref(), process, context),
    };
    let call = push_value(*span, ty, width, kind, context);
    if layout.is_some() {
        context.process_ir.value_layouts[call.0 as usize] = layout;
    }
    Some(match promoted {
        true => promote_to_real(call, *span, context),
        false => call,
    })
}

/// Whether `ty` is `std::ffi::Handle`: an opaque C pointer, which crosses
/// `extern "C"` by value rather than by pointer as other structs do.
fn is_c_handle(ty: &crate::types::Ty, resolved: &Resolved) -> bool {
    matches!(ty, crate::types::Ty::Named(id, ..) if resolved.lang_of(*id) == Some("c_handle"))
}

/// Normalize deterministic randomization before it can become a generic
/// source call. Resolved same-named user functions remain ordinary calls;
/// these runtime primitives themselves intentionally have no declaration.
fn lower_process_host_call(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let ast::Expr::Call {
        callee,
        type_args,
        qualifier: None,
        args,
        span,
        ..
    } = expression
    else {
        return None;
    };
    if !type_args.is_empty() {
        return None;
    }
    let (operation, arity) = if builtin_callee_is(callee, "rand", context) {
        (ProcessHostValueOp::Random, 0)
    } else if builtin_callee_is(callee, "randint", context) {
        (ProcessHostValueOp::RandomRange, 2)
    } else if builtin_callee_is(callee, "uniform", context) {
        (ProcessHostValueOp::Uniform, 0)
    } else {
        return None;
    };
    if args.len() != arity {
        return None;
    }
    let arguments: Vec<_> = args
        .iter()
        .map(|argument| value_ref_with_type(argument, process, context, None))
        .collect();
    let ty = return_type.cloned().or(match operation {
        ProcessHostValueOp::Uniform => Some(crate::types::Ty::Real),
        ProcessHostValueOp::Random | ProcessHostValueOp::RandomRange => {
            Some(crate::types::Ty::Integer)
        }
        ProcessHostValueOp::ReadUtf8
        | ProcessHostValueOp::ReadArray
        | ProcessHostValueOp::ReadUtf8Fixed
        | ProcessHostValueOp::ReadBinary
        | ProcessHostValueOp::FileExists
        | ProcessHostValueOp::StringLength
        | ProcessHostValueOp::StringIndex
        | ProcessHostValueOp::StringEqualsUtf8
        | ProcessHostValueOp::StringEquals
        | ProcessHostValueOp::FramePush
        | ProcessHostValueOp::FramePop
        | ProcessHostValueOp::FrameRestore
        | ProcessHostValueOp::ArrayStore
        | ProcessHostValueOp::ArrayCopy
        | ProcessHostValueOp::ArraySlice
        | ProcessHostValueOp::ArrayWalk
        | ProcessHostValueOp::ArrayPush
        | ProcessHostValueOp::ArrayResize
        | ProcessHostValueOp::ReadSymbols
        | ProcessHostValueOp::ArrayFrom
        | ProcessHostValueOp::ArrayText
        | ProcessHostValueOp::StringFrom => return None,
    });
    // The runtime draws between unsigned bounds. A signed `integer` range
    // (`randint(-5, 5)`) crossed zero and drew from `[5, 2^64 - 5]` (#422):
    // flipping the sign bit maps signed order onto unsigned order, and is
    // `+ 2^63` modulo `2^64`, so the bounds go in flipped and the draw comes
    // back flipped.
    let signed = matches!(operation, ProcessHostValueOp::RandomRange)
        && matches!(ty, Some(crate::types::Ty::Integer));
    let sign_bit = |value: ProcessValueId, context: &mut LoweringContext<'_>| {
        let bit = push_value(
            *span,
            Some(crate::types::Ty::Integer),
            Some(64),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![1 << 63])),
            context,
        );
        push_value(
            *span,
            Some(crate::types::Ty::Integer),
            Some(64),
            ProcessValueKind::Binary {
                operation: ProcessBinaryOp::Xor,
                left: value,
                right: bit,
            },
            context,
        )
    };
    let arguments = if signed {
        arguments
            .into_iter()
            .map(|argument| sign_bit(argument, context))
            .collect()
    } else {
        arguments
    };
    let kind = ProcessValueKind::HostCall {
        operation,
        arguments,
    };
    let width = source_value_width(&kind, ty.as_ref(), process, context);
    let drawn = push_value(*span, ty, width, kind, context);
    Some(if signed {
        sign_bit(drawn, context)
    } else {
        drawn
    })
}

fn process_type_is_string(ty: Option<&crate::types::Ty>) -> bool {
    matches!(
        ty,
        Some(crate::types::Ty::Array {
            elem,
            family: None,
            ..
        }) if matches!(elem.as_ref(), crate::types::Ty::Char)
    )
}

/// Normalize filesystem calls while the source literal and design base
/// directory are still available. The Process value carries an absolute path;
/// the fixed runtime owns file access, UTF-8 decoding, and string lifetime.
fn lower_process_file_call(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let ast::Expr::Call {
        callee,
        type_args,
        qualifier: None,
        args,
        span,
        ..
    } = expression
    else {
        return None;
    };
    let [argument] = args.as_slice() else {
        return None;
    };
    // Inside an expression (`total + read<integer>(path)`) there is no
    // contextual type; the requested one is the result's.
    let requested = match type_args.as_slice() {
        [ast::GenericArg::PositionalType(requested)] => process_declared_type(requested, context),
        _ => None,
    };
    let return_type = return_type.or(requested.as_ref());
    let direct_string = matches!(type_args.as_slice(),
        [ast::GenericArg::PositionalType(ast::Type::Path(requested))]
            if context.resolved.resolved(requested.span).is_some()
                && context.resolved.resolved(requested.span) == context.resolved.lang("String"));
    let operation = if builtin_callee_is(callee, "read", context) {
        if process_type_is_string(return_type) || return_type.is_none() && direct_string {
            match return_type {
                Some(crate::types::Ty::Array { len, .. }) if *len != 0 => {
                    ProcessHostValueOp::ReadUtf8Fixed
                }
                _ => ProcessHostValueOp::ReadUtf8,
            }
        } else if runtime_array_element(return_type)
            .is_some_and(|element| runtime_symbols(element, *span, context).is_some())
        {
            ProcessHostValueOp::ReadSymbols
        } else if runtime_array_element(return_type).is_some() {
            ProcessHostValueOp::ReadArray
        } else if return_type.is_some() {
            ProcessHostValueOp::ReadBinary
        } else {
            return None;
        }
    } else if builtin_callee_is(callee, "exists", context) && type_args.is_empty() {
        ProcessHostValueOp::FileExists
    } else {
        return None;
    };
    let path = match argument {
        ast::Expr::StrLit {
            text: path,
            span: path_span,
        } => {
            let path = context
                .design
                .base_dir
                .join(path)
                .to_string_lossy()
                .into_owned();
            let path_type = crate::types::Ty::Array {
                elem: Box::new(crate::types::Ty::Char),
                family: None,
                len: u32::try_from(path.chars().count()).ok()?,
                low: 0,
            };
            let path_kind = ProcessValueKind::String(path);
            let path_width = source_value_width(&path_kind, Some(&path_type), process, context);
            push_value(*path_span, Some(path_type), path_width, path_kind, context)
        }
        // Computed when the test runs; the backend resolves it against the
        // source directory as the literal above is.
        _ => value_ref(argument, process, context),
    };
    let mut arguments = vec![path];
    if operation == ProcessHostValueOp::ReadSymbols {
        let symbols = runtime_symbols(runtime_array_element(return_type)?, *span, context)?;
        let alphabet = symbols
            .iter()
            .map(|(symbol, _)| *symbol)
            .collect::<String>();
        let ty = crate::types::Ty::Array {
            elem: Box::new(crate::types::Ty::Char),
            family: None,
            len: u32::try_from(symbols.len()).ok()?,
            low: 0,
        };
        let kind = ProcessValueKind::String(alphabet);
        let width = source_value_width(&kind, Some(&ty), process, context);
        arguments.push(push_value(*span, Some(ty), width, kind, context));
        for (_, code) in symbols {
            let ty = Some(crate::types::Ty::Integer);
            let kind = ProcessValueKind::Number(ProcessNumber::Integer(vec![code]));
            arguments.push(push_value(*span, ty, Some(64), kind, context));
        }
    }
    let number = |value: u64, context: &mut LoweringContext<'_>| {
        let kind = ProcessValueKind::Number(ProcessNumber::Integer(vec![value]));
        push_value(
            *span,
            Some(crate::types::Ty::Integer),
            Some(64),
            kind,
            context,
        )
    };
    // An array of vectors or structs keeps each element in a field: the
    // file's bits are its elements' bits, side by side, and the runtime puts
    // them where `file_segments` says.
    let segments = |layout: &SourceLayout, context: &LoweringContext<'_>| {
        let holds = crate::ir::storage::codes_held(&context.design.logic_encodings);
        crate::ir::storage::file_segments(layout, &holds)
    };
    if operation == ProcessHostValueOp::ReadArray {
        // One element consumes ceil(width / 8) bytes, as a fixed read does:
        // an array of vectors its elements' bits, not its fields'.
        let element = runtime_array_element(return_type)?;
        let layout = process_layout_for_type(element, *span, context)?;
        let width = layout.spread().packed_width()?;
        if width == 0 {
            return None;
        }
        arguments.push(number(u64::from(width.div_ceil(8)), context));
        if let Some(segments) = segments(&layout, context) {
            let words = layout.packed_width()?.div_ceil(64);
            arguments.push(number(u64::from(words), context));
            for value in segments {
                arguments.push(number(u64::from(value), context));
            }
        }
    }
    if operation == ProcessHostValueOp::ReadBinary {
        let layout = return_type.and_then(|ty| process_layout_for_type(ty, *span, context));
        if let Some(segments) = layout.and_then(|layout| segments(&layout, context)) {
            for value in segments {
                arguments.push(number(u64::from(value), context));
            }
        }
    }
    let kind = ProcessValueKind::HostCall {
        operation,
        arguments,
    };
    let ty = return_type.cloned().or_else(|| match operation {
        ProcessHostValueOp::ReadUtf8 => Some(crate::types::Ty::Array {
            elem: Box::new(crate::types::Ty::Char),
            family: None,
            len: 0,
            low: 0,
        }),
        ProcessHostValueOp::FileExists => bool_type(context.resolved),
        _ => None,
    });
    let width = source_value_width(&kind, ty.as_ref(), process, context);
    Some(push_value(*span, ty, width, kind, context))
}

/// A character enum's symbols with their codes, in the order of the numbers the
/// source gives them, in which a message lists them.
fn runtime_symbols(
    element: &crate::types::Ty,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
) -> Option<Vec<(char, u64)>> {
    let layout = process_layout_for_type(element, span, context)?;
    let name = symbol_enum(&layout, context)?;
    let mut symbols = context
        .design
        .enum_syms
        .get(&name)?
        .iter()
        .map(|(discriminant, symbol)| Some((symbol.chars().nth(1)?, *discriminant)))
        .collect::<Option<Vec<_>>>()?;
    // Negative numbers are the high half of `u64`.
    symbols.sort_by_key(|(_, code)| context.design.enum_number(&name, *code) as i64);
    Some(symbols)
}

/// A write through a runtime index into an array of design signals (a
/// child's array port, an instance array): the staged write has a form only
/// at a constant element, so it is an `if` chain over the array's labels,
/// each branch writing one element (#309, #310, #312). `None` for any other
/// target, and for one signal (`word[i]` of a packed `word`), which a write
/// through a runtime index selects in as it is.
fn dynamic_signal_write(
    target: &ast::Expr,
    value: &ast::Expr,
    span: crate::diag::Span,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<Stmt> {
    // The first runtime index from the root: the array it selects in.
    fn first_dynamic(expression: &ast::Expr) -> Option<(&ast::Expr, &ast::Expr)> {
        match expression {
            ast::Expr::Field { base, .. } => first_dynamic(base),
            ast::Expr::Index { base, index, .. } => first_dynamic(base).or_else(|| {
                (literal_arithmetic(index).is_none()
                    && !matches!(
                        index.as_ref(),
                        ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
                    ))
                .then_some((base.as_ref(), index.as_ref()))
            }),
            _ => None,
        }
    }
    let (base, index) = first_dynamic(target)?;
    if signal_reference(base, process, context)?.len() < 2 {
        return None;
    }
    let path = format!(
        "{}.{}",
        context.root_path,
        crate::syntax::pretty::expr_string(base)
    );
    let range = context.design.source_layouts.get(&path)?.index_range()?;
    let labels = layout_labels(range)?;
    crate::ir::lower_helpers::label_chain(target, value, index, &labels, span)
}

/// An instance array's layout with each instance as the struct of its
/// ports: the design records the instance itself as opaque, which has no
/// width to select an element by (#309, #312). The ports are the first
/// slot's, in signal order, with their own recorded layouts.
fn instance_array_layout(
    path: &str,
    layout: crate::ir::SourceLayout,
    design: &Design,
) -> crate::ir::SourceLayout {
    let LayoutKind::Array {
        range: Some(range),
        element,
    } = &layout.kind
    else {
        return layout;
    };
    // An array of instance arrays (`[[Cell; 2]; 2]`): its elements are
    // laid out as the first one's slots are.
    if let LayoutKind::Array { .. } = &element.kind {
        let inner = format!("{path}[{}]", range.left);
        let element = instance_array_layout(&inner, (**element).clone(), design);
        return crate::ir::SourceLayout {
            span: layout.span,
            kind: LayoutKind::Array {
                range: Some(*range),
                element: Box::new(element),
            },
        };
    }
    let LayoutKind::Opaque { name, .. } = &element.kind else {
        return layout;
    };
    let slot = format!("{path}[{}].", range.left);
    let mut fields: Vec<crate::ir::LayoutField> = Vec::new();
    for signal in &design.signals {
        let Some(rest) = signal.path.strip_prefix(&slot) else {
            continue;
        };
        let port = rest.split(['.', '[']).next().unwrap_or(rest).to_string();
        if fields.iter().any(|field| field.name == port) {
            continue;
        }
        let Some(port_layout) = design.source_layouts.get(&format!("{slot}{port}")) else {
            return layout;
        };
        fields.push(crate::ir::LayoutField {
            name: port,
            direction: None,
            layout: port_layout.clone(),
        });
    }
    if fields.is_empty() {
        return layout;
    }
    crate::ir::SourceLayout {
        span: layout.span,
        kind: LayoutKind::Array {
            range: Some(*range),
            element: Box::new(crate::ir::SourceLayout {
                span: element.span,
                kind: LayoutKind::Struct {
                    name: name.clone(),
                    view: None,
                    owner: None,
                    fields,
                    overlay: false,
                },
            }),
        },
    }
}

/// The runtime array element read (`StringIndex`) a place is rooted in, and
/// the projection over it when the place is part of the element.
fn runtime_element_place(
    target: ProcessValueId,
    context: &LoweringContext<'_>,
) -> Option<(ProcessValueId, Option<ProcessValueId>)> {
    let mut current = target;
    loop {
        match &context.process_ir.values[current.0 as usize].kind {
            ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::StringIndex,
                ..
            } => return Some((current, (current != target).then_some(target))),
            ProcessValueKind::Field { base, .. }
            | ProcessValueKind::Index { base, .. }
            | ProcessValueKind::PackedSlice { base, .. } => current = *base,
            _ => return None,
        }
    }
}

/// `place` with its root `from` replaced by `to`.
fn rebase_place(
    place: ProcessValueId,
    from: ProcessValueId,
    to: ProcessValueId,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    if place == from {
        return to;
    }
    let mut node = context.process_ir.values[place.0 as usize].clone();
    match &mut node.kind {
        ProcessValueKind::Field { base, .. }
        | ProcessValueKind::Index { base, .. }
        | ProcessValueKind::PackedSlice { base, .. } => {
            *base = rebase_place(*base, from, to, context);
        }
        _ => unreachable!("runtime_element_place walks only projections"),
    }
    push_value(node.span, node.ty, node.bit_width, node.kind, context)
}

/// Whether `ty` is, or is an array of, a vector whose width a parameter
/// of its entity gives (`[unsigned<W>; 2]` in `impl<W: integer> ..`): the
/// checked type leaves it open, and the place it is stored in has it.
fn holds_open_vector(ty: &crate::types::Ty) -> bool {
    match ty {
        crate::types::Ty::Array {
            len: 0,
            family: Some(_),
            ..
        } => true,
        crate::types::Ty::Array { elem, .. } => holds_open_vector(elem),
        _ => false,
    }
}

/// The fixed shape of a nonempty literal given to an unconstrained array.
fn literal_type(value: &ast::Expr, ty: Option<&crate::types::Ty>) -> Option<crate::types::Ty> {
    let crate::types::Ty::Array {
        elem,
        len: 0,
        family: None,
        low,
    } = ty?
    else {
        return None;
    };
    let len = match value {
        ast::Expr::Array { elems, .. } => elems.len(),
        ast::Expr::StrLit { text, .. } if matches!(elem.as_ref(), crate::types::Ty::Char) => {
            text.chars().count()
        }
        _ => return None,
    };
    if len == 0 {
        return None;
    }
    Some(crate::types::Ty::Array {
        elem: elem.clone(),
        len: u32::try_from(len).ok()?,
        family: None,
        low: *low,
    })
}

/// `value` as the initializer of a runtime array of type `ty`: a literal is
/// built in a local at its own length, then copied into the runtime array.
fn runtime_initializer(
    value: &ast::Expr,
    ty: Option<&crate::types::Ty>,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
    block: ProcessBlockId,
) -> ProcessValueId {
    let literal = literal_type(value, ty);
    let mut lowered = value_ref_with_type(value, process, context, literal.as_ref().or(ty));
    if literal.is_some() {
        lowered = cfg_calls::frame_copy(lowered, process, context, block);
    }
    runtime_array_copy(lowered, ty, context)
}

/// `value` assigned to a runtime array of type `ty`: its own copy, unless it
/// is fresh from a read or a copy already.
/// An element read untyped from a `Vec<String>` store (`self.keys[at]` in a
/// generic body): a runtime string, though nothing typed it. Typed here.
fn string_store_element(
    value: ProcessValueId,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> bool {
    let runtime = crate::types::Ty::Array {
        elem: Box::new(crate::types::Ty::Char),
        len: 0,
        family: None,
        low: 0,
    };
    if process_value_type(value, context).is_some() {
        return false;
    }
    let element = match &context.process_ir.values[value.0 as usize].kind {
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::StringIndex,
            arguments,
        } => arguments
            .first()
            .and_then(|store| store_element_type(*store, process, context)),
        _ => None,
    };
    if element != Some(runtime.clone()) {
        return false;
    }
    context.process_ir.values[value.0 as usize].ty = Some(runtime);
    true
}

fn runtime_array_copy(
    value: ProcessValueId,
    ty: Option<&crate::types::Ty>,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    // A fixed string assigned to a runtime one (`names.push("de")`) becomes
    // a runtime string of its text.
    let runtime_string = matches!(
        ty,
        Some(crate::types::Ty::Array { elem, len: 0, family: None, .. })
            if matches!(elem.as_ref(), crate::types::Ty::Char)
    );
    // `let s: String = if c { "pos" } else { "neg" };`: each arm becomes a
    // runtime string, and the selection picks a handle. Selecting the fixed
    // texts first was as wide as the text, not a handle, and did not lower.
    if runtime_string || runtime_array_element(ty).is_some() {
        // An inlined call retains its source identity on the inspection node,
        // but the selected arms hold the values that need runtime handles.
        let mut selected = value;
        while let ProcessValueKind::InlineCall { operand, .. } =
            &context.process_ir.values[selected.0 as usize].kind
        {
            selected = *operand;
        }
        if let ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        } = context.process_ir.values[selected.0 as usize].kind.clone()
        {
            let then_value = runtime_array_copy(then_value, ty, context);
            let else_value = runtime_array_copy(else_value, ty, context);
            let handles = [then_value, else_value]
                .iter()
                .all(|arm| context.process_ir.values[arm.0 as usize].bit_width == Some(64));
            if handles {
                let span = context.process_ir.values[value.0 as usize].span;
                let select = push_value(
                    span,
                    ty.cloned(),
                    Some(64),
                    ProcessValueKind::Select {
                        condition,
                        then_value,
                        else_value,
                    },
                    context,
                );
                context.process_ir.value_layouts[select.0 as usize] =
                    ty.and_then(|ty| process_layout_for_type(ty, span, context));
                return select;
            }
        }
        // A value `match`: each arm, as each branch of an `if` (#900).
        if let ProcessValueKind::Match { scrutinee, arms } =
            context.process_ir.values[selected.0 as usize].kind.clone()
        {
            let arms: Vec<ProcessValueMatchArm> = arms
                .into_iter()
                .map(|arm| ProcessValueMatchArm {
                    value: runtime_array_copy(arm.value, ty, context),
                    ..arm
                })
                .collect();
            if arms
                .iter()
                .all(|arm| context.process_ir.values[arm.value.0 as usize].bit_width == Some(64))
            {
                let span = context.process_ir.values[value.0 as usize].span;
                let matched = push_value(
                    span,
                    ty.cloned(),
                    Some(64),
                    ProcessValueKind::Match { scrutinee, arms },
                    context,
                );
                context.process_ir.value_layouts[matched.0 as usize] =
                    ty.and_then(|ty| process_layout_for_type(ty, span, context));
                return matched;
            }
        }
    }
    // A call returning a fixed string through a `string` result (`echo(
    // "hello")` of `fn echo(s: string) -> string`) carries that `Char[5]`:
    // typed as the unsized result, it was stored as a runtime handle it is
    // not, and did not lower (#737).
    if runtime_string {
        let mut inner = value;
        while let ProcessValueKind::InlineCall { operand, .. } =
            &context.process_ir.values[inner.0 as usize].kind
        {
            inner = *operand;
        }
        let fixed = match &context.process_ir.values[inner.0 as usize].kind {
            ProcessValueKind::String(text) if !text.is_empty() => {
                u32::try_from(text.chars().count()).ok()
            }
            _ => match process_value_type(inner, context) {
                Some(crate::types::Ty::Array {
                    elem,
                    len,
                    family: None,
                    ..
                }) if len > 0 && matches!(elem.as_ref(), crate::types::Ty::Char) => Some(len),
                _ => None,
            },
        };
        // A result shaped by what its body returned (`return s` of a
        // `Char[5]` argument: `adopt_returned_layout`) is that fixed string,
        // though typed as the unsized `string` result (#737).
        let fixed =
            fixed.or_else(
                || match process_value_source_layout(inner, context.process_ir) {
                    Some(SourceLayout {
                        kind:
                            LayoutKind::Array {
                                range: Some(range),
                                element,
                            },
                        ..
                    }) if matches!(
                        element.kind,
                        LayoutKind::Scalar {
                            domain: crate::ir::ScalarDomain::Character,
                            ..
                        }
                    ) =>
                    {
                        u32::try_from(range.len()?).ok()
                    }
                    _ => None,
                },
            );
        if let (true, Some(len)) = (inner != value || fixed.is_some(), fixed) {
            let fixed = crate::types::Ty::Array {
                elem: Box::new(crate::types::Ty::Char),
                len,
                family: None,
                low: 0,
            };
            // Its layout too: one taken from a runtime target (a `String`
            // field) is the handle's, not this text's.
            if context.process_ir.value_layouts[value.0 as usize]
                .as_ref()
                .is_some_and(|layout| layout.index_range().is_none())
            {
                let span = context.process_ir.values[value.0 as usize].span;
                context.process_ir.value_layouts[value.0 as usize] =
                    process_layout_for_type(&fixed, span, context);
            }
            context.process_ir.values[value.0 as usize].ty = Some(fixed);
        }
    }
    // `""` into a `String`: the empty string, handle zero, from a call that
    // returns it too (`String::from("")`).
    let mut returned = value;
    while let ProcessValueKind::InlineCall { operand, .. } =
        &context.process_ir.values[returned.0 as usize].kind
    {
        returned = *operand;
    }
    if runtime_string
        && matches!(
            &context.process_ir.values[returned.0 as usize].kind,
            ProcessValueKind::String(text) if text.is_empty()
        )
    {
        let span = context.process_ir.values[value.0 as usize].span;
        return push_value(
            span,
            ty.cloned(),
            Some(64),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![0])),
            context,
        );
    }
    if runtime_string
        && (matches!(
            process_value_type(value, context),
            Some(crate::types::Ty::Array { elem, len, family: None, .. })
                if len > 0 && matches!(elem.as_ref(), crate::types::Ty::Char)
        ) || matches!(
            &context.process_ir.values[value.0 as usize].kind,
            ProcessValueKind::String(text) if !text.is_empty()
        ))
    {
        let span = context.process_ir.values[value.0 as usize].span;
        return push_value(
            span,
            ty.cloned(),
            Some(64),
            ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::StringFrom,
                arguments: vec![value],
            },
            context,
        );
    }
    let Some(element) = runtime_array_element(ty).cloned() else {
        return value;
    };
    // A call returning a fixed array through an unsized `T[]` result
    // (`u.into()` of `-> Logic[]`, whose body returns a `Logic[8]`) carries
    // that array: typed as the unsized result, its bits were taken for a
    // runtime handle ("invalid runtime string handle", #542).
    if !runtime_string
        && matches!(
            process_value_type(value, context),
            Some(crate::types::Ty::Array { len: 0, .. }) | None
        )
    {
        let mut inner = value;
        while let ProcessValueKind::InlineCall { operand, .. } =
            &context.process_ir.values[inner.0 as usize].kind
        {
            inner = *operand;
        }
        let returned = match process_value_type(inner, context) {
            Some(crate::types::Ty::Array {
                len, family: None, ..
            }) if len > 0 => Some(len),
            _ => match process_value_source_layout(inner, context.process_ir) {
                Some(SourceLayout {
                    kind:
                        LayoutKind::Array {
                            range: Some(range), ..
                        }
                        | LayoutKind::Packed {
                            range: Some(range), ..
                        },
                    ..
                }) => range.len().and_then(|len| u32::try_from(len).ok()),
                _ => None,
            },
        };
        // A runtime handle has no fixed range in its type or layout.
        if let Some(len) = returned {
            context.process_ir.values[value.0 as usize].ty = Some(crate::types::Ty::Array {
                elem: Box::new(element.clone()),
                len,
                family: None,
                low: 0,
            });
        }
    }
    // A fixed array (`[1, 2]`, an `integer[4]` local) becomes a new runtime
    // array of its elements.
    let span = context.process_ir.values[value.0 as usize].span;
    let fixed_len = match process_value_type(value, context) {
        Some(crate::types::Ty::Array {
            len, family: None, ..
        }) if len > 0 => Some(len),
        _ => match &context.process_ir.values[value.0 as usize].kind {
            ProcessValueKind::Array(elements) if !elements.is_empty() => {
                u32::try_from(elements.len()).ok()
            }
            _ => None,
        },
    };
    if let Some(len) = fixed_len {
        let elem_layout = process_layout_for_type(&element, span, context);
        let packed_width = elem_layout
            .as_ref()
            .and_then(|layout| layout.packed_width())
            .filter(|_| runtime_symbols(&element, span, context).is_none());
        let handle_width = packed_width
            .is_none()
            .then(|| runtime_handle_width(elem_layout.as_ref()))
            .flatten();
        if let Some(width) = packed_width.or(handle_width) {
            let source = if handle_width.is_some() {
                if let ProcessValueKind::Array(elements) =
                    context.process_ir.values[value.0 as usize].kind.clone()
                {
                    let converted = elements
                        .into_iter()
                        .map(|elem_val| runtime_array_copy(elem_val, Some(&element), context))
                        .collect::<Vec<_>>();
                    let fixed_ty = crate::types::Ty::Array {
                        elem: Box::new(element.clone()),
                        len,
                        family: None,
                        low: 0,
                    };
                    let array_id = push_value(
                        span,
                        Some(fixed_ty.clone()),
                        len.checked_mul(width),
                        ProcessValueKind::Array(converted),
                        context,
                    );
                    context.process_ir.value_layouts[array_id.0 as usize] =
                        process_layout_for_type(&fixed_ty, span, context);
                    array_id
                } else {
                    value
                }
            } else {
                spread_packed_array(value, &element, len, context)
            };
            let number = |n: u64, context: &mut LoweringContext<'_>| {
                push_value(
                    span,
                    Some(crate::types::Ty::Integer),
                    Some(64),
                    ProcessValueKind::Number(ProcessNumber::Integer(vec![n])),
                    context,
                )
            };
            let count = number(u64::from(len), context);
            let element_width = number(u64::from(width), context);
            let made = push_value(
                span,
                ty.cloned(),
                Some(64),
                ProcessValueKind::HostCall {
                    operation: ProcessHostValueOp::ArrayFrom,
                    arguments: vec![source, count, element_width],
                },
                context,
            );
            // Its arrays are copies already.
            let stored = if handle_width.is_some() || elements::unshared(source, context) {
                made
            } else {
                elements::owned(made, &element, context)
            };
            return stored;
        }
    }
    // A slice of arrays, or of what holds them, still shares those.
    let shares =
        process_layout_for_type(&element, span, context).is_some_and(|it| holds_stores(&it));
    let mut fresh = value;
    while let ProcessValueKind::InlineCall { operand, .. } =
        context.process_ir.values[fresh.0 as usize].kind
    {
        fresh = operand;
    }
    let sliced = matches!(
        context.process_ir.values[fresh.0 as usize].kind,
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::ArraySlice,
            ..
        }
    );
    if matches!(
        context.process_ir.values[fresh.0 as usize].kind,
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::ReadArray
                | ProcessHostValueOp::ReadSymbols
                | ProcessHostValueOp::ArrayCopy
                | ProcessHostValueOp::ArraySlice
                | ProcessHostValueOp::ArrayWalk
                | ProcessHostValueOp::ArrayFrom,
            ..
        }
    ) && !(shares && sliced)
    {
        return value;
    }
    // `[]`: the empty array, handle zero.
    if matches!(
        &context.process_ir.values[fresh.0 as usize].kind,
        ProcessValueKind::Array(elements) if elements.is_empty()
    ) {
        let span = context.process_ir.values[value.0 as usize].span;
        return push_value(
            span,
            ty.cloned(),
            Some(64),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![0])),
            context,
        );
    }
    // Arrays nested in it are copied too: `integer[][]` is one level deep.
    let mut levels = 0u64;
    let mut inner = runtime_array_element(ty);
    while let Some(element) = inner.and_then(|element| runtime_array_element(Some(element))) {
        levels += 1;
        inner = Some(element);
    }
    let depth = push_value(
        span,
        Some(crate::types::Ty::Integer),
        Some(64),
        ProcessValueKind::Number(ProcessNumber::Integer(vec![levels])),
        context,
    );
    let copy = push_value(
        span,
        ty.cloned(),
        Some(64),
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::ArrayCopy,
            arguments: vec![value, depth],
        },
        context,
    );
    elements::owned(copy, &element, context)
}

/// A packed array as the runtime takes a fixed one, with its first element
/// lowest; any other value as it is.
fn spread_packed_array(
    value: ProcessValueId,
    element: &crate::types::Ty,
    len: u32,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let fixed = crate::types::Ty::Array {
        elem: Box::new(element.clone()),
        len,
        family: None,
        low: 0,
    };
    let span = context.process_ir.values[value.0 as usize].span;
    if !process_value_source_layout(value, context.process_ir)
        .is_some_and(|layout| matches!(layout.kind, LayoutKind::Packed { .. }))
    {
        return value;
    }
    let Some(mut elements) = process_array_elements(value, &fixed, span, context) else {
        return value;
    };
    let width = context.process_ir.values[value.0 as usize].bit_width;
    let composite = process_value_source_layout(value, context.process_ir)
        .is_some_and(|layout| layout.composite_element().is_some());
    if composite {
        // An array of vectors or structs keeps each element in a wider
        // field: the runtime array takes their values side by side.
        let width = (elements.iter()).try_fold(0u32, |total, element| {
            total.checked_add(context.process_ir.values[element.0 as usize].bit_width?)
        });
        let id = push_value(
            span,
            None,
            width,
            ProcessValueKind::Array(elements),
            context,
        );
        // Laid out so, and not as its type would keep it.
        context.process_ir.value_layouts[id.0 as usize] =
            process_layout_for_type(&fixed, span, context).map(|layout| layout.spread());
        context.process_ir.values[id.0 as usize].ty = Some(fixed);
        return id;
    }
    elements.reverse();
    push_value(
        span,
        Some(fixed),
        width,
        ProcessValueKind::Concat(elements),
        context,
    )
}

/// The element of std's nominal Vec, identified by its registered role.
fn runtime_vec_element<'t>(
    ty: &'t crate::types::Ty,
    resolved: &Resolved,
) -> Option<&'t crate::types::Ty> {
    use crate::types::{Ty, TypeArgument};
    let Ty::Named(owner, Some(arguments)) = ty else {
        return None;
    };
    if resolved.lang("vec") != Some(*owner) {
        return None;
    }
    let [(_, TypeArgument::Type(element))] = arguments.as_ref() else {
        return None;
    };
    Some(element)
}

fn runtime_array_of(element: &crate::types::Ty) -> crate::types::Ty {
    crate::types::Ty::Array {
        elem: Box::new(element.clone()),
        len: 0,
        family: None,
        low: 0,
    }
}

/// Bridge the checked collection identities to existing Process storage types.
fn process_collection_type(ty: &crate::types::Ty, resolved: &Resolved) -> crate::types::Ty {
    use crate::types::Ty;
    if let Some(element) = runtime_vec_element(ty, resolved) {
        return runtime_array_of(&process_collection_type(element, resolved));
    }
    match ty {
        Ty::Named(owner, _) if resolved.lang("String") == Some(*owner) => {
            runtime_array_of(&Ty::Char)
        }
        Ty::Array {
            elem,
            len,
            family: None,
            low,
        } => Ty::Array {
            elem: Box::new(process_collection_type(elem, resolved)),
            len: *len,
            family: None,
            low: *low,
        },
        _ => ty.clone(),
    }
}

/// The element type of a runtime-sized array request, not string text.
fn runtime_array_element(ty: Option<&crate::types::Ty>) -> Option<&crate::types::Ty> {
    match ty? {
        crate::types::Ty::Array {
            elem,
            len: 0,
            family: None,
            ..
        } if !matches!(elem.as_ref(), crate::types::Ty::Char) => Some(elem),
        _ => None,
    }
}

/// A runtime-owned string or array is held as a 64-bit handle: an
/// unconstrained array of characters, or of packed elements up to 64 bits.
fn runtime_handle_width(layout: Option<&SourceLayout>) -> Option<u32> {
    let Some(LayoutKind::Array {
        range: None,
        element,
    }) = layout.map(|layout| &layout.kind)
    else {
        return None;
    };
    let character = matches!(
        element.kind,
        LayoutKind::Scalar {
            domain: crate::ir::ScalarDomain::Character,
            ..
        }
    );
    // An element that is a runtime array itself (`integer[][]`) is a handle.
    (character
        || element.packed_width().is_some_and(|width| width > 0)
        || runtime_handle_width(Some(element)).is_some())
    .then_some(64)
}

/// Whether `base` is a fixed array of runtime handles, `[String; 2]`, so
/// that its element at `index` is one (#871). A slice of it is an array.
fn holds_handles(
    base: ProcessValueId,
    index: ProcessValueId,
    context: &LoweringContext<'_>,
) -> bool {
    let slice = matches!(
        (context.process_ir.values.get(index.0 as usize)).map(|index| &index.kind),
        Some(ProcessValueKind::Range { .. })
    );
    !slice
        && context
            .process_ir
            .value_layouts
            .get(base.0 as usize)
            .and_then(Option::as_ref)
            .is_some_and(|layout| {
                matches!(&layout.kind, LayoutKind::Array { range: Some(_), element }
                if matches!(element.kind, LayoutKind::Array { range: None, .. }))
            })
}

fn process_value_is_runtime_string(
    id: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> bool {
    let Some(value) = context.process_ir.values.get(id.0 as usize) else {
        return false;
    };
    match &value.kind {
        ProcessValueKind::InlineCall { operand, .. } => {
            process_value_is_runtime_string(*operand, process, context)
        }
        // A `Vec` or `String` field (`q.items`) is its handle.
        ProcessValueKind::Field { .. } => store_layout(id, process, context.process_ir).is_some(),
        // The empty array, handle zero.
        ProcessValueKind::Number(_) => matches!(
            value.ty,
            Some(crate::types::Ty::Array {
                len: 0,
                family: None,
                ..
            })
        ),
        // So is an element of a fixed array of them, `sa[0]` of a
        // `[String; 2]` (#871).
        ProcessValueKind::Index { base, index } => holds_handles(*base, *index, context),
        // An element of `[[integer]]` is a runtime array itself.
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::StringIndex,
            ..
        } if value.ty.as_ref().is_some_and(|ty| {
            matches!(
                ty,
                crate::types::Ty::Array {
                    len: 0,
                    family: None,
                    ..
                }
            )
        }) =>
        {
            true
        }
        ProcessValueKind::HostCall {
            operation:
                ProcessHostValueOp::ReadUtf8
                | ProcessHostValueOp::ReadArray
                | ProcessHostValueOp::ArrayCopy
                | ProcessHostValueOp::ArraySlice
                | ProcessHostValueOp::ArrayWalk
                | ProcessHostValueOp::ArrayPush
                | ProcessHostValueOp::ArrayResize
                | ProcessHostValueOp::ReadSymbols
                | ProcessHostValueOp::ArrayFrom
                | ProcessHostValueOp::StringFrom,
            ..
        } => true,
        // A formatted string already owns its runtime handle.
        ProcessValueKind::Format { .. } => true,
        ProcessValueKind::Call { .. } => value.ty.as_ref().is_some_and(|ty| {
            is_runtime_string_ty(ty, context)
                || runtime_array_element(Some(ty)).is_some()
                || runtime_vec_element(ty, context.resolved).is_some()
        }),
        // A `String` storage is one whatever initialized it (`""` is handle
        // zero), as a runtime local is.
        ProcessValueKind::Storage(storage) => context
            .process_ir
            .storages
            .get(storage.0 as usize)
            .is_some_and(|storage| {
                storage.initializer.is_some_and(|initializer| {
                    process_value_is_runtime_string(initializer, process, context)
                    // A function's `static let` has none here: its first call
                    // assigns it (#953).
                }) || storage.initializer.is_none_or(|initializer| {
                    matches!(
                        context.process_ir.values[initializer.0 as usize].kind,
                        ProcessValueKind::Number(_)
                    )
                }) && runtime_handle_width(storage.layout.as_ref()).is_some()
            }),
        // A runtime array local is one whatever it was initialized with (an
        // unset one, `[]`, holds the empty array).
        ProcessValueKind::Local {
            process: owner,
            local,
        } if *owner == process.id
            && process.locals.get(local.0 as usize).is_some_and(|local| {
                matches!(
                    local.ty,
                    Some(crate::types::Ty::Array {
                        len: 0,
                        family: None,
                        ..
                    })
                )
            }) =>
        {
            true
        }
        ProcessValueKind::Local {
            process: owner,
            local,
        } if *owner == process.id => {
            // The active CFG is not published yet. Follow its declaration's
            // representation, not an unconstrained alias: even literal empty
            // strings use fixed storage rather than a runtime handle.
            // ponytail: linear declaration lookup; cache binding representation
            // if profiling identifies many string operations in huge CFGs.
            process
                .blocks
                .iter()
                .flat_map(|block| &block.instructions)
                .find_map(|instruction| match instruction {
                    ProcessInstruction::Declare {
                        local: declared,
                        initializer,
                        ..
                    } if declared == local => Some(initializer.map_or_else(
                        || {
                            process.locals.get(local.0 as usize).is_some_and(|local| {
                                runtime_handle_width(local.layout.as_ref()).is_some()
                            })
                        },
                        |initializer| {
                            process_value_is_runtime_string(initializer, process, context)
                        },
                    )),
                    _ => None,
                })
                .unwrap_or(false)
        }
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => {
            process_value_is_runtime_string(*then_value, process, context)
                && process_value_is_runtime_string(*else_value, process, context)
        }
        _ => false,
    }
}

fn process_value_is_string_literal(id: ProcessValueId, context: &LoweringContext<'_>) -> bool {
    matches!(
        context
            .process_ir
            .values
            .get(id.0 as usize)
            .map(|value| &value.kind),
        Some(ProcessValueKind::String(_))
    )
}

/// Inline a pure, value-returning Siox function into the Process value arena.
/// Parameters and `let` bindings remain compile-time SSA aliases; control
/// flow becomes value-level selection, so the backend never needs an AST or a
/// resolver to execute the call.
fn inline_process_call(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let ast::Expr::Call { callee, args, .. } = expression else {
        return None;
    };
    let first_value = context.process_ir.values.len();
    let mut args = args.as_slice();
    let (function, receiver) = match callee.as_ref() {
        ast::Expr::Field { base, field, .. } => {
            let receiver = value_ref(base, process, context);
            let selected = context
                .typed
                .specialized_calls()
                .get(&ast::expr_span(callee));
            let owner = process_method_owner(receiver, process, context);
            (
                match selected {
                    Some(id) => context.functions.impl_method(*id),
                    None => context.functions.get_associated_of(owner, &field.text),
                }?,
                Some(receiver),
            )
        }
        // `Trait::method(s)` is `s.method()`: the impl is the receiver
        // type's. Looked up as a plain path it named the trait's declaration
        // and the call did not lower (#159).
        ast::Expr::Path(path)
            if path.segments.len() >= 2
                && !args.is_empty()
                && context
                    .resolved
                    .resolved(path.segments[path.segments.len() - 2].span)
                    .and_then(|id| context.resolved.kind_of(id))
                    == Some(crate::resolve::DefKind::Trait) =>
        {
            let receiver = value_ref(&args[0], process, context);
            let owner = context
                .process_ir
                .values
                .get(receiver.0 as usize)
                .and_then(|value| value.ty.as_ref())
                .and_then(|ty| process_impl_owner(ty, context))?;
            let method = &path.segments[path.segments.len() - 1].text;
            args = &args[1..];
            let qualified = context
                .resolved
                .resolved(path.segments[path.segments.len() - 2].span)
                .and_then(|id| context.functions.get_trait_associated(owner, id, method));
            (
                qualified.or_else(|| context.functions.get_associated_of(Some(owner), method))?,
                Some(receiver),
            )
        }
        _ => (context.functions.get(callee)?, None),
    };
    // When calling a generic constructor / static factory (`Some(10)`,
    // `Some("hello")`, `Err(e)`) with a concrete expected return type
    // (`Option<unsigned<8>>`, `Option<String>`, `Result<integer, ErrB>`),
    // bind the return type's generic parameters so contextual literals and
    // runtime strings lower to the expected element type (#841).
    let mut ret_bindings =
        result_argument_bindings(function, return_type, context).unwrap_or_default();
    ret_bindings.extend(cfg_calls::call_generic_arguments(
        function,
        receiver,
        &[],
        process,
        context,
        ast::expr_span(expression),
    ));
    let source = DeclaredTypes {
        resolved: context.resolved,
        functions: context.functions,
        typed: context.typed,
        parameters: context.parameters,
        arguments: &ret_bindings,
    };
    let parameter_types = function
        .params
        .iter()
        .filter(|parameter| !parameter.is_self)
        .map(|parameter| {
            let ty = parameter.ty.as_ref()?;
            declared_source_type(ty, &source)
        })
        .collect::<Vec<_>>();
    if args.len() != parameter_types.len() {
        return None;
    }
    // `e: [T; N]` of `Vec::from([4, 5])` into a `Vec<integer>`: the result
    // binds `T` and the literal `N`. Lowered untyped, the elements took
    // literal widths and the impl's body read no `Vec` out of them.
    let parameter_types = parameter_types
        .into_iter()
        .zip(
            function
                .params
                .iter()
                .filter(|parameter| !parameter.is_self),
        )
        .zip(args)
        .map(|((ty, parameter), argument)| {
            ty.or_else(|| {
                let ast::Type::Indexed {
                    base,
                    vector: false,
                    ..
                } = parameter.ty.as_ref()?
                else {
                    return None;
                };
                let ast::Type::Path(element) = base.as_ref() else {
                    return None;
                };
                let element = context.resolved.resolved(element.span)?;
                let ast::Expr::Array { elems, .. } = argument else {
                    return None;
                };
                Some(crate::types::Ty::Array {
                    elem: Box::new(ret_bindings.iter().find_map(
                        |(id, argument)| match argument {
                            crate::types::TypeArgument::Type(ty) if *id == element => {
                                Some(ty.clone())
                            }
                            _ => None,
                        },
                    )?),
                    len: u32::try_from(elems.len()).ok()?,
                    family: None,
                    low: 0,
                })
            })
        })
        .collect::<Vec<_>>();
    let mut arguments = lower_call_arguments(args, &parameter_types, receiver, process, context);
    for (argument, expected) in arguments.iter_mut().zip(&parameter_types) {
        let kind = &context.process_ir.values[argument.0 as usize].kind;
        // `[]` has no element type but the parameter's.
        let empty = matches!(kind, ProcessValueKind::Array(elements) if elements.is_empty());
        if empty || !ret_bindings.is_empty() {
            // A checked generic can carry Vec<T> by nominal identity. Its
            // runtime representation is the same as a directly declared Vec.
            let vec = expected
                .as_ref()
                .and_then(|ty| runtime_vec_element(ty, context.resolved))
                .map(runtime_array_of);
            if let Some(expected) = vec.as_ref().or(expected.as_ref()) {
                if is_runtime_string_ty(expected, context)
                    || runtime_array_element(Some(expected)).is_some()
                {
                    *argument = runtime_array_copy(*argument, Some(expected), context);
                }
            }
        }
    }
    let result = inline_process_function(
        function,
        ast::expr_span(expression),
        receiver,
        &arguments,
        process,
        context,
        return_type,
    );
    if result.is_none() {
        truncate_process_values(context, first_value);
    }
    // `-> Logic[]`: the result has the shape the body sets.
    if let Some(result) = result {
        if process_value_source_layout(result, context.process_ir).is_none() {
            if let Some(layout) = unsized_call_layout(
                function,
                ast::expr_span(expression),
                receiver,
                &arguments,
                process,
                context,
            ) {
                if context.process_ir.values[result.0 as usize].bit_width == layout.packed_width()
                    || context.process_ir.values[result.0 as usize]
                        .bit_width
                        .is_none()
                {
                    context.process_ir.values[result.0 as usize].bit_width = layout.packed_width();
                    context.process_ir.value_layouts[result.0 as usize] = Some(layout);
                }
            }
        }
    }
    // `y.negate().to_real()`: a method returning its receiver's type keeps
    // the receiver's format, as an operator does.
    // Its width too: `a.rem(m)` on a `signed<8>` is a `signed<8>`, so a
    // comparison on it reads `self'length` as 8 rather than the word's 64.
    if let (Some(result), Some(receiver)) = (result, receiver) {
        if returns_receiver_type(function, receiver, context) {
            let receiver_type = context.process_ir.values[receiver.0 as usize].ty.clone();
            let result = if matches!(receiver_type, Some(crate::types::Ty::Array { len, .. }) if len > 0)
            {
                narrow_to_type(result, receiver_type.as_ref(), context)
            } else {
                result
            };
            return Some(inherit_receiver_layout(result, receiver, context));
        }
    }
    result
}

fn result_argument_bindings(
    function: &ast::FnDecl,
    expected: Option<&crate::types::Ty>,
    context: &LoweringContext<'_>,
) -> Option<Vec<(crate::resolve::DefId, crate::types::TypeArgument)>> {
    use crate::types::{Ty, TypeArgument};
    let runtime;
    let (owner, concrete) = match expected? {
        Ty::Named(owner, Some(concrete)) => (*owner, concrete.as_ref()),
        Ty::Array {
            elem,
            len: 0,
            family: None,
            ..
        } => {
            let owner = context.resolved.lang("vec")?;
            let [slot] = context.resolved.definition_parameters(owner) else {
                return None;
            };
            runtime = [(*slot, TypeArgument::Type(elem.as_ref().clone()))];
            (owner, runtime.as_slice())
        }
        _ => return None,
    };
    let declarations = context.functions.declarations();
    let written = declarations.normalize_type(function.ret.as_ref()?)?;
    let ast::Type::Generic { base, args, .. } = written.as_ref() else {
        return None;
    };
    if declarations.scalar_type_id(base) != Some(owner) {
        return None;
    }
    let applied = declarations
        .arguments(declarations.layout_params(owner)?, args)
        .ok()?;
    let mut bindings = Vec::new();
    for (slot, argument) in concrete.iter() {
        let path = match (applied.type_argument(*slot), applied.value(*slot)) {
            (Some(ast::Type::Path(path)), _) | (_, Some(ast::Expr::Path(path))) => path,
            _ => continue,
        };
        let Some(parameter) = context.resolved.resolved(path.span) else {
            continue;
        };
        let kind = match argument {
            crate::types::TypeArgument::Type(_) => crate::resolve::ParameterKind::Type,
            crate::types::TypeArgument::Value(_) => crate::resolve::ParameterKind::Value,
        };
        if context.resolved.parameter_kind(parameter) != Some(kind) {
            continue;
        }
        if let Some((_, previous)) = bindings.iter().find(|(id, _)| *id == parameter) {
            if previous != argument {
                return None;
            }
        } else {
            bindings.push((parameter, argument.clone()));
        }
    }
    Some(bindings)
}

/// Lower a call's arguments. A width-generic one (`rhs: signed`) takes the
/// width of a sized value of its family already in hand, the receiver's or
/// an earlier argument's: at its own minimum width, `u.saturating_sub(100)`
/// read `100` as a 7-bit signed, which is -28.
fn lower_call_arguments(
    args: &[ast::Expr],
    declared: &[Option<crate::types::Ty>],
    receiver: Option<ProcessValueId>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Vec<ProcessValueId> {
    let mut sized = receiver
        .and_then(|receiver| process_value_type(receiver, context))
        .into_iter()
        .collect::<Vec<_>>();
    let mut arguments = Vec::with_capacity(args.len());
    for (argument, declared) in args.iter().zip(declared) {
        let ty = match declared {
            Some(family @ crate::types::Ty::Array { len: 0, .. }) => {
                let owner = process_type_identity(family, context);
                sized
                    .iter()
                    .find(|ty| {
                        matches!(ty, crate::types::Ty::Array { len, .. } if *len > 0)
                            && owner.is_some()
                            && process_type_identity(ty, context) == owner
                    })
                    .cloned()
                    .or_else(|| declared.clone())
            }
            declared => declared.clone(),
        };
        let value = value_ref_with_type(argument, process, context, ty.as_ref());
        sized.extend(process_value_type(value, context));
        arguments.push(value);
    }
    arguments
}

/// Whether `function` is declared to return the type of `receiver`.
fn returns_receiver_type(
    function: &ast::FnDecl,
    receiver: ProcessValueId,
    context: &LoweringContext<'_>,
) -> bool {
    let declared = function
        .ret
        .as_ref()
        .and_then(|ty| declared_process_type(ty, context.resolved))
        .and_then(|ty| process_type_identity(&ty, context));
    let receiver = context
        .process_ir
        .values
        .get(receiver.0 as usize)
        .and_then(|value| value.ty.as_ref())
        .and_then(|ty| process_type_identity(ty, context));
    declared.is_some() && declared == receiver
}

/// A width-generic function (`fn f(v: unsigned) -> unsigned`) returns the
/// shape of its first argument of the return type, as a method returns its
/// receiver's: the declared type alone has no width.
fn same_type_argument(
    function: &ast::FnDecl,
    arguments: &[ProcessValueId],
    context: &LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let key = |ty: &ast::Type| {
        declared_process_type(ty, context.resolved)
            .and_then(|ty| process_type_identity(&ty, context))
    };
    let declared = key(function.ret.as_ref()?)?;
    function
        .params
        .iter()
        .filter(|parameter| !parameter.is_self)
        .zip(arguments)
        .find(|(parameter, _)| parameter.ty.as_ref().and_then(key).as_ref() == Some(&declared))
        .map(|(_, argument)| *argument)
}

/// A function of integers called on constants, run while lowering: what a
/// width position already does. `clog2(x::length)` as a loop's bound was a
/// recursive call made on every activation, and its loop never unrolled.
/// Arithmetic that overflows or divides by zero is left to run, which
/// reports it.
fn constant_call(
    function: &ast::FnDecl,
    call: crate::diag::Span,
    receiver: Option<ProcessValueId>,
    arguments: &[ProcessValueId],
    return_type: Option<&crate::types::Ty>,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let integer = |ty: Option<&ast::Type>| {
        ty.and_then(|ty| declared_process_type(ty, context.resolved))
            .is_some_and(|ty| matches!(ty, crate::types::Ty::Integer))
    };
    if context.keep_calls
        || receiver.is_some()
        || !integer(function.ret.as_ref())
        || !return_type.is_none_or(|ty| matches!(ty, crate::types::Ty::Integer))
    {
        return None;
    }
    let parameters = function
        .params
        .iter()
        .filter(|parameter| !parameter.is_self);
    let mut environment = std::collections::HashMap::new();
    let mut count = 0;
    for (parameter, argument) in parameters.zip(arguments) {
        if !integer(parameter.ty.as_ref()) {
            return None;
        }
        let value = constant_integer(*argument, context)?;
        environment.insert(parameter.name.as_ref()?.text.clone(), value);
        count += 1;
    }
    if count != arguments.len() {
        return None;
    }
    let value = crate::ir::eval_const_stmts(
        &function.body.as_ref()?.stmts,
        &environment,
        context.functions,
        0,
    )?;
    Some(push_value(
        call,
        Some(crate::types::Ty::Integer),
        Some(64),
        ProcessValueKind::Number(ProcessNumber::Integer(vec![value as u64])),
        context,
    ))
}

/// Inline one already-selected Siox function over already-lowered operands,
/// and, when the function is large or `#[inline(never)]`, record that the
/// result is also a call of one shared copy (`ProcessIr::calls`). The
/// expansion always stays: it defines the value, and a backend calls the
/// shared copy only where the two are interchangeable.
#[allow(clippy::too_many_arguments)]
fn inline_process_function(
    function: &ast::FnDecl,
    call: crate::diag::Span,
    receiver: Option<ProcessValueId>,
    arguments: &[ProcessValueId],
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    inline_selected_function(
        FunctionInstance::plain(function),
        call,
        receiver,
        arguments,
        process,
        context,
        return_type,
    )
}

#[allow(clippy::too_many_arguments)]
fn inline_selected_function(
    selected: FunctionInstance<'_>,
    call: crate::diag::Span,
    receiver: Option<ProcessValueId>,
    arguments: &[ProcessValueId],
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let function = selected.function;
    if let Some(value) = constant_call(function, call, receiver, arguments, return_type, context) {
        return Some(value);
    }
    let mut arguments = arguments.to_vec();
    let declared = (function.params.iter()).filter(|parameter| !parameter.is_self);
    for (argument, parameter) in arguments.iter_mut().zip(declared) {
        *argument = ranges::declared(*argument, parameter.ty.as_ref(), process, context);
    }
    let result = selected_function_value(
        selected,
        call,
        receiver,
        &arguments,
        process,
        context,
        return_type,
    )?;
    Some(ranges::declared(
        result,
        function.ret.as_ref(),
        process,
        context,
    ))
}

/// The body of `selected` over arguments its parameters take, and the call of
/// its shared copy that may stand for it.
fn selected_function_value(
    selected: FunctionInstance<'_>,
    call: crate::diag::Span,
    receiver: Option<ProcessValueId>,
    arguments: &[ProcessValueId],
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let function = selected.function;
    let first_value = context.process_ir.values.len();
    let result = expand_process_function(
        selected,
        call,
        receiver,
        arguments,
        process,
        context,
        return_type,
    )?;
    // A recursive call cannot be expanded: the expansion left it a call.
    // Such a function is always shared, and its calls call the shared copy.
    let mut recursive = self_calls(
        function,
        first_value..context.process_ir.values.len(),
        context,
    );
    // `blowup((x, x))` in `blowup<T>`: a self-call with other argument types
    // is no call of this copy, and treated as one it lowered to a block
    // nothing could run (#175).
    let ty = |value: &ProcessValueId| context.process_ir.values[value.0 as usize].ty.clone();
    let width = |value: &ProcessValueId| context.process_ir.values[value.0 as usize].bit_width;
    if let Some((call_value, _)) = recursive.iter().find(|(_, called)| {
        called.iter().zip(arguments).any(|(a, b)| {
            matches!((ty(a), ty(b)), (Some(a), Some(b)) if a != b)
                || matches!((width(a), width(b)), (Some(a), Some(b)) if a != b)
                // An aggregate built for a scalar parameter.
                || matches!(
                    context.process_ir.values[a.0 as usize].kind,
                    ProcessValueKind::Construct { .. }
                ) && operand_source_layout(*b, process, context)
                    .is_some_and(|layout| matches!(layout.kind, LayoutKind::Scalar { .. }))
        })
    }) {
        context.recursive_calls.borrow_mut().push((
            function.name.text.clone(),
            context.process_ir.values[call_value.0 as usize].span,
            function.span,
            true,
        ));
        return None;
    }
    let operands = receiver
        .into_iter()
        .chain(arguments.iter().copied())
        .collect::<Vec<_>>();
    // Which of the others are worth making is decided on the finished design.
    // One that expands to no more values than a call has never is.
    let expanded = context.process_ir.values.len() - first_value;
    let share = !recursive.is_empty()
        || match function.inline {
            ast::Inline::Always | ast::Inline::Hint => false,
            ast::Inline::Never => true,
            // The result, and the call that shows where it is from.
            ast::Inline::Auto => expanded > operands.len() + 2,
        };
    // Only a value the expansion built can stand for the call.
    if !share
        || (result.0 as usize) < first_value
        || operands.iter().any(|operand| operand.0 >= result.0)
    {
        return Some(result);
    }
    let body = context.process_ir.values.len();
    let Some(shared) = shared_process_function(
        selected,
        &operands,
        receiver.is_some(),
        process,
        context,
        return_type,
    ) else {
        return Some(result);
    };
    recursive.extend(self_calls(
        function,
        body..context.process_ir.values.len(),
        context,
    ));
    let width = |value: ProcessValueId| context.process_ir.values[value.0 as usize].bit_width;
    let callee = &context.process_ir.functions[shared.0 as usize];
    if width(callee.result) == width(result) {
        context.process_ir.calls.push(crate::ir::ProcessCall {
            value: result,
            function: shared,
            arguments: operands,
        });
        for (value, arguments) in recursive {
            context.process_ir.calls.push(crate::ir::ProcessCall {
                value,
                function: shared,
                arguments,
            });
            context.self_calls.borrow_mut().insert(value);
        }
    }
    Some(result)
}

/// The calls of `function` itself among the values in `range`: recursion,
/// which expanding `function` left as calls. Free functions only.
fn self_calls(
    function: &ast::FnDecl,
    range: std::ops::Range<usize>,
    context: &LoweringContext<'_>,
) -> Vec<(ProcessValueId, Vec<ProcessValueId>)> {
    let Some(definition) = context.resolved.declared(function.name.span) else {
        return Vec::new();
    };
    range
        .filter_map(|index| match &context.process_ir.values[index].kind {
            ProcessValueKind::Call {
                callee,
                type_arguments,
                arguments,
                bang: false,
            } if type_arguments.is_empty()
                && matches!(
                    context.process_ir.values[callee.0 as usize].kind,
                    ProcessValueKind::Definition(called) if called == definition
                ) =>
            {
                Some((ProcessValueId(index as u32), arguments.clone()))
            }
            _ => None,
        })
        .collect()
}

/// The shared copy of `function` for these operands' types, built once per
/// signature over `Parameter` leaves. `None` when the body cannot stand
/// alone: it reads state, has an effect, checks at run time, or depends on a
/// value of its caller.
fn shared_process_function(
    selected: FunctionInstance<'_>,
    operands: &[ProcessValueId],
    has_receiver: bool,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<crate::ir::ProcessFunctionId> {
    let function = selected.function;
    let layouts = operands
        .iter()
        .map(|operand| operand_source_layout(*operand, process, context))
        .collect::<Vec<_>>();
    // The signature is the operands' shapes, never where they were declared.
    let mut key = format!("{:?}->{:?}", selected.key(), return_type);
    if let Some(layout) = context
        .self_formats
        .last()
        .filter(|format| returns_self_format(function, **format, context))
        .and_then(|format| process_value_source_layout(*format, context.process_ir))
    {
        // Equal bit widths do not imply equal target formats (or source
        // return labels). Kernel-number helpers still share across formats.
        key.push_str(&format!("|Self:{:?}", layout.kind));
    }
    for (operand, layout) in operands.iter().zip(&layouts) {
        let value = &context.process_ir.values[operand.0 as usize];
        let shape = layout.as_ref().map(|layout| &layout.kind);
        key.push_str(&format!(
            "|{:?}/{:?}/{:?}",
            value.ty, value.bit_width, shape
        ));
    }
    if let Some(known) = context.shared_functions.borrow().get(&key) {
        return *known;
    }
    let id = crate::ir::ProcessFunctionId(context.process_ir.functions.len() as u32);
    // A parameter has its type's full width, not its first argument's
    // natural one: a constant `float(0)` is one bit wide, and an expanded
    // body would have re-read it at the width each use needs. An argument
    // without such a type cannot be passed faithfully, so its signature is
    // not shared.
    let mut widths = Vec::with_capacity(operands.len());
    for (operand, layout) in operands.iter().zip(&layouts) {
        let value = &context.process_ir.values[operand.0 as usize];
        let natural = value.bit_width.unwrap_or(0);
        let width = match (&value.ty, layout.as_ref()) {
            (
                Some(
                    crate::types::Ty::Integer | crate::types::Ty::Natural | crate::types::Ty::Real,
                ),
                _,
            ) => Some(64),
            (_, Some(layout)) => layout.packed_width(),
            _ => None,
        }
        .filter(|width| *width >= natural && *width > 0);
        match width {
            Some(width) => widths.push(width),
            None => {
                context.shared_functions.borrow_mut().insert(key, None);
                return None;
            }
        }
    }
    let first_value = context.process_ir.values.len();
    let mut parameters = Vec::with_capacity(operands.len());
    for (index, operand) in operands.iter().enumerate() {
        let value = &context.process_ir.values[operand.0 as usize];
        let (span, ty, width) = (value.span, value.ty.clone(), Some(widths[index]));
        let mut layout = layouts[index].clone();
        // A storage keeps an `integer<0..9>` in 4 bits; passed, it is whole.
        if let Some(LayoutKind::Scalar { width, .. }) =
            layout.as_mut().map(|layout| &mut layout.kind)
        {
            *width = widths[index];
        }
        let parameter = push_value(
            span,
            ty,
            width,
            ProcessValueKind::Parameter {
                function: id,
                index: index as u32,
            },
            context,
        );
        context.process_ir.value_layouts[parameter.0 as usize] = layout;
        parameters.push(parameter);
    }
    let (receiver, arguments) = if has_receiver {
        (Some(parameters[0]), &parameters[1..])
    } else {
        (None, &parameters[..])
    };
    let result = expand_process_function(
        selected,
        function.span,
        receiver,
        arguments,
        process,
        context,
        return_type,
    )
    .filter(|result| standalone_body(function, first_value, *result, process, context));
    let shared = match result {
        Some(result) => {
            // A shared function its body called was pushed while it expanded
            // and took `id`'s slot: this one is the next, and its parameters
            // name it so (a wide float helper calling `wencode`, #538).
            let id = crate::ir::ProcessFunctionId(context.process_ir.functions.len() as u32);
            for parameter in &parameters {
                if let ProcessValueKind::Parameter { function, .. } =
                    &mut context.process_ir.values[parameter.0 as usize].kind
                {
                    *function = id;
                }
            }
            context
                .process_ir
                .functions
                .push(crate::ir::ProcessFunction {
                    id,
                    name: function.name.text.clone(),
                    span: function.span,
                    parameters,
                    result,
                    never_inline: matches!(function.inline, ast::Inline::Never),
                    recursive: false,
                    fails: false,
                });
            Some(id)
        }
        None => {
            truncate_process_values(context, first_value);
            None
        }
    };
    context.shared_functions.borrow_mut().insert(key, shared);
    shared
}

/// An operand's source layout, including a local of the process being
/// lowered, which is not in the arena's finished processes yet.
fn operand_source_layout(
    operand: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<crate::ir::SourceLayout> {
    if let Some(layout) = process_value_source_layout(operand, context.process_ir) {
        return Some(layout.clone());
    }
    match &context.process_ir.values.get(operand.0 as usize)?.kind {
        ProcessValueKind::Local {
            process: owner,
            local,
        } if *owner == process.id => process.locals.get(local.0 as usize)?.layout.clone(),
        ProcessValueKind::Field { base, field } => {
            field_layout(*base, field, process, context.process_ir).cloned()
        }
        // A group of signals (an array kept as a signal per element): the
        // layout declared where its leaves are.
        ProcessValueKind::Signal { .. } => signal_group_layout(operand, context),
        // `self[i]` of a store, a variable or a field (`e.buf.pop()`): its
        // element. In a generic body (`let last: T = self[..]`) the checker
        // leaves the type open and this is where the local's shape comes
        // from.
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::StringIndex,
            arguments,
        } => match operand_source_layout(*arguments.first()?, process, context)?.kind {
            LayoutKind::Array {
                range: None,
                element,
            } => Some(*element),
            _ => None,
        },
        _ => None,
    }
}

/// A literal argument (`hi(0xA5)`) has a type but no layout of its own, so
/// the body could not slice or index it as the parameter (`x[7..4]`); it
/// takes the parameter's declared layout, written ranges included. A place
/// or computed argument keeps its own.
fn give_literal_parameter_layout(
    parameter: &ast::FnParam,
    argument: ProcessValueId,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) {
    let literal = context
        .process_ir
        .values
        .get(argument.0 as usize)
        .is_some_and(|value| {
            matches!(
                value.kind,
                ProcessValueKind::Number(_) | ProcessValueKind::BitString { .. }
            )
        });
    if !literal || process_value_source_layout(argument, context.process_ir).is_some() {
        return;
    }
    let layout = process_binding_layout(
        parameter.ty.as_ref(),
        parameter.span,
        argument,
        process,
        context,
    );
    if let (Some(layout), Some(slot)) = (
        layout,
        context
            .process_ir
            .value_layouts
            .get_mut(argument.0 as usize),
    ) {
        // Inspection must not change a contextual literal's executable width.
        if layout.packed_width() == context.process_ir.values[argument.0 as usize].bit_width {
            *slot = Some(layout);
        }
    }
}

/// Inspection belongs to the source declaration, not the caller's narrower
/// storage or the executable consumer format. Generic/unsized declarations
/// retain their instantiated operand layout without changing value lowering.
fn process_binding_layout(
    declared: Option<&ast::Type>,
    span: crate::diag::Span,
    value: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<SourceLayout> {
    declared
        .and_then(|ty| process_declared_type(ty, context))
        .filter(|ty| is_concrete_type(ty, context))
        .and_then(|ty| {
            let mut layout = process_layout_for_type(&ty, span, context)?;
            apply_process_declared_ranges(
                &mut layout,
                declared?,
                context,
                &mut std::collections::HashSet::new(),
            )?;
            (layout.packed_width()? > 0).then_some(layout)
        })
        .or_else(|| operand_source_layout(value, process, context))
        .or_else(|| {
            // Constructors retain their checked target type even without a
            // stored/projection layout. Generic inspection must use that
            // instantiated type, not the operand's raw integer bit pattern.
            let ty = context
                .process_ir
                .values
                .get(value.0 as usize)?
                .ty
                .as_ref()?;
            let layout = process_layout_for_type(ty, span, context)?;
            (layout.packed_width()? > 0).then_some(layout)
        })
}

/// Whether the values built from `first` on (one function body over its
/// parameters, with any bodies it shares in turn) compute `result` from
/// those values alone, without state, effects or run-time checks.
fn standalone_body(
    function: &ast::FnDecl,
    first: usize,
    result: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> bool {
    // Its own recursive calls become calls of the shared copy being built.
    let recursive = self_calls(function, first..context.process_ir.values.len(), context)
        .into_iter()
        .map(|(value, _)| value.0 as usize)
        .collect::<std::collections::HashSet<_>>();
    (result.0 as usize) >= first
        && context.process_ir.values[first..]
            .iter()
            .enumerate()
            .all(|(offset, value)| {
                // A parameter is a value: `self::event` is of the signal passed.
                let signal_state = matches!(
                    &value.kind,
                    ProcessValueKind::Attribute { attribute, .. } if attribute != "length"
                );
                // A parameter of a view's type may not say where its fields are.
                let lost_field = matches!(&value.kind, ProcessValueKind::Field { base, field }
                    if field_layout(*base, field, process, context.process_ir).is_none());
                recursive.contains(&(first + offset))
                    || !signal_state
                        && !lost_field
                        && !matches!(
                            value.kind,
                            ProcessValueKind::Signal { .. }
                                | ProcessValueKind::Storage(_)
                                | ProcessValueKind::StorageState { .. }
                                | ProcessValueKind::Local { .. }
                                | ProcessValueKind::ForeignCall { .. }
                                | ProcessValueKind::HostCall { .. }
                                | ProcessValueKind::Call { .. }
                                | ProcessValueKind::CheckedIndex { .. }
                                | ProcessValueKind::Invalid
                        )
                        && !crate::ir::process::any_process_value_dependency(
                            &value.kind,
                            |dependency| (dependency.0 as usize) < first,
                        )
            })
}

/// Expand one already-selected Siox function over already-lowered operands.
/// Calls and operators share this implementation so receiver binding,
/// overload bodies, recursion recovery, and result typing cannot drift.
#[allow(clippy::too_many_arguments)]
fn expand_process_function(
    selected: FunctionInstance<'_>,
    call: crate::diag::Span,
    receiver: Option<ProcessValueId>,
    arguments: &[ProcessValueId],
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let function = selected.function;
    let body = function.body.as_ref()?;
    // A family literal is written element by element, which takes a block:
    // such a body is a CFG call, not a value expansion (#774).
    let mut literal = false;
    crate::syntax::walk::walk_block(&mut body.clone(), &mut |e| {
        literal |= packed_enum_elements(e, context).is_some();
        !literal
    });
    if literal {
        return None;
    }
    let first_expanded = context.process_ir.values.len();
    if function.ret.is_none()
        || function.params.iter().any(|parameter| parameter.is_self) != receiver.is_some()
    {
        return None;
    }
    let parameters = function
        .params
        .iter()
        .filter(|parameter| !parameter.is_self)
        .collect::<Vec<_>>();
    if parameters.len() != arguments.len() {
        return None;
    }

    // A generic return type is the type of the argument bound to a parameter
    // of that type: `fn rem<T>(a: T, m: T) -> T` called on integers returns
    // an integer. Without it a nested generic call's result had no type, and
    // `rem(a, m) < 0` inside `mod` compared unsigned.
    let generic_argument = generic_return_argument(function, arguments);
    let generic_return =
        generic_argument.and_then(|argument| process_value_type(argument, context));

    // `fn width<W: integer>(x: unsigned<W>)`: `W` is the argument's length,
    // as a statement-body call already binds it. Unbound, `return W;` read
    // the parameter's definition and did not lower (#415).
    let lengths = cfg_calls::length_generics(
        function,
        &parameters,
        arguments,
        call,
        return_type,
        process,
        context,
    );
    let mut bindings = std::collections::HashMap::new();
    for (parameter, argument) in parameters.into_iter().zip(arguments.iter().copied()) {
        let name = parameter.name.as_ref()?;
        let definition = context.resolved.declared(name.span)?;
        give_literal_parameter_layout(parameter, argument, process, context);
        bindings.insert(definition, argument);
    }
    for (definition, value) in lengths {
        bindings.entry(definition).or_insert(value);
    }
    let key = selected.key();
    if !context.enter_function(key) {
        return None;
    }

    let generics =
        cfg_calls::call_generic_arguments(function, receiver, arguments, process, context, call);
    cfg_calls::bind_generic_values(&generics, call, &mut bindings, context);
    context.generic_arguments.push(generics);
    let bound_return = context
        .generic_arguments
        .last()
        .filter(|arguments| !arguments.is_empty())
        .and_then(|_| process_declared_type(function.ret.as_ref()?, context))
        .filter(|ty| is_concrete_type(ty, context));

    // The body computes in its declared return type when that is a kernel
    // number (`-> integer`): the caller's type narrows at the boundary.
    // Evaluated in the caller's `ufixed<8, 4>`, `return n / d;` divided
    // 8-bit operands. A family (`-> ufixed`), an abstract parameter or no
    // declaration leaves it to the caller's type, then the arguments'.
    let declared = function
        .ret
        .as_ref()
        .and_then(|ty| declared_process_type(ty, context.resolved))
        .filter(|ty| is_concrete_type(ty, context));
    let caller_type = return_type
        .filter(|ty| is_concrete_type(ty, context))
        .cloned();
    let declared_struct = declared_generic_struct(function, context);
    // The caller's own type for a struct result (`let r: Result<integer,
    // integer> = Ok(x);`): it binds what the arguments cannot (`E`).
    let caller_struct = caller_type.clone().filter(|ty| {
        matches!(ty, crate::types::Ty::Named(own, Some(arguments))
            if Some(*own) == declared_struct && !arguments.is_empty())
    });
    // A `-> Char[]` return is whatever fixed text a branch returns: as the
    // branches' context it overrode each literal's own length, so they had
    // no layout and the call could not be stored or printed (#778). (A
    // `-> String` is runtime text and keeps its context.)
    let unsized_text = matches!(&function.ret, Some(ast::Type::Indexed { base, index: None, .. })
        if is_kernel_char(base, context));
    let return_type = match declared {
        _ if unsized_text => None,
        Some(
            declared @ (crate::types::Ty::Integer
            | crate::types::Ty::Natural
            | crate::types::Ty::Real),
        ) => Some(declared),
        declared => return_type
            .filter(|ty| is_concrete_type(ty, context))
            // A struct result (`-> Option<T>`) is its own type, whatever the
            // caller expects of a method it calls next (`return
            // self.buf.last().unwrap();` from `-> T`).
            .filter(|ty| match declared_struct {
                Some(definition) => {
                    matches!(ty, crate::types::Ty::Named(own, _) if *own == definition)
                }
                None => true,
            })
            .cloned()
            .or(bound_return)
            .or_else(|| applied_return_type(function, receiver, arguments, process, context))
            .or(generic_return)
            .or(declared)
            // `-> T` of a method whose receiver binds `T`: a store's
            // element (`self.items.remove(at)` in a generic body), an
            // `Option<integer>`'s argument (`unwrap`).
            .or_else(|| match function.ret.as_ref()? {
                ast::Type::Path(path) if path.segments.len() == 1 => {
                    receiver_type_argument(receiver?, path, function, process, context)
                }
                _ => store_element_type(receiver?, process, context),
            }),
    };
    context.value_bindings.push(bindings);
    context.inline_self_values.push(receiver);
    context.inline_return_types.push(return_type);
    context.inline_value_locals.push(Vec::new());
    context.inline_value_branches.push(Vec::new());
    let statements = body.stmts.iter().collect::<Vec<_>>();
    let result = inline_value_statements(&statements, process, context);
    let branches = context.inline_value_branches.pop().unwrap();
    let mut locals = context.inline_value_locals.pop().unwrap();
    for local in &mut locals {
        // Branches fill their smaller scopes before returning, as CFG locals do.
        local.scope.get_or_insert(body.span);
    }
    context.inline_return_types.pop();
    context.inline_self_values.pop();
    context.value_bindings.pop();
    context.generic_arguments.pop();
    context.inline_functions.remove(&key);
    // ...and that argument's format: `abs(x)` on a `ufixed<8, 4>` is one.
    let (result, result_span) = result?;
    let bound: Vec<ProcessValueId> = (locals.iter())
        .flat_map(|local| local.values())
        .chain(receiver)
        .chain(arguments.iter().copied())
        .collect();
    if drops_effect(first_expanded, result, context) || selects_bound_call(result, &bound, context)
    {
        return None;
    }
    let result = match (Some(result), generic_argument) {
        (Some(result), Some(argument)) => Some(inherit_receiver_layout(result, argument, context)),
        (result, _) => result,
    }?;
    // Keep the declared numeric evaluation and caller-family boundary from
    // fixed-point lowering; source provenance wraps that same executable value.
    let result = match caller_type {
        Some(
            caller @ crate::types::Ty::Array {
                family: Some(_), ..
            },
        ) => retype(result, &caller, context),
        _ => result,
    };
    let parameters = function
        .params
        .iter()
        .zip(receiver.into_iter().chain(arguments.iter().copied()))
        .map(|(parameter, value)| crate::ir::ProcessValueBinding {
            name: parameter
                .name
                .as_ref()
                .map_or_else(|| "self".to_string(), |name| name.text.clone()),
            span: parameter.span,
            scope: None,
            layout: process_binding_layout(
                parameter.ty.as_ref(),
                parameter.span,
                value,
                process,
                context,
            ),
            value: Some(value),
            fields: Vec::new(),
        })
        .collect();
    let name = context
        .resolved
        .declared(function.name.span)
        .and_then(|definition| context.resolved.qualified_name(definition))
        .unwrap_or_else(|| function.name.text.clone());
    let ty = with_applied_arguments(
        context.process_ir.values[result.0 as usize].ty.clone(),
        function,
        receiver,
        arguments,
        process,
        context,
    )
    .map(|ty| match (&ty, &caller_struct) {
        (crate::types::Ty::Named(_, None), Some(caller)) => caller.clone(),
        _ => ty,
    });
    context.process_ir.values[result.0 as usize].ty = ty.clone();
    let node = &context.process_ir.values[result.0 as usize];
    let width = node.bit_width;
    let construct = matches!(node.kind, ProcessValueKind::Construct { .. });
    let mut layout = process_value_source_layout(result, context.process_ir).cloned();
    // A returned literal of a generic struct (`return Packet { .. }` from
    // `-> Packet<8>`) has no field types of its own; it is laid out as the
    // declared result, as a `let` of that type is (#414).
    if layout.is_none() && construct {
        layout = function
            .ret
            .as_ref()
            .and_then(|ty| generic_struct_layout(ty, function.span, context))
            .filter(|layout| layout.packed_width() == width);
        if layout.is_some() {
            context.process_ir.value_layouts[result.0 as usize] = layout.clone();
        }
    }
    // `Some(x)`, `wrap(3)`: a generic struct result whose parameters its
    // arguments bind.
    let mut width = width;
    if layout.is_none() {
        layout = applied_return_layout(
            function,
            receiver,
            arguments,
            function.span,
            process,
            context,
        )
        .or_else(|| struct_layout_with_arguments(caller_struct.as_ref()?, function.span, context))
        .filter(|layout| width.is_none_or(|width| layout.packed_width() == Some(width)));
        if let Some(applied) = &layout {
            width = applied.packed_width();
            context.process_ir.values[result.0 as usize].bit_width = width;
            context.process_ir.value_layouts[result.0 as usize] = Some(applied.clone());
        }
    }
    // `-> [integer; 3..5]` returning `[10, 20, 30]`: the call's labels are
    // the declared ones, not the literal's `0..2` (#894).
    if let (Some(laid), Some(declared @ ast::Type::Indexed { .. })) =
        (&mut layout, function.ret.as_ref())
    {
        let mut relabeled = laid.clone();
        if apply_process_declared_ranges(
            &mut relabeled,
            declared,
            context,
            &mut std::collections::HashSet::new(),
        )
        .is_some()
            && relabeled.packed_width() == laid.packed_width()
        {
            *laid = relabeled;
        }
    }
    if let Some(laid) = &layout {
        give_field_layouts(result, laid, context);
    }
    let id = push_value(
        call,
        ty,
        width,
        ProcessValueKind::InlineCall {
            operand: result,
            source: Box::new(crate::ir::ProcessValueInline {
                name,
                function: function.span,
                call,
                result_span,
                result_layout: process_binding_layout(
                    function.ret.as_ref(),
                    function.span,
                    result,
                    process,
                    context,
                ),
                aggregate: None,
                branches,
                parameters,
                locals,
            }),
        },
        context,
    );
    context.process_ir.value_layouts[id.0 as usize] = layout;
    Some(id)
}

/// `value` as a `ty`: narrowed to a sized array's width, otherwise relabelled
/// with the type at its own width. Unchanged when it already has that type.
fn retype(
    value: ProcessValueId,
    ty: &crate::types::Ty,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let current = context.process_ir.values[value.0 as usize].ty.clone();
    if current.as_ref() == Some(ty) {
        return value;
    }
    let key = |ty: &crate::types::Ty| process_type_identity(ty, context);
    if current.as_ref().and_then(key).is_some() && current.as_ref().and_then(key) == key(ty) {
        return value;
    }
    if matches!(ty, crate::types::Ty::Array { len, .. } if *len > 0) {
        return narrow_to_type(value, Some(ty), context);
    }
    let process_value = &context.process_ir.values[value.0 as usize];
    let (span, width) = (process_value.span, process_value.bit_width);
    let retyped = push_value(
        span,
        Some(ty.clone()),
        width,
        ProcessValueKind::RawResize { operand: value },
        context,
    );
    if let Some(layout) = process_value_source_layout(value, context.process_ir).cloned() {
        context.process_ir.value_layouts[retyped.0 as usize] = Some(layout);
    }
    retyped
}

/// The caller operand that determines a generic function's return type and
/// layout. Value expressions and CFG inlines share the same inference rule.
/// The layout of a call's `-> Option<T>` with `T` bound by the argument
/// passed for a parameter written `T` (`Some(x)`, `wrap(3)`), else by the
/// receiver: a `Vec`'s element, or a generic struct's argument of that name
/// (`V` of a `BTreeMap<integer, Char>`). A generic struct's `Ty` drops its
/// arguments, so the result is laid out here.
// ponytail: matches the impl's parameters to the struct's by name, as std
// writes them (`impl<T> VecDeque<T>`); carry the impl's binder if a
// renamed one ever matters.
fn applied_return_layout(
    function: &ast::FnDecl,
    receiver: Option<ProcessValueId>,
    arguments: &[ProcessValueId],
    span: crate::diag::Span,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<crate::ir::SourceLayout> {
    let applied = applied_return_type(function, receiver, arguments, process, context)?;
    struct_layout_with_arguments(&applied, span, context)
}

/// A call's written `-> Option<T>` as a type, its parameters bound as
/// [`applied_return_layout`] binds them: `Option<integer>`.
fn applied_return_type(
    function: &ast::FnDecl,
    receiver: Option<ProcessValueId>,
    arguments: &[ProcessValueId],
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    let declarations = context.functions.declarations();
    let declared = declarations.normalize_type(function.ret.as_ref()?)?;
    let ast::Type::Generic { base, args, .. } = declared.as_ref() else {
        return None;
    };
    let definition = declarations.scalar_type_id(base)?;
    if context.resolved.lang("vec") == Some(definition) {
        return None;
    }
    let type_of = |ty: &ast::Type| {
        if let ast::Type::Path(path) = ty {
            if let Some(id) = context.resolved.resolved(path.span) {
                let bound = function
                    .params
                    .iter()
                    .filter(|parameter| !parameter.is_self)
                    .zip(arguments)
                    .find(|(parameter, _)| {
                        matches!(parameter.ty.as_ref(), Some(ast::Type::Path(written))
                            if context.resolved.resolved(written.span) == Some(id))
                    })
                    .and_then(|(_, argument)| process_value_type(*argument, context))
                    .filter(|ty| is_concrete_type(ty, context));
                if let Some(ty) = bound
                    .or_else(|| receiver_type_argument(receiver?, path, function, process, context))
                {
                    return ty;
                }
            }
        }
        process_declared_type(ty, context).unwrap_or(crate::types::Ty::Error)
    };
    let value_of = |value: &ast::Expr, ty: &ast::Type| {
        if let ast::Expr::Path(path) = value {
            if let Some(crate::types::TypeArgument::Value(Some(value))) =
                receiver.and_then(|receiver| receiver_argument(receiver, path, function, context))
            {
                return Some(value.value().clone());
            }
        }
        crate::ir::lower_helpers::eval_type_argument(
            value,
            ty,
            context.parameters,
            context.functions,
        )
    };
    let applied = crate::types::nominal_application(
        definition,
        Some(args),
        declarations,
        &context.typed.enum_values,
        type_of,
        value_of,
    );
    (!matches!(applied, crate::types::Ty::Error)).then_some(applied)
}

/// `ty` with a generic struct's dropped arguments restored from the call
/// (`Option` of `v.last()` is `Option<integer>`), so a method on the
/// result (`.unwrap()`) can bind its `T`.
fn with_applied_arguments(
    ty: Option<crate::types::Ty>,
    function: &ast::FnDecl,
    receiver: Option<ProcessValueId>,
    arguments: &[ProcessValueId],
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    match ty {
        Some(crate::types::Ty::Named(definition, None)) => {
            applied_return_type(function, receiver, arguments, process, context)
                .filter(|applied| {
                    matches!(applied, crate::types::Ty::Named(applied, _) if *applied == definition)
                })
                .or(Some(crate::types::Ty::named(definition)))
        }
        ty => ty,
    }
}

/// Look through the original impl target when its binders rename the owner's.
fn receiver_argument(
    receiver: ProcessValueId,
    parameter: &ast::Path,
    function: &ast::FnDecl,
    context: &LoweringContext<'_>,
) -> Option<crate::types::TypeArgument> {
    let parameter = context.resolved.resolved(parameter.span)?;
    let crate::types::Ty::Named(owner, Some(arguments)) = process_value_type(receiver, context)?
    else {
        return None;
    };
    if let Some((_, argument)) = arguments.iter().find(|(id, _)| *id == parameter) {
        return Some(argument.clone());
    }
    let declarations = context.functions.declarations();
    let implementation = context.functions.owner(function)?;
    let target = declarations.normalize_type(&implementation.target)?;
    let ast::Type::Generic { base, args, .. } = target.as_ref() else {
        return None;
    };
    if declarations.scalar_type_id(base) != Some(owner) {
        return None;
    }
    let applied = declarations
        .arguments(declarations.layout_params(owner)?, args)
        .ok()?;
    arguments.iter().find_map(|(id, argument)| {
        let path = match (applied.type_argument(*id), applied.value(*id)) {
            (Some(ast::Type::Path(path)), _) | (_, Some(ast::Expr::Path(path))) => path,
            _ => return None,
        };
        (context.resolved.resolved(path.span) == Some(parameter)).then(|| argument.clone())
    })
}

fn receiver_type_argument(
    receiver: ProcessValueId,
    parameter: &ast::Path,
    function: &ast::FnDecl,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<crate::types::Ty> {
    match receiver_argument(receiver, parameter, function, context) {
        Some(crate::types::TypeArgument::Type(ty)) if is_concrete_type(&ty, context) => Some(ty),
        _ => store_element_type(receiver, process, context),
    }
}

/// The generic struct a function is written to return (`Option` of
/// `-> Option<T>`): its result is that type, whatever its caller expects.
fn declared_generic_struct(
    function: &ast::FnDecl,
    context: &LoweringContext<'_>,
) -> Option<crate::resolve::DefId> {
    let declarations = context.functions.declarations();
    let declared = declarations.normalize_type(function.ret.as_ref()?)?;
    let ast::Type::Generic { base, .. } = declared.as_ref() else {
        return None;
    };
    let definition = declarations.scalar_type_id(base)?;
    (context.resolved.lang("vec") != Some(definition)
        && context.resolved.kind_of(definition) == Some(crate::resolve::DefKind::Struct))
    .then_some(definition)
}

/// Lay out a struct literal's nested literals from `layout`'s fields: the
/// variant struct inside a payload enum's constructor (`Result__Ok<T> {
/// .v0 = v }`) has no arguments of its own to be laid out from.
fn give_field_layouts(
    value: ProcessValueId,
    layout: &SourceLayout,
    context: &mut LoweringContext<'_>,
) {
    let (ProcessValueKind::Construct { fields, .. }, LayoutKind::Struct { fields: laid, .. }) = (
        &context.process_ir.values[value.0 as usize].kind,
        &layout.kind,
    ) else {
        return;
    };
    let nested: Vec<(ProcessValueId, SourceLayout)> = fields
        .iter()
        .filter_map(|field| {
            let name = field.name.as_ref()?;
            let value = field.value?;
            let field_layout = laid.iter().find(|candidate| &candidate.name == name)?;
            Some((value, field_layout.layout.clone()))
        })
        .collect();
    for (value, field_layout) in nested {
        let node = &context.process_ir.values[value.0 as usize];
        if !matches!(node.kind, ProcessValueKind::Construct { .. })
            || context.process_ir.value_layouts[value.0 as usize].is_some()
        {
            continue;
        }
        context.process_ir.values[value.0 as usize].bit_width = field_layout.packed_width();
        context.process_ir.value_layouts[value.0 as usize] = Some(field_layout.clone());
        give_field_layouts(value, &field_layout, context);
    }
}

fn generic_return_argument(
    function: &ast::FnDecl,
    arguments: &[ProcessValueId],
) -> Option<ProcessValueId> {
    let generic_name = |ty: &ast::Type| match ty {
        ast::Type::Path(path) if path.segments.len() == 1 => {
            let name = &path.segments[0].text;
            (function.generics.params.iter())
                .any(|param| &param.name.text == name)
                .then(|| name.clone())
        }
        _ => None,
    };
    function
        .ret
        .as_ref()
        .and_then(generic_name)
        .and_then(|name| {
            function
                .params
                .iter()
                .filter(|parameter| !parameter.is_self)
                .zip(arguments)
                .find(|(parameter, _)| {
                    parameter.ty.as_ref().and_then(generic_name).as_deref() == Some(name.as_str())
                })
                .map(|(_, argument)| *argument)
        })
}

/// Materialize one source-array operand as element projections in its written
/// order. Array layout keeps labels and direction even though checked `Ty`
/// intentionally records only the element count.
fn process_array_elements(
    value: ProcessValueId,
    ty: &crate::types::Ty,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> Option<Vec<ProcessValueId>> {
    let crate::types::Ty::Array {
        elem,
        len,
        family: None,
        ..
    } = ty
    else {
        return None;
    };
    // A choice between arrays (`if c { b } else { [..] }`), whose arms are
    // laid out apart: its elements are the choices between theirs, by
    // position.
    if process_value_source_layout(value, context.process_ir).is_none() {
        if let Some(ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        }) = context
            .process_ir
            .values
            .get(value.0 as usize)
            .map(|value| value.kind.clone())
        {
            let then_elements = process_array_elements(then_value, ty, span, context)?;
            let else_elements = process_array_elements(else_value, ty, span, context)?;
            return then_elements
                .into_iter()
                .zip(else_elements)
                .map(|(then_value, else_value)| {
                    let width = context
                        .process_ir
                        .values
                        .get(then_value.0 as usize)?
                        .bit_width;
                    Some(push_value(
                        span,
                        Some((**elem).clone()),
                        width,
                        ProcessValueKind::Select {
                            condition,
                            then_value,
                            else_value,
                        },
                        context,
                    ))
                })
                .collect();
        }
    }
    // A group of signals keeps the layout its leaves' declaration has, for
    // its elements' own reads to find.
    if process_value_source_layout(value, context.process_ir).is_none() {
        if let Some(layout) = signal_group_layout(value, context) {
            context.process_ir.value_layouts[value.0 as usize] = Some(layout);
        }
    }
    let (range, element_width) = {
        let layout = process_value_source_layout(value, context.process_ir)?;
        let (range, element_width) = match &layout.kind {
            LayoutKind::Array {
                range: Some(range),
                element,
            } => (*range, element.packed_width()?),
            // An array of vectors or structs: an element is its value, not
            // its field.
            LayoutKind::Packed {
                range: Some(range),
                element: Some(element),
                ..
            } => (*range, element.packed_width()?),
            LayoutKind::Packed {
                range: Some(range),
                width,
                ..
            } => (*range, width.checked_div(*len)?),
            _ => return None,
        };
        if u32::try_from(range.len()?).ok()? != *len {
            return None;
        }
        (range, element_width)
    };

    let mut elements = Vec::with_capacity(usize::try_from(*len).ok()?);
    let mut label = range.left;
    for position in 0..*len {
        let index = push_value(
            span,
            Some(crate::types::Ty::Integer),
            Some(64),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![label as u64])),
            context,
        );
        elements.push(push_value(
            span,
            Some((**elem).clone()),
            Some(element_width),
            ProcessValueKind::Index { base: value, index },
            context,
        ));
        if position + 1 != *len {
            label = if range.ascending() {
                label.checked_add(1)?
            } else {
                label.checked_sub(1)?
            };
        }
    }
    Some(elements)
}

/// Rebuild element-wise operator results as one canonical source array. The
/// consumer supplies its concrete recursive layout, so identical element
/// counts with different written ranges do not lose their direction here.
fn push_process_array(
    span: crate::diag::Span,
    ty: crate::types::Ty,
    elements: Vec<ProcessValueId>,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let width = elements.iter().try_fold(0u32, |total, element| {
        total.checked_add(
            context
                .process_ir
                .values
                .get(element.0 as usize)?
                .bit_width?,
        )
    })?;
    Some(push_value(
        span,
        Some(ty),
        Some(width),
        ProcessValueKind::Array(elements),
        context,
    ))
}

/// A literal with no type of its own, the elements of an array literal
/// included: it takes the type its context gives it.
fn literal_expression(expression: &ast::Expr) -> bool {
    match expression {
        ast::Expr::Int { .. }
        | ast::Expr::BitStrLit { .. }
        | ast::Expr::CharLit { .. }
        | ast::Expr::StrLit { .. } => true,
        ast::Expr::Array { elems, .. } => elems.iter().all(literal_expression),
        _ => false,
    }
}

/// Retain a failed source-declared lowering as an explicit unsupported value
/// rather than silently falling back to a packed primitive with different
/// semantics.
fn unsupported_process_value(
    span: crate::diag::Span,
    ty: Option<&crate::types::Ty>,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    push_value(span, ty.cloned(), None, ProcessValueKind::Invalid, context)
}

/// Expand a source-declared blanket binary array operator by position, then
/// inline the concrete element implementation selected by its nominal type.
#[allow(clippy::too_many_arguments)]
fn inline_process_array_binary_operator(
    symbol: &str,
    lhs: &ast::Expr,
    rhs: &ast::Expr,
    left_type: &crate::types::Ty,
    right_type: &crate::types::Ty,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    if !context.functions.has_blanket_array_operator(symbol, 1) {
        return None;
    }
    let (
        crate::types::Ty::Array {
            len: left_len,
            family: None,
            ..
        },
        crate::types::Ty::Array {
            len: right_len,
            family: None,
            ..
        },
    ) = (left_type, right_type)
    else {
        return None;
    };
    if left_len != right_len {
        return None;
    }
    let span = ast::expr_span(lhs);
    let left = value_ref_with_type(lhs, process, context, Some(left_type));
    let right = value_ref_with_type(rhs, process, context, Some(right_type));
    let result_type = return_type
        .filter(|ty| matches!(ty, crate::types::Ty::Array { family: None, .. }))
        .unwrap_or(left_type);
    let result_type = result_type.clone();
    process_array_operator_values(
        symbol,
        &[left, right],
        &[left_type, right_type],
        &result_type,
        span,
        process,
        context,
    )
}

/// `symbol` applied to the arrays `operands`, of `types`, element by
/// element: through its table, or each element's own implementation inlined,
/// or, for an element that is an array in turn, its elements'.
fn process_array_operator_values(
    symbol: &str,
    operands: &[ProcessValueId],
    types: &[&crate::types::Ty],
    result_type: &crate::types::Ty,
    span: crate::diag::Span,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    if let Some(table) = process_array_operator_table(symbol, operands, result_type, span, context)
    {
        return Some(table);
    }
    let elements = (types.iter())
        .map(|ty| match ty {
            crate::types::Ty::Array {
                elem, family: None, ..
            } => Some(elem.as_ref()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let (&first, _) = elements.split_first()?;
    let nested = matches!(first, crate::types::Ty::Array { family: None, len, .. } if *len > 0);
    let function = match (nested, elements.as_slice()) {
        (true, _) => None,
        (false, [operand]) => {
            let owner = process_impl_owner(operand, context)?;
            Some(context.functions.select_unary_operator(symbol, owner)?)
        }
        (false, [left, right]) => {
            let owner = process_impl_owner(left, context)?;
            let input = process_operator_input(right, context)?;
            Some(
                context
                    .functions
                    .select_binary_operator(symbol, owner, Some(&input))?,
            )
        }
        _ => return None,
    };
    if function.is_some_and(|selected| {
        !context.functions.blanket_operator_accepts(
            symbol,
            operands.len() - 1,
            selected.implementation,
        )
    }) {
        return None;
    }
    let split = (operands.iter().zip(types))
        .map(|(operand, ty)| process_array_elements(*operand, ty, span, context))
        .collect::<Option<Vec<_>>>()?;
    let count = split.first()?.len();
    if split.iter().any(|operand| operand.len() != count) {
        return None;
    }
    let result_element = match result_type {
        crate::types::Ty::Array {
            elem, family: None, ..
        } => elem.as_ref().clone(),
        _ => first.clone(),
    };
    let mut results = Vec::with_capacity(count);
    for position in 0..count {
        let at = split
            .iter()
            .map(|operand| operand[position])
            .collect::<Vec<_>>();
        results.push(match function {
            None => process_array_operator_values(
                symbol,
                &at,
                &elements,
                &result_element,
                span,
                process,
                context,
            )?,
            Some(selected) => inline_selected_function(
                FunctionInstance::operator(selected),
                span,
                Some(at[0]),
                &at[1..],
                process,
                context,
                Some(first),
            )?,
        });
    }
    push_process_array(span, result_type.clone(), results, context)
}

/// Unary counterpart of [`inline_process_array_binary_operator`].
fn inline_process_array_unary_operator(
    symbol: &str,
    rhs: &ast::Expr,
    operand_type: &crate::types::Ty,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    if !context.functions.has_blanket_array_operator(symbol, 0) {
        return None;
    }
    if !matches!(operand_type, crate::types::Ty::Array { family: None, .. }) {
        return None;
    }
    let span = ast::expr_span(rhs);
    let operand = value_ref_with_type(rhs, process, context, Some(operand_type));
    let result_type = return_type
        .filter(|ty| matches!(ty, crate::types::Ty::Array { family: None, .. }))
        .unwrap_or(operand_type);
    let result_type = result_type.clone();
    process_array_operator_values(
        symbol,
        &[operand],
        &[operand_type],
        &result_type,
        span,
        process,
        context,
    )
}

/// Plane operations as process values of `width` bits: the testbench
/// engine's side of [`logic_planes`](crate::ir::logic_planes), as the value
/// arena's is hardware's.
struct ProcessPlanes<'c, 'a> {
    context: &'c mut LoweringContext<'a>,
    width: u32,
    span: crate::diag::Span,
}

impl ProcessPlanes<'_, '_> {
    fn push(&mut self, width: u32, kind: ProcessValueKind) -> ProcessValueId {
        let ty = Some(crate::types::Ty::Integer);
        push_value(self.span, ty, Some(width), kind, self.context)
    }

    fn binary(
        &mut self,
        operation: ProcessBinaryOp,
        left: ProcessValueId,
        right: ProcessValueId,
    ) -> ProcessValueId {
        let kind = ProcessValueKind::Binary {
            operation,
            left,
            right,
        };
        self.push(self.width, kind)
    }

    fn shift(
        &mut self,
        operation: ProcessBinaryOp,
        value: ProcessValueId,
        amount: u32,
    ) -> ProcessValueId {
        let amount = ProcessNumber::Integer(vec![u64::from(amount)]);
        let amount = self.push(64, ProcessValueKind::Number(amount));
        self.binary(operation, value, amount)
    }
}

impl crate::ir::logic_planes::PlaneOps for ProcessPlanes<'_, '_> {
    type Value = ProcessValueId;

    fn fit(&mut self, value: &ProcessValueId) -> ProcessValueId {
        let node = &self.context.process_ir.values[value.0 as usize];
        if node.bit_width == Some(self.width) && node.ty == Some(crate::types::Ty::Integer) {
            return *value;
        }
        self.push(self.width, ProcessValueKind::RawResize { operand: *value })
    }

    fn constant(&mut self, words: Vec<u64>) -> ProcessValueId {
        let words = ProcessNumber::Integer(words);
        self.push(self.width, ProcessValueKind::Number(words))
    }

    fn words(&self, value: &ProcessValueId) -> Option<Vec<u64>> {
        match &self.context.process_ir.values.get(value.0 as usize)?.kind {
            ProcessValueKind::Number(ProcessNumber::Integer(words)) => Some(words.clone()),
            _ => None,
        }
    }

    fn and(&mut self, left: &ProcessValueId, right: &ProcessValueId) -> ProcessValueId {
        self.binary(ProcessBinaryOp::And, *left, *right)
    }

    fn or(&mut self, left: &ProcessValueId, right: &ProcessValueId) -> ProcessValueId {
        self.binary(ProcessBinaryOp::Or, *left, *right)
    }

    fn xor(&mut self, left: &ProcessValueId, right: &ProcessValueId) -> ProcessValueId {
        self.binary(ProcessBinaryOp::Xor, *left, *right)
    }

    fn shl(&mut self, value: &ProcessValueId, amount: u32) -> ProcessValueId {
        let value = self.fit(value);
        self.shift(ProcessBinaryOp::Shl, value, amount)
    }

    fn shr(&mut self, value: &ProcessValueId, amount: u32) -> ProcessValueId {
        self.shift(ProcessBinaryOp::Shr, *value, amount)
    }
}

/// `symbol` on all elements of arrays at once, through the table their
/// enum's impl of it folds to, as hardware applies it: each bit of a
/// result's code is one sum of products over the bits of its operands'
/// codes, interleaved as the array keeps them. `None` where the enum has no
/// table for it, the impl it selects is not the one the table comes from,
/// or an operand keeps its codes otherwise.
fn process_array_operator_table(
    symbol: &str,
    operands: &[ProcessValueId],
    result_type: &crate::types::Ty,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    use crate::ir::logic_planes::{self, every_code, ArrayCodes, Elementwise};
    let design = context.design;
    let target = process_layout_for_type(result_type, span, context)?;
    let layout = ArrayCodes::of(&target, &design.logic_encodings)?;
    let encoding = design.logic_encodings.get(&layout.element)?;
    let mut stored = &target;
    while let Some(element) = stored.composite_element() {
        stored = element;
    }
    let element = packed_element_type(stored, context.functions)?;
    let input = process_operator_input(&element, context)?;
    let element = process_impl_owner(&element, context)?;
    let chosen = match operands.len() {
        1 => context.functions.select_unary_operator(symbol, element),
        _ => (context.functions).select_binary_operator(symbol, element, Some(&input)),
    };
    let chosen = chosen.map(|chosen| chosen.function);
    let tabled = context.functions.tabled_operator(symbol, element);
    let same = chosen
        .zip(tabled)
        .is_some_and(|(chosen, tabled)| std::ptr::eq(chosen, tabled));
    if symbol == "resolve" || !same {
        return None;
    }
    for &operand in operands {
        let kept = process_value_source_layout(operand, context.process_ir)?;
        if ArrayCodes::of(kept, &design.logic_encodings).as_ref() != Some(&layout) {
            return None;
        }
    }
    let input = |operand: ProcessValueId| Elementwise::input(operand, every_code(encoding));
    let expression = match *operands {
        [operand] => Elementwise::unary(encoding.unary_ops.get(symbol)?, &input(operand)),
        [left, right] => {
            let table = encoding.binary_ops.get(symbol)?;
            let operands = [&input(left), &input(right)];
            Elementwise::binary(table, operands, [left, right], encoding)
        }
        _ => return None,
    };
    let inputs: Vec<ProcessValueId> = expression.inputs().copied().collect();
    let inputs: Vec<&ProcessValueId> = inputs.iter().collect();
    let mut planes = ProcessPlanes {
        context,
        width: layout.width,
        span,
    };
    let codes =
        logic_planes::interleaved_codes(&mut planes, &expression, &inputs, &layout.interleaved())?;
    let codes = ProcessValueKind::RawResize { operand: codes };
    let result = Some(result_type.clone());
    let result = push_value(span, result, Some(layout.width), codes, context);
    // Kept as its type lays it out, for what reads its elements.
    if let Some(kept) = context.process_ir.value_layouts.get_mut(result.0 as usize) {
        *kept = Some(target);
    }
    Some(result)
}

/// Inline a binary operator's selected source trait-method body. Symbols remain
/// frontend metadata only: a successful inline leaves ordinary Process value
/// nodes, while a recursion guard deliberately falls through to the primitive
/// node used inside std wrappers such as `unsigned + unsigned`.
fn inline_process_binary_operator(
    operator: &ast::BinOp,
    lhs: &ast::Expr,
    rhs: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let right_type = operand_type(rhs, process, context);
    // A literal on the left takes the right operand's type, as one on the
    // right takes the left's: `255 xor a`, and `102 / (c and c)`, which
    // otherwise divided as unsigned kernel words.
    let literal_left = matches!(lhs, ast::Expr::Int { .. })
        && matches!(
            right_type,
            Some(crate::types::Ty::Array {
                family: Some(_),
                ..
            })
        );
    // A character literal beside an enum is that enum's variant: `u and
    // '1'` found no `And<Char>` for `Logic` and fell back to raw
    // discriminant arithmetic, `'U' and '1'` giving `'0'` (#190).
    let named = |ty: &Option<crate::types::Ty>| matches!(ty, Some(crate::types::Ty::Named(..)));
    let char_left = matches!(lhs, ast::Expr::CharLit { .. }) && named(&right_type);
    let left_type = match operand_type(lhs, process, context) {
        Some(crate::types::Ty::Integer) | None if literal_left => right_type.clone()?,
        _ if char_left => right_type.clone()?,
        left => left?,
    };
    // So does a string or array literal beside an array or vector, as in
    // hardware. `m and ["1111", "1XZ0"]` on `[unsigned<4>; 2]` kept the
    // checker's `[[Char; 4]; 2]`, found no element operator, and did not
    // lower; `u == "1010"` on `unsigned<4>` compared characters and was false.
    let text_literal_right = matches!(rhs, ast::Expr::Array { .. } | ast::Expr::StrLit { .. })
        && literal_expression(rhs)
        && matches!(left_type, crate::types::Ty::Array { .. });
    let right_type = if (matches!(rhs, ast::Expr::CharLit { .. })
        && named(&Some(left_type.clone())))
        || text_literal_right
    {
        Some(left_type.clone())
    } else {
        right_type
    };
    let symbol = crate::syntax::pretty::bin_op(operator);
    if let Some(value) = inline_process_comparison(
        operator,
        lhs,
        rhs,
        &left_type,
        right_type.as_ref(),
        process,
        context,
    ) {
        return Some(value);
    }
    if crate::syntax::ast::is_comparison_operator(symbol) {
        return None;
    }
    if matches!(left_type, crate::types::Ty::Array { family: None, .. })
        && right_type
            .as_ref()
            .is_some_and(|ty| matches!(ty, crate::types::Ty::Array { family: None, .. }))
        && context.functions.has_blanket_array_operator(symbol, 1)
    {
        let first_value = context.process_ir.values.len();
        let result = inline_process_array_binary_operator(
            symbol,
            lhs,
            rhs,
            &left_type,
            right_type.as_ref()?,
            process,
            context,
            return_type,
        );
        if result.is_none() {
            truncate_process_values(context, first_value);
        }
        return Some(result.unwrap_or_else(|| {
            unsupported_process_value(ast::expr_span(lhs), return_type, context)
        }));
    }
    let owner = process_impl_owner(&left_type, context)?;
    let input = right_type
        .as_ref()
        .and_then(|ty| process_operator_input(ty, context));
    let selected = context
        .functions
        .select_binary_operator(symbol, owner, input.as_ref())?;
    let function = selected.function;

    let first_value = context.process_ir.values.len();
    let left = value_ref_with_type(lhs, process, context, Some(&left_type));
    // A literal receiver (`255 xor a`) has no declaration to give it a
    // layout, and the operator's body reads its elements.
    if literal_left && context.process_ir.value_layouts[left.0 as usize].is_none() {
        let layout = process_layout_for_type(&left_type, ast::expr_span(lhs), context);
        context.process_ir.value_layouts[left.0 as usize] = layout;
    }
    // A width-generic operand (`x: signed` in a function) has its argument's
    // width. A literal on the other side takes that one: typed as the bare
    // family, `x - 1` read `1` as a one-bit signed, which is -1.
    let left_type = match (&left_type, process_value_type(left, context)) {
        (
            crate::types::Ty::Array { len: 0, .. },
            Some(concrete @ crate::types::Ty::Array { len, .. }),
        ) if len > 0 => concrete,
        _ => left_type,
    };
    // Operator selection lets a kernel integer adopt the receiver family.
    // Bind the value under that same contextual type: source implementations
    // legitimately inspect `rhs'length`, and keeping a literal/expression as
    // an unbounded integer here would make the selected `signed<N>` contract
    // disappear between overload resolution and body inlining.
    // Not where the selected impl declares the operand `integer`
    // (`impl Add<integer, Complex> for Complex`): `z + 2` bound `2` as a
    // `Complex`.
    let declared_integer = function
        .params
        .iter()
        .find(|parameter| !parameter.is_self)
        .and_then(|parameter| parameter.ty.as_ref())
        .and_then(|ty| context.functions.normalize_type(ty))
        .is_some_and(|ty| {
            context.functions.type_head_id(&ty).is_some()
                && context.functions.type_head_id(&ty) == context.resolved.builtin("integer")
        });
    let right_context = if matches!(right_type, Some(crate::types::Ty::Integer))
        && !matches!(left_type, crate::types::Ty::Integer)
        && !declared_integer
    {
        Some(&left_type)
    } else {
        right_type.as_ref().or(Some(&left_type))
    };
    let right = value_ref_with_type(rhs, process, context, right_context);
    let operands_end = context.process_ir.values.len();
    // An operator declared to return its own type (`-> float`, `-> Self`)
    // returns the left operand's, also where the checker recorded none (an
    // argument of a conversion): `float`'s bodies compute in kernel words,
    // and that word's type must not stand in for the format.
    let own_type = process_type_owner(&left_type, context)
        .is_some_and(|owner| context.functions.returns_owner(function, owner));
    let return_type = return_type.or(own_type.then_some(&left_type));
    let instance = FunctionInstance::operator(selected);
    let result = inline_selected_function(
        instance,
        ast::expr_span(lhs),
        Some(left),
        &[right],
        process,
        context,
        return_type,
    );
    if result.is_none() {
        // A statement-bodied aggregate overload is an ordinary source call.
        // A fallback primitive would multiply or add the packed representation
        // instead. Numeric wrappers still fall through to kernel operations.
        if function.body.is_some()
            && operand_source_layout(left, process, context)
                .is_some_and(|layout| matches!(layout.kind, LayoutKind::Struct { .. }))
        {
            truncate_process_values(context, operands_end);
            let span = ast::expr_span(lhs).to(ast::expr_span(rhs));
            let callee = push_value(
                span,
                None,
                None,
                ProcessValueKind::Field {
                    base: left,
                    field: function.name.text.clone(),
                },
                context,
            );
            let layout =
                return_type.and_then(|ty| process_aggregate_layout_for_type(ty, span, context));
            let width = layout.as_ref().and_then(SourceLayout::field_width);
            let call = push_value(
                span,
                return_type.cloned(),
                width,
                ProcessValueKind::Call {
                    callee,
                    type_arguments: Vec::new(),
                    arguments: vec![right],
                    bang: false,
                },
                context,
            );
            if layout.is_some() {
                context.process_ir.value_layouts[call.0 as usize] = layout;
            }
            context.selected_operator_calls.push((call, instance));
            return Some(call);
        }
        truncate_process_values(context, first_value);
    }
    result.map(|result| {
        let result = inherit_receiver_layout(result, left, context);
        label_declared_result(result, function.ret.as_ref(), context);
        result
    })
}

/// An operator impl that writes its result's range (`-> unsigned<6..4>`, or
/// an alias of one) labels the result so: the checked type carries only the
/// width, and `(a clip b)'left` read 0 where hardware read 6 (#144).
fn label_declared_result(
    result: ProcessValueId,
    declared: Option<&ast::Type>,
    context: &mut LoweringContext<'_>,
) {
    let Some(declared) = declared else {
        return;
    };
    let Some(mut layout) = process_value_source_layout(result, context.process_ir).cloned() else {
        return;
    };
    let mut aliases = std::collections::HashSet::new();
    if apply_process_declared_ranges(&mut layout, declared, context, &mut aliases).is_some() {
        context.process_ir.value_layouts[result.0 as usize] = Some(layout);
    }
}

/// A comparison on a type with an `Eq`/`Ord` impl (spec 3.25) calls its
/// method: `a < b` is `a.lt(b)`, `a != b` is `a.ne(b)`, and so on. `None` when
/// the operand type has no such impl, or inside that method's own body, where
/// the comparison is the built-in one.
fn is_runtime_string_ty(ty: &crate::types::Ty, context: &LoweringContext<'_>) -> bool {
    match ty {
        crate::types::Ty::Array {
            elem,
            len: 0,
            family: None,
            ..
        } => matches!(elem.as_ref(), crate::types::Ty::Char),
        crate::types::Ty::Named(def, _) => context.resolved.lang("String") == Some(*def),
        _ => false,
    }
}

/// Whether `ty` (or any element inside it) needs per-element `Eq` / `String`
/// comparison rather than a single packed raw-bit compare (#852).
fn needs_element_eq(ty: &crate::types::Ty, context: &LoweringContext<'_>) -> bool {
    if is_runtime_string_ty(ty, context) {
        return true;
    }
    match ty {
        crate::types::Ty::Tuple(elems) => elems.iter().any(|e| needs_element_eq(e, context)),
        crate::types::Ty::Array {
            elem,
            len,
            family: None,
            ..
        } => {
            if *len == 0 {
                true
            } else {
                needs_element_eq(elem, context)
            }
        }
        crate::types::Ty::Named(..) => process_impl_owner(ty, context).is_some_and(|owner| {
            context
                .functions
                .select_binary_operator("==", owner, process_operator_input(ty, context).as_ref())
                .is_some()
        }),
        _ => false,
    }
}

/// `left == right` (`method` is `eq`) of two runtime arrays, as a call of
/// their type's method: it loops, so it is no value, and the CFG expands it
/// as it does `v.eq(w)`.
fn store_comparison(
    left: ProcessValueId,
    right: ProcessValueId,
    method: &str,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let callee = push_value(
        span,
        None,
        None,
        ProcessValueKind::Field {
            base: left,
            field: method.to_string(),
        },
        context,
    );
    push_value(
        span,
        bool_type(context.resolved),
        Some(1),
        ProcessValueKind::Call {
            callee,
            type_arguments: Vec::new(),
            arguments: vec![right],
            bang: false,
        },
        context,
    )
}

/// Compare two already-lowered values of type `ty` for equality, dispatching
/// element-by-element for tuples and fixed arrays containing `Eq` structs or
/// `String`s (#852).
fn compare_values_eq(
    left: ProcessValueId,
    right: ProcessValueId,
    ty: &crate::types::Ty,
    span: crate::diag::Span,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let bool_ty = bool_type(context.resolved);
    if is_runtime_string_ty(ty, context) {
        return Some(push_value(
            span,
            bool_ty,
            Some(1),
            ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::StringEquals,
                arguments: vec![left, right],
            },
            context,
        ));
    }
    if runtime_array_element(Some(ty)).is_some() {
        return Some(store_comparison(left, right, "eq", span, context));
    }
    match ty {
        crate::types::Ty::Tuple(elems) if !elems.is_empty() => {
            let mut acc: Option<ProcessValueId> = None;
            for (k, elem_ty) in elems.iter().enumerate() {
                let field_name = k.to_string();
                let elem_layout = process_value_source_layout(left, context.process_ir)
                    .and_then(|layout| match &layout.kind {
                        LayoutKind::Struct { fields, .. } => fields
                            .iter()
                            .find(|f| f.name == field_name)
                            .map(|f| f.layout.clone()),
                        _ => None,
                    })
                    .or_else(|| process_layout_for_type(elem_ty, span, context));
                let elem_width = elem_layout
                    .as_ref()
                    .and_then(SourceLayout::packed_width)
                    .or_else(|| runtime_handle_width(elem_layout.as_ref()))
                    .or_else(|| elem_ty.bit_width());
                let l_elem = push_value(
                    span,
                    Some(elem_ty.clone()),
                    elem_width,
                    ProcessValueKind::Field {
                        base: left,
                        field: field_name.clone(),
                    },
                    context,
                );
                let r_elem = push_value(
                    span,
                    Some(elem_ty.clone()),
                    elem_width,
                    ProcessValueKind::Field {
                        base: right,
                        field: field_name,
                    },
                    context,
                );
                if let Some(layout) = elem_layout {
                    context.process_ir.value_layouts[l_elem.0 as usize] = Some(layout.clone());
                    context.process_ir.value_layouts[r_elem.0 as usize] = Some(layout);
                }
                let cmp = compare_values_eq(l_elem, r_elem, elem_ty, span, process, context)?;
                acc = Some(match acc {
                    Some(prev) => push_value(
                        span,
                        bool_ty.clone(),
                        Some(1),
                        ProcessValueKind::Binary {
                            operation: ProcessBinaryOp::And,
                            left: prev,
                            right: cmp,
                        },
                        context,
                    ),
                    None => cmp,
                });
            }
            acc
        }
        crate::types::Ty::Array {
            elem,
            len,
            family: None,
            low,
        } if *len > 0 && needs_element_eq(elem, context) => {
            let mut acc: Option<ProcessValueId> = None;
            for k in 0..*len {
                let idx_num = *low + i64::from(k);
                let idx_val = push_value(
                    span,
                    Some(crate::types::Ty::Integer),
                    Some(64),
                    ProcessValueKind::Number(ProcessNumber::Integer(vec![idx_num as u64])),
                    context,
                );
                let elem_layout = process_value_source_layout(left, context.process_ir)
                    .and_then(|layout| match &layout.kind {
                        LayoutKind::Array { element, .. } => Some((**element).clone()),
                        _ => None,
                    })
                    .or_else(|| process_layout_for_type(elem, span, context));
                let elem_width = elem_layout
                    .as_ref()
                    .and_then(SourceLayout::packed_width)
                    .or_else(|| runtime_handle_width(elem_layout.as_ref()))
                    .or_else(|| elem.bit_width());
                let l_elem = push_value(
                    span,
                    Some((**elem).clone()),
                    elem_width,
                    ProcessValueKind::Index {
                        base: left,
                        index: idx_val,
                    },
                    context,
                );
                let r_elem = push_value(
                    span,
                    Some((**elem).clone()),
                    elem_width,
                    ProcessValueKind::Index {
                        base: right,
                        index: idx_val,
                    },
                    context,
                );
                if let Some(layout) = elem_layout {
                    context.process_ir.value_layouts[l_elem.0 as usize] = Some(layout.clone());
                    context.process_ir.value_layouts[r_elem.0 as usize] = Some(layout);
                }
                let cmp = compare_values_eq(l_elem, r_elem, elem, span, process, context)?;
                acc = Some(match acc {
                    Some(prev) => push_value(
                        span,
                        bool_ty.clone(),
                        Some(1),
                        ProcessValueKind::Binary {
                            operation: ProcessBinaryOp::And,
                            left: prev,
                            right: cmp,
                        },
                        context,
                    ),
                    None => cmp,
                });
            }
            acc
        }
        crate::types::Ty::Named(..) => {
            if let Some(owner) = process_impl_owner(ty, context) {
                if let Some(function) = context
                    .functions
                    .select_binary_operator(
                        "==",
                        owner,
                        process_operator_input(ty, context).as_ref(),
                    )
                    .map(|selected| selected.function)
                {
                    if !context.active_function(InlineFunctionKey::plain(function)) {
                        if let Some(inlined) = inline_process_function(
                            function,
                            span,
                            Some(left),
                            &[right],
                            process,
                            context,
                            bool_ty.as_ref(),
                        ) {
                            return Some(inlined);
                        }
                    }
                }
            }
            Some(push_value(
                span,
                bool_ty,
                Some(1),
                ProcessValueKind::Binary {
                    operation: ProcessBinaryOp::Eq,
                    left,
                    right,
                },
                context,
            ))
        }
        _ => Some(push_value(
            span,
            bool_ty,
            Some(1),
            ProcessValueKind::Binary {
                operation: ProcessBinaryOp::Eq,
                left,
                right,
            },
            context,
        )),
    }
}

fn inline_process_comparison(
    operator: &ast::BinOp,
    lhs: &ast::Expr,
    rhs: &ast::Expr,
    left_type: &crate::types::Ty,
    right_type: Option<&crate::types::Ty>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let symbol = crate::syntax::pretty::bin_op(operator);
    if !crate::syntax::ast::is_comparison_operator(symbol) {
        return None;
    }
    if matches!(operator, ast::BinOp::Eq | ast::BinOp::Ne)
        && matches!(
            left_type,
            crate::types::Ty::Tuple(_)
                | crate::types::Ty::Array {
                    len: 1..,
                    family: None,
                    ..
                }
        )
        && needs_element_eq(left_type, context)
    {
        let span = ast::expr_span(lhs).to(ast::expr_span(rhs));
        let left = value_ref_with_type(lhs, process, context, Some(left_type));
        let right = value_ref_with_type(rhs, process, context, right_type.or(Some(left_type)));
        let eq = compare_values_eq(left, right, left_type, span, process, context)?;
        if matches!(operator, ast::BinOp::Ne) {
            return Some(push_value(
                span,
                bool_type(context.resolved),
                Some(1),
                ProcessValueKind::Unary {
                    operation: ProcessUnaryOp::Not,
                    operand: eq,
                },
                context,
            ));
        }
        return Some(eq);
    }
    let owner = process_impl_owner(left_type, context)?;
    let input = right_type.and_then(|ty| process_operator_input(ty, context));
    let selected = context
        .functions
        .select_binary_operator(symbol, owner, input.as_ref())?;
    let store = runtime_array_element(Some(left_type)).is_some();
    if !store && context.active_function(FunctionInstance::operator(selected).key()) {
        return None;
    }
    let first_value = context.process_ir.values.len();
    let left = value_ref_with_type(lhs, process, context, Some(left_type));
    // A method result's checked type is unsized (`-> signed`), but its value
    // carries the receiver's sized type; a literal on the right needs that
    // width to read as the same format.
    let sized_left = context.process_ir.values[left.0 as usize].ty.clone();
    let left_type = match (left_type, &sized_left) {
        (
            crate::types::Ty::Array { len: 0, .. },
            Some(sized @ crate::types::Ty::Array { len, .. }),
        ) if *len > 0 => sized,
        _ => left_type,
    };
    let right_context = if matches!(right_type, Some(crate::types::Ty::Integer))
        && !matches!(left_type, crate::types::Ty::Integer)
    {
        Some(left_type)
    } else {
        right_type.or(Some(left_type))
    };
    let right = value_ref_with_type(rhs, process, context, right_context);
    // An operand computed wider than its type (`min - 1` on `signed<8>`)
    // wraps to the type first, as the built-in comparison would.
    let left = narrow_to_type(left, Some(left_type), context);
    let right = narrow_to_type(right, right_context, context);
    let result = inline_selected_function(
        FunctionInstance::operator(selected),
        ast::expr_span(lhs),
        Some(left),
        &[right],
        process,
        context,
        bool_type(context.resolved).as_ref(),
    );
    if result.is_none() {
        truncate_process_values(context, first_value);
        // A runtime array's comparison (std's `Vec` `eq`) loops, so it is no
        // value expansion: it is a call, which the CFG expands as it does
        // `v.eq(w)`.
        // Text compares built in (`String`'s `Eq` defers to it).
        if matches!(
            left_type,
            crate::types::Ty::Array {
                elem,
                len: 0,
                family: None,
                ..
            } if !matches!(elem.as_ref(), crate::types::Ty::Char)
        ) {
            let span = ast::expr_span(lhs).to(ast::expr_span(rhs));
            let left = value_ref_with_type(lhs, process, context, Some(left_type));
            let right = value_ref_with_type(rhs, process, context, right_context);
            let method = &selected.function.name.text;
            return Some(store_comparison(left, right, method, span, context));
        }
    }
    // A numeric family compared against a metavalue is false (`!=` true),
    // as hardware marks it: `"01X1" == "0101"` compared value planes only.
    // Not inside an inlined body: an operator impl compares kernel words
    // (`signed`'s sign test), whose wrapped form had no lowering.
    // ponytail: user functions don't get the rule either; marking only
    // operator bodies needs to know which inline frame is an impl's.
    // Only the design's own comparisons, in the process's file: std's
    // operator bodies (a sign test, a float's fields) compare kernel words.
    let own = ast::expr_span(lhs).file == process.span.file;
    // ponytail: an operand holding a call with an unsized result (`s.
    // saturating_sub(100)`, `-> signed`) keeps the plain comparison: the
    // CFG expands that call once, for the inner comparison, and the rule's
    // second reference had no layout to read its companion through. A call
    // with a sized result (`-> unsigned<4>`) takes the rule (#629); giving
    // the unsized one its receiver's layout would retire this.
    // A call with an unsized family result whose width is known (`s.
    // saturating_sub(0)` of a `signed<4>`) is that sized family, laid out
    // as one, so the rule can read its companion (#709).
    for root in [left, right] {
        let mut seen = std::collections::HashSet::new();
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(node) = context.process_ir.values.get(id.0 as usize).cloned() else {
                continue;
            };
            if let (
                ProcessValueKind::Call { .. },
                Some(crate::types::Ty::Array {
                    elem,
                    len: 0,
                    family: Some(family),
                    low,
                }),
                Some(width),
            ) = (&node.kind, &node.ty, node.bit_width)
            {
                let sized = crate::types::Ty::Array {
                    elem: elem.clone(),
                    len: width,
                    family: Some(*family),
                    low: *low,
                };
                let layout = process_value_source_layout(id, context.process_ir)
                    .cloned()
                    .or_else(|| process_layout_for_type(&sized, node.span, context));
                if let (true, Some(layout)) = (width > 0, layout) {
                    context.process_ir.value_layouts[id.0 as usize] = Some(layout);
                    context.process_ir.values[id.0 as usize].ty = Some(sized);
                }
            }
            pending.extend(crate::ir::process_value_dependencies(&node.kind));
        }
    }
    let holds_unsized_call = |root: ProcessValueId| {
        let mut seen = std::collections::HashSet::new();
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(node) = context.process_ir.values.get(id.0 as usize) else {
                continue;
            };
            if matches!(node.kind, ProcessValueKind::Call { .. })
                && !matches!(node.ty, Some(crate::types::Ty::Array { len, .. }) if len > 0)
            {
                return true;
            }
            pending.extend(crate::ir::process_value_dependencies(&node.kind));
        }
        false
    };
    let own = own && !holds_unsized_call(left) && !holds_unsized_call(right);
    let numeric_family = own
        && matches!(left_type, crate::types::Ty::Array { family: Some(family), .. }
        if context.design.array_element_of_family.contains_key(family));
    // The rule reads each operand's companion through its layout; a computed
    // one (`(a or b) != a`) has none of its own.
    if numeric_family {
        for operand in [left, right] {
            // Only the narrowing copy: the operand values themselves are the
            // comparison's receiver and argument too.
            let narrowed = matches!(
                context.process_ir.values[operand.0 as usize].kind,
                ProcessValueKind::RawResize { .. }
            ) && arena_constant_integer(operand, &context.process_ir.values)
                .is_none();
            if narrowed && context.process_ir.value_layouts[operand.0 as usize].is_none() {
                let span = context.process_ir.values[operand.0 as usize].span;
                context.process_ir.value_layouts[operand.0 as usize] =
                    process_layout_for_type(left_type, span, context);
            }
        }
    }
    match result {
        Some(inner) if numeric_family => Some(push_value(
            ast::expr_span(lhs).to(ast::expr_span(rhs)),
            bool_type(context.resolved),
            Some(1),
            ProcessValueKind::MetaCompare {
                not_equal: matches!(operator, ast::BinOp::Ne),
                operands: vec![left, right],
                inner,
            },
            context,
        )),
        other => other,
    }
}

/// A computed `value` truncated to the width of its fixed-width array type;
/// a stored value is unchanged.
fn narrow_to_type(
    value: ProcessValueId,
    ty: Option<&crate::types::Ty>,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let Some(ty @ crate::types::Ty::Array { len, .. }) = ty else {
        return value;
    };
    // A stored value already has its width, and so does a text literal, one
    // character a bit (a resize lost the metavalues of `"10X0"`); a computed
    // one is evaluated in whatever width its consumer asks for, so it is
    // masked here.
    let stored = matches!(
        context
            .process_ir
            .values
            .get(value.0 as usize)
            .map(|value| &value.kind),
        Some(
            ProcessValueKind::Storage(_)
                | ProcessValueKind::StorageState { .. }
                | ProcessValueKind::Local { .. }
                | ProcessValueKind::Signal { .. }
                | ProcessValueKind::String(_)
        )
    );
    if *len == 0 || stored {
        return value;
    }
    let span = context.process_ir.values[value.0 as usize].span;
    let narrowed = push_value(
        span,
        Some(ty.clone()),
        Some(*len),
        ProcessValueKind::RawResize { operand: value },
        context,
    );
    // The source's layout carries over at the declared width only: an
    // `integer` local returned from `-> float` is a word of the float.
    if let Some(layout) = process_value_source_layout(value, context.process_ir)
        .filter(|layout| layout.packed_width().is_none_or(|width| width == *len))
        .cloned()
    {
        context.process_ir.value_layouts[narrowed.0 as usize] = Some(layout);
    }
    narrowed
}

/// An operator that returns its receiver's own type keeps the receiver's
/// format: `a + b` on `ufixed<8, 4>` is a `ufixed<8, 4>`, so a body applied
/// to that result (`(a + b) * c`, reading `self'low`) still finds its index
/// range. Without a layout the result was a bare word with no bounds.
fn inherit_receiver_layout(
    result: ProcessValueId,
    receiver: ProcessValueId,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    if process_value_source_layout(result, context.process_ir).is_some() {
        return result;
    }
    // The same nominal type, sized or not: a product typed `float` takes the
    // format of its `float<32, 23>` operand.
    let same_type = {
        let ty = |id: ProcessValueId| context.process_ir.values.get(id.0 as usize)?.ty.as_ref();
        match (ty(result), ty(receiver)) {
            // One family, by identity, whatever its format.
            (
                Some(crate::types::Ty::Array {
                    family: Some(left), ..
                }),
                Some(crate::types::Ty::Array {
                    family: Some(right),
                    ..
                }),
            ) => left == right,
            (Some(left), Some(right)) => {
                let left = process_type_identity(left, context);
                left.is_some() && left == process_type_identity(right, context)
            }
            _ => false,
        }
    };
    let Some(layout) = process_value_source_layout(receiver, context.process_ir).cloned() else {
        return result;
    };
    // A result the operator declares at a width of its own (`-> unsigned<12>`)
    // has that one, not its receiver's.
    let own_width = match context.process_ir.values[result.0 as usize].ty {
        Some(crate::types::Ty::Array {
            family: Some(_),
            len,
            ..
        }) if len > 0 => layout.packed_width().is_some_and(|width| width != len),
        _ => false,
    };
    if same_type && !own_width {
        // An inlined body can calculate in a wider temporary representation.
        // The returned receiver-format value wraps at its declared width;
        // its intermediate does not acquire that narrower layout by mutation.
        let result = match layout.packed_width() {
            Some(width)
                if context.process_ir.values[result.0 as usize].bit_width != Some(width) =>
            {
                let value = &context.process_ir.values[result.0 as usize];
                push_value(
                    value.span,
                    value.ty.clone(),
                    Some(width),
                    ProcessValueKind::RawResize { operand: result },
                    context,
                )
            }
            _ => result,
        };
        if let Some(slot) = context.process_ir.value_layouts.get_mut(result.0 as usize) {
            *slot = Some(layout);
        }
        return result;
    }
    result
}

/// Unary counterpart of [`inline_process_binary_operator`]. Only a concrete
/// receiver implementation is considered; plain numeric/vector primitives
/// keep their compact native Process operation when no such impl exists.
fn inline_process_unary_operator(
    operator: &ast::UnOp,
    rhs: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    return_type: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let operand_type = operand_type(rhs, process, context)?;
    let symbol = match operator {
        ast::UnOp::Neg => "-",
        ast::UnOp::Not => "not",
        ast::UnOp::Custom { symbol, .. } => symbol.as_str(),
    };
    if matches!(operand_type, crate::types::Ty::Array { family: None, .. })
        && context.functions.has_blanket_array_operator(symbol, 0)
    {
        let first_value = context.process_ir.values.len();
        let result = inline_process_array_unary_operator(
            symbol,
            rhs,
            &operand_type,
            process,
            context,
            return_type,
        );
        if result.is_none() {
            truncate_process_values(context, first_value);
        }
        return Some(result.unwrap_or_else(|| {
            unsupported_process_value(ast::expr_span(rhs), return_type, context)
        }));
    }
    let owner = process_impl_owner(&operand_type, context)?;
    let selected = context.functions.select_unary_operator(symbol, owner)?;

    let first_value = context.process_ir.values.len();
    let operand = value_ref_with_type(rhs, process, context, Some(&operand_type));
    let result = inline_selected_function(
        FunctionInstance::operator(selected),
        ast::expr_span(rhs),
        Some(operand),
        &[],
        process,
        context,
        return_type,
    );
    if result.is_none() {
        truncate_process_values(context, first_value);
    }
    // `(-y).to_real()` reads the operand's format, as a binary result does.
    result.map(|result| inherit_receiver_layout(result, operand, context))
}

/// Evaluate a pure function statement sequence symbolically. `return`, local
/// aliases, and branching cover the expression-shaped Siox functions shared
/// by std and hardware lowering; other statements deliberately leave the call
/// explicit and fail closed in native Process lowering.
fn inline_value_statements(
    statements: &[&Stmt],
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<(ProcessValueId, crate::diag::Span)> {
    let (statement, rest) = statements.split_first()?;
    match *statement {
        // A `static let` is shared state, not a value: the CFG form keeps it.
        Stmt::Let(declaration) if declaration.is_static => None,
        Stmt::Return {
            value: Some(value), ..
        } => {
            let return_type = context.inline_return_types.last().cloned().flatten();
            let span = ast::expr_span(value);
            let value = value_ref_with_type(value, process, context, return_type.as_ref());
            // `return "0UX1";` from a vector function: as a `let` of one, the
            // CFG form gives the literal its companion (#629, #709).
            if matches!(
                &context.process_ir.values[value.0 as usize].kind,
                ProcessValueKind::String(text) if !text.is_empty()
            ) && matches!(
                return_type,
                Some(crate::types::Ty::Array {
                    family: Some(_),
                    ..
                })
            ) {
                return None;
            }
            Some((value, span))
        }
        Stmt::Let(declaration) => {
            let declared = declaration
                .ty
                .as_ref()
                .and_then(|ty| process_declared_type(ty, context));
            let value = value_ref_with_type(
                declaration.value.as_ref()?,
                process,
                context,
                declared.as_ref(),
            );
            // A vector literal holding metavalues (`"0UX1"`) stays a string
            // until a local's layout gives it its companion; as a bare value
            // it had none and the call's block did not lower (#629). The CFG
            // form declares the local.
            if matches!(
                &context.process_ir.values[value.0 as usize].kind,
                ProcessValueKind::String(text) if !text.is_empty()
            ) && matches!(
                declared,
                Some(crate::types::Ty::Array {
                    family: Some(_),
                    ..
                })
            ) {
                return None;
            }
            // A runtime-array declaration materializes a handle even if the
            // body expands as values rather than a statement CFG.
            let value = if runtime_array_element(declared.as_ref()).is_some() {
                runtime_array_copy(value, declared.as_ref(), context)
            } else {
                value
            };
            let value = ranges::declared(value, declaration.ty.as_ref(), process, context);
            let definition = context.resolved.declared(declaration.name.span)?;
            context.value_bindings.last_mut()?.insert(definition, value);
            let layout = process_binding_layout(
                declaration.ty.as_ref(),
                declaration.span,
                value,
                process,
                context,
            );
            if let Some(locals) = context.inline_value_locals.last_mut() {
                locals.push(crate::ir::ProcessValueBinding {
                    name: declaration.name.text.clone(),
                    span: declaration.span,
                    scope: None,
                    layout,
                    value: Some(value),
                    fields: Vec::new(),
                });
            }
            inline_value_statements(rest, process, context)
        }
        Stmt::If(statement) => inline_value_if(statement, rest, process, context),
        Stmt::Match(statement) => inline_value_match(statement, rest, process, context),
        _ => None,
    }
}

/// Whether an expansion from `first` on built a foreign or host call that its
/// `result` does not read. A value form keeps only what the result reads, so
/// such an effect (`let printed = putchar(65);`, never used) would vanish;
/// the statement order of a CFG expansion keeps it.
fn drops_effect(first: usize, result: ProcessValueId, context: &LoweringContext<'_>) -> bool {
    let values = &context.process_ir.values;
    let effects = (first..values.len())
        .filter(|index| {
            matches!(
                values[*index].kind,
                ProcessValueKind::ForeignCall { .. }
                    | ProcessValueKind::HostCall { .. }
                    | ProcessValueKind::Call { .. }
            )
        })
        .collect::<Vec<_>>();
    if effects.is_empty() {
        return false;
    }
    // What the result reads, and what it reads other than through a call's
    // arguments.
    let reached = |through_calls: bool| {
        let mut seen = std::collections::HashSet::new();
        let mut pending = vec![result];
        while let Some(id) = pending.pop() {
            let index = id.0 as usize;
            // A value from before the expansion (a parameter's binding) is
            // read, but not walked into.
            if !seen.insert(index) || index < first {
                continue;
            }
            let kind = &values[index].kind;
            if through_calls || !matches!(kind, ProcessValueKind::Call { .. }) {
                crate::ir::process::for_each_process_value_dependency(kind, |dependency| {
                    pending.push(dependency)
                });
            }
        }
        seen
    };
    let seen = reached(true);
    if effects.iter().any(|effect| !seen.contains(effect)) {
        return true;
    }
    // A statement call may write a local it is passed (`let d = bump(v);
    // return v + d;`), which the value form cannot order before the
    // result's own read of it (#389).
    let outside = reached(false);
    let place = |id: ProcessValueId| {
        matches!(
            values[id.0 as usize].kind,
            ProcessValueKind::Local { .. } | ProcessValueKind::Storage(_)
        )
    };
    effects.iter().any(|effect| match &values[*effect].kind {
        ProcessValueKind::Call { arguments, .. } => arguments.iter().any(|argument| {
            place(*argument)
                && outside
                    .iter()
                    .any(|read| values[*read].kind == values[argument.0 as usize].kind)
        }),
        _ => false,
    })
}

/// Whether a value is a call that shows every time it runs: a foreign
/// function's, or a draw of a random number. Run twice, or never, it is not
/// what its source says.
fn shows_each_run(kind: &ProcessValueKind) -> bool {
    matches!(
        kind,
        ProcessValueKind::ForeignCall { .. }
            | ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::Random
                    | ProcessHostValueOp::RandomRange
                    | ProcessHostValueOp::Uniform,
                ..
            }
    )
}

/// Whether `id` is such a call ([`shows_each_run`]) or is computed from one.
/// Worked out once a value, operands first.
fn reads_shown_call(id: ProcessValueId, context: &mut LoweringContext<'_>) -> bool {
    const NO: u8 = 1;
    const YES: u8 = 2;
    let values = &context.process_ir.values;
    let marks = &mut context.shown_calls;
    marks.resize(values.len(), 0);
    let mut pending = vec![(id, false)];
    while let Some((at, operands_done)) = pending.pop() {
        let index = at.0 as usize;
        if marks[index] != 0 {
            continue;
        }
        let kind = &values[index].kind;
        if shows_each_run(kind) {
            marks[index] = YES;
        } else if operands_done {
            let mut shown = false;
            crate::ir::process::for_each_process_value_dependency(kind, |operand| {
                shown |= marks[operand.0 as usize] == YES
            });
            marks[index] = if shown { YES } else { NO };
        } else {
            pending.push((at, true));
            crate::ir::process::for_each_process_value_dependency(kind, |operand| {
                if marks[operand.0 as usize] == 0 {
                    pending.push((operand, false));
                }
            });
        }
    }
    marks[id.0 as usize] == YES
}

/// Whether a value form would run a call that shows ([`shows_each_run`])
/// some other number of times than its source does: one `bound` to a `let`
/// or passed as an argument, which runs where it stands, once, and which the
/// `result` reads only under a selection. A value form runs a call under
/// each selection that reads it: once a read, or never (`let pair =
/// partial(v); return if l { pair.left } else { 0 };`). The statement order
/// of a CFG expansion keeps it.
fn selects_bound_call(
    result: ProcessValueId,
    bound: &[ProcessValueId],
    context: &mut LoweringContext<'_>,
) -> bool {
    let bound: Vec<ProcessValueId> = (bound.iter().copied())
        .filter(|value| reads_shown_call(*value, context))
        .collect();
    if bound.is_empty() {
        return false;
    }
    reads_shown_call(result, context);
    let values = &context.process_ir.values;
    let marks = &context.shown_calls;
    // The calls `roots` read: through a selection's arms too, or only up to
    // what it selects by. Only what reads a call is walked.
    let calls = |roots: &[ProcessValueId], arms: bool| {
        let mut seen = std::collections::HashSet::new();
        let mut calls = std::collections::HashSet::new();
        let mut pending = roots.to_vec();
        while let Some(id) = pending.pop() {
            let index = id.0 as usize;
            if marks[index] != 2 || !seen.insert(index) {
                continue;
            }
            let kind = &values[index].kind;
            if shows_each_run(kind) {
                calls.insert(index);
            }
            match kind {
                ProcessValueKind::Select { condition, .. } if !arms => pending.push(*condition),
                ProcessValueKind::Match { scrutinee, .. } if !arms => pending.push(*scrutinee),
                kind => crate::ir::process::for_each_process_value_dependency(kind, |operand| {
                    pending.push(operand)
                }),
            }
        }
        calls
    };
    let always = calls(&[result], false);
    calls(&bound, true)
        .iter()
        .any(|call| !always.contains(call))
}

/// A shape attribute (`'length`, `'high`, ..) of a value whose layout is
/// known, which is a constant.
fn shape_attribute(
    base: ProcessValueId,
    attribute: &str,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<i64> {
    let range = operand_source_layout(base, process, context)?.index_range()?;
    match attribute {
        "length" => i64::try_from(range.len()?).ok(),
        "left" => Some(range.left),
        "right" => Some(range.right),
        "high" => Some(range.left.max(range.right)),
        "low" => Some(range.left.min(range.right)),
        "ascending" => Some(i64::from(range.ascending())),
        _ => None,
    }
}

/// A condition of constants as the generated code computes it: every
/// result wrapped to its value's width (unsigned), a signed operation's
/// operands sign-extended from theirs. `arena_constant_integer` folds over
/// unbounded integers, which differs once a subtraction goes below zero
/// (`self::high - self::low` with `self::low = -112`).
fn shape_condition(id: ProcessValueId, values: &[ProcessValue], depth: u32) -> Option<i128> {
    use crate::ir::process::process_binary_is_signed;
    let value = values.get(id.0 as usize)?;
    let width = value.bit_width.filter(|width| (1..=64).contains(width))?;
    let wrap = |n: i128| n.rem_euclid(1i128 << width);
    let signed = |n: i128, width: u32| {
        if n >= 1i128 << (width - 1) {
            n - (1i128 << width)
        } else {
            n
        }
    };
    if depth > 64 {
        return None;
    }
    let operand_width = |id: &ProcessValueId| {
        values
            .get(id.0 as usize)?
            .bit_width
            .filter(|width| (1..=64).contains(width))
    };
    match &value.kind {
        ProcessValueKind::Number(_) => crate::ir::arena_constant_integer(id, values).map(wrap),
        ProcessValueKind::InlineCall { operand, .. } | ProcessValueKind::RawResize { operand } => {
            shape_condition(*operand, values, depth + 1).map(wrap)
        }
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } => {
            let mut l = shape_condition(*left, values, depth + 1)?;
            let mut r = shape_condition(*right, values, depth + 1)?;
            if process_binary_is_signed(operation) {
                l = signed(l, operand_width(left)?);
                r = signed(r, operand_width(right)?);
            }
            let result = match operation {
                ProcessBinaryOp::Add | ProcessBinaryOp::SignedAdd => l + r,
                ProcessBinaryOp::Sub | ProcessBinaryOp::SignedSub => l - r,
                ProcessBinaryOp::Mul | ProcessBinaryOp::SignedMul => l.checked_mul(r)?,
                ProcessBinaryOp::And => l & r,
                ProcessBinaryOp::Or => l | r,
                ProcessBinaryOp::Xor => l ^ r,
                ProcessBinaryOp::Eq => i128::from(l == r),
                ProcessBinaryOp::Ne => i128::from(l != r),
                ProcessBinaryOp::Lt | ProcessBinaryOp::SignedLt => i128::from(l < r),
                ProcessBinaryOp::Le | ProcessBinaryOp::SignedLe => i128::from(l <= r),
                ProcessBinaryOp::Gt | ProcessBinaryOp::SignedGt => i128::from(l > r),
                ProcessBinaryOp::Ge | ProcessBinaryOp::SignedGe => i128::from(l >= r),
                _ => return None,
            };
            Some(wrap(result))
        }
        ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        } => {
            let taken = if shape_condition(*condition, values, depth + 1)? != 0 {
                then_value
            } else {
                else_value
            };
            shape_condition(*taken, values, depth + 1).map(wrap)
        }
        _ => None,
    }
}

/// The integer a value always has, when lowering can tell. A 64-bit number
/// is a kernel integer, so its top bit is the sign.
fn constant_integer(value: ProcessValueId, context: &LoweringContext<'_>) -> Option<i64> {
    let folded = crate::ir::arena_constant_integer(value, &context.process_ir.values)?;
    if context.process_ir.values.get(value.0 as usize)?.bit_width == Some(64) {
        return Some(folded as u64 as i64);
    }
    i64::try_from(folded).ok()
}

/// Inline one branch in a fresh lexical binding scope, appending the source
/// continuation so a branch without an early return falls through normally.
/// The sequence borrows both: copying the statements here re-copied the whole
/// rest of a function at every nested `if`.
fn inline_value_branch(
    branch: &[Stmt],
    extent: Option<crate::diag::Span>,
    continuation: &[&Stmt],
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<(ProcessValueId, crate::diag::Span)> {
    let first_local = context.inline_value_locals.last()?.len();
    let mut statements = Vec::with_capacity(branch.len() + continuation.len());
    statements.extend(branch);
    statements.extend_from_slice(continuation);
    context
        .value_bindings
        .push(std::collections::HashMap::new());
    let result = inline_value_statements(&statements, process, context);
    context.value_bindings.pop();
    if let Some(extent) = extent {
        for local in &mut context.inline_value_locals.last_mut()?[first_local..] {
            // The appended continuation belongs to its original enclosing block.
            if local.scope.is_none()
                && local.span.file == extent.file
                && local.span.start >= extent.start
                && local.span.end <= extent.end
            {
                local.scope = Some(extent);
            }
        }
    }
    result
}

/// Turn a function-body `if` into a dependency-ordered Process selection.
fn inline_value_if(
    statement: &ast::IfStmt,
    continuation: &[&Stmt],
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<(ProcessValueId, crate::diag::Span)> {
    let condition = if_condition(&statement.cond, process, context);
    // A condition of shape facts known false (`Self::high - Self::low + 1 >
    // 64` in a narrow float conversion) skips its branch: the wide one, as
    // a call the value form cannot hold, kept the function from being
    // shared. A true one still selects, which types the result as before.
    let known = shape_condition(condition, &context.process_ir.values, 0);
    let then_value = if known == Some(0) {
        None
    } else {
        Some(inline_value_branch(
            &statement.then.stmts,
            Some(statement.then.span),
            continuation,
            process,
            context,
        )?)
    };
    let else_value = match statement.else_.as_deref() {
        Some(ElseBranch::Block(block)) => inline_value_branch(
            &block.stmts,
            Some(block.span),
            continuation,
            process,
            context,
        )?,
        Some(ElseBranch::If(inner)) => {
            context
                .value_bindings
                .push(std::collections::HashMap::new());
            let value = inline_value_if(inner, continuation, process, context);
            context.value_bindings.pop();
            value?
        }
        None => inline_value_branch(&[], None, continuation, process, context)?,
    };
    let Some(then_value) = then_value else {
        return Some(else_value);
    };
    inline_select_value(statement.span, condition, then_value, else_value, context)
}

/// Turn a function-body `match` into first-match-priority selections. Pattern
/// decoding happens while enum identities and typed character literals are
/// still available; the resulting Process graph contains only executable
/// comparisons and selects.
fn inline_value_match(
    statement: &ast::MatchStmt,
    continuation: &[&Stmt],
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<(ProcessValueId, crate::diag::Span)> {
    let scrutinee = value_ref(&statement.scrutinee, process, context);
    let mut result = inline_value_branch(&[], None, continuation, process, context);
    for arm in statement.arms.iter().rev() {
        let value = inline_value_branch(
            &arm.body.stmts,
            Some(arm.body.span),
            continuation,
            process,
            context,
        )?;
        match inline_pattern_condition(&arm.pattern, scrutinee, context)? {
            None => result = Some(value),
            Some(condition) => {
                result = Some(match result {
                    Some(fallback) => {
                        inline_select_value(arm.span, condition, value, fallback, context)?
                    }
                    None => value,
                });
            }
        }
    }
    result
}

/// `None` inside the outer option denotes a wildcard; an absent outer option
/// means the pattern cannot yet be represented directly.
fn inline_pattern_condition(
    pattern: &ast::Pattern,
    scrutinee: ProcessValueId,
    context: &mut LoweringContext<'_>,
) -> Option<Option<ProcessValueId>> {
    let (span, candidate) = match pattern {
        ast::Pattern::Variant { .. } => return None,
        ast::Pattern::Wildcard => return Some(None),
        ast::Pattern::Path(path) => {
            let definition = context.resolved.resolved(path.span)?;
            let number = definition_number(definition, context)?;
            (path.span, number)
        }
        ast::Pattern::CharLit { ch, span } => {
            let ty = context
                .process_ir
                .values
                .get(scrutinee.0 as usize)?
                .ty
                .as_ref();
            let number = character_number(*ch, ty, context)?;
            (*span, number)
        }
        ast::Pattern::Or { alts, span } => {
            let mut condition = None;
            for alternative in alts {
                let Some(alternative) = inline_pattern_condition(alternative, scrutinee, context)?
                else {
                    return Some(None);
                };
                condition = Some(match condition {
                    Some(previous) => push_inline_binary(
                        *span,
                        ProcessBinaryOp::Or,
                        previous,
                        alternative,
                        Some(1),
                        context,
                    ),
                    None => alternative,
                });
            }
            return Some(condition);
        }
        // A number (`0 =>`) or an inclusive range (`1..9 =>`) of literals:
        // a function matching on one did not inline (#347).
        ast::Pattern::Range { lo, hi, span } => {
            let node = context.process_ir.values.get(scrutinee.0 as usize)?;
            let (ty, width) = (node.ty.clone(), node.bit_width);
            let signed = ty
                .as_ref()
                .is_some_and(|ty| process_type_is_signed(ty, context.resolved));
            if !signed && *lo < 0 {
                return None;
            }
            let bound = |value: i64, context: &mut LoweringContext<'_>| {
                push_value(
                    *span,
                    ty.clone(),
                    width,
                    ProcessValueKind::Number(ProcessNumber::Integer(vec![value as u64])),
                    context,
                )
            };
            if lo == hi {
                let candidate = bound(*lo, context);
                return Some(Some(push_inline_binary(
                    *span,
                    ProcessBinaryOp::Eq,
                    scrutinee,
                    candidate,
                    Some(1),
                    context,
                )));
            }
            let (ge, le) = if signed {
                (ProcessBinaryOp::SignedGe, ProcessBinaryOp::SignedLe)
            } else {
                (ProcessBinaryOp::Ge, ProcessBinaryOp::Le)
            };
            let (low, high) = (bound(*lo.min(hi), context), bound(*lo.max(hi), context));
            let above = push_inline_binary(*span, ge, scrutinee, low, Some(1), context);
            let below = push_inline_binary(*span, le, scrutinee, high, Some(1), context);
            return Some(Some(push_inline_binary(
                *span,
                ProcessBinaryOp::And,
                above,
                below,
                Some(1),
                context,
            )));
        }
        ast::Pattern::BitPattern { .. }
        | ast::Pattern::Bounds { .. }
        | ast::Pattern::Tuple { .. } => return None,
    };
    let scrutinee_node = context.process_ir.values.get(scrutinee.0 as usize)?;
    let candidate = push_value(
        span,
        scrutinee_node.ty.clone(),
        scrutinee_node.bit_width,
        ProcessValueKind::Number(candidate),
        context,
    );
    Some(Some(push_inline_binary(
        span,
        ProcessBinaryOp::Eq,
        scrutinee,
        candidate,
        Some(1),
        context,
    )))
}

/// Append a scalar binary node used by symbolic function control flow.
fn push_inline_binary(
    span: crate::diag::Span,
    operation: ProcessBinaryOp,
    left: ProcessValueId,
    right: ProcessValueId,
    width: Option<u32>,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    push_value(
        span,
        None,
        width,
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        },
        context,
    )
}

/// Append one selection while retaining the common result shape.
fn inline_select_value(
    span: crate::diag::Span,
    condition: ProcessValueId,
    (then_value, then_span): (ProcessValueId, crate::diag::Span),
    (else_value, else_span): (ProcessValueId, crate::diag::Span),
    context: &mut LoweringContext<'_>,
) -> Option<(ProcessValueId, crate::diag::Span)> {
    let then_node = context.process_ir.values.get(then_value.0 as usize)?;
    let else_node = context.process_ir.values.get(else_value.0 as usize)?;
    let ty = then_node.ty.clone().or_else(|| else_node.ty.clone());
    let width = match (then_node.bit_width, else_node.bit_width) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (left, right) => left.or(right),
    };
    let shared_layout = process_value_source_layout(then_value, context.process_ir)
        .zip(process_value_source_layout(else_value, context.process_ir))
        .and_then(|(left, right)| process_layout_same_shape(left, right).then(|| left.clone()));
    let selection = push_value(
        span,
        ty,
        width,
        ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        },
        context,
    );
    if let Some(layout) = shared_layout {
        if let Some(slot) = context
            .process_ir
            .value_layouts
            .get_mut(selection.0 as usize)
        {
            *slot = Some(layout);
        }
    }
    if let Some(branches) = context.inline_value_branches.last_mut() {
        branches.push((selection, [then_span, else_span]));
    }
    Some((selection, span))
}

/// Convert a contextually typed string token into the packed representation of
/// a fixed digital array. Ordinary `string` values keep their runtime string
/// node; only a non-`Char` array target selects this path.
fn contextual_string_bits(
    text: &str,
    ty: Option<&crate::types::Ty>,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<(u32, Vec<u64>)> {
    let crate::types::Ty::Array {
        elem, len, family, ..
    } = ty?
    else {
        return None;
    };
    if matches!(elem.as_ref(), crate::types::Ty::Char) {
        return None;
    }
    let characters = text.chars().collect::<Vec<_>>();
    if characters.len() != usize::try_from(*len).ok()? {
        return None;
    }

    let mut encoded = Vec::with_capacity(characters.len());
    let element_width = if family.is_some() {
        for character in characters {
            encoded.push(match character {
                '0' => 0,
                '1' => 1,
                // Anything else, the weak `'L'`/`'H'` too, is a value of its
                // own: the string path keeps its discriminant in the
                // companion (`"H01L"` read back as `"1010"`).
                _ => return None,
            });
        }
        1
    } else {
        let first = characters.first().copied()?;
        let number = character_number(first, Some(elem), context)?;
        let kind = ProcessValueKind::Number(number.clone());
        let width = source_value_width(&kind, Some(elem), process, context)?;
        let encode = |character| match character_number(character, Some(elem), context)? {
            ProcessNumber::Integer(words)
                if words
                    .get(1..)
                    .is_none_or(|rest| rest.iter().all(|word| *word == 0)) =>
            {
                Some(words.first().copied().unwrap_or(0))
            }
            ProcessNumber::Integer(_) | ProcessNumber::Real(_) => None,
        };
        encoded.push(encode(first)?);
        for character in characters.into_iter().skip(1) {
            encoded.push(encode(character)?);
        }
        width
    };

    let width = element_width.checked_mul(*len)?;
    let packed = family.is_some() || is_packed_array(ty?, process.span, context);
    let mut words = vec![0u64; usize::try_from(width.div_ceil(64)).ok()?];
    for (position, value) in encoded.into_iter().enumerate() {
        let position = u32::try_from(position).ok()?;
        let element = if packed {
            len.checked_sub(position.checked_add(1)?)?
        } else {
            position
        };
        let offset = element.checked_mul(element_width)?;
        for bit in 0..element_width.min(64) {
            if value & (1u64 << bit) != 0 {
                let absolute = offset.checked_add(bit)?;
                words[usize::try_from(absolute / 64).ok()?] |= 1u64 << (absolute % 64);
            }
        }
    }
    Some((width, words))
}

/// Lower an expression recursively into the process operand arena. Children
/// are inserted before their parent, so ids form a directly executable DAG.
fn value_ref(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> crate::ir::ProcessValueId {
    value_ref_with_type(expression, process, context, None)
}

/// Lower one value with an optional contextual type for its root. Constant
/// aliases use the type of the path being read: a declaration such as
/// `const HIGH: Bit = '1'` must remain the `Bit` discriminant rather than the
/// Unicode code point of a standalone `Char` expression.
/// `5i`: a suffix whose impl builds a struct (`impl Suffix<"i", real> for
/// Complex`) inlines that impl's `suffix`, as hardware does. A number-valued
/// suffix (`10ns`) is folded as a constant instead.
fn struct_suffix_literal(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<crate::ir::ProcessValueId> {
    let ast::Expr::SuffixLit { text, suffix, span } = expression else {
        return None;
    };
    // A debug build calls it, for a debugger to stop in.
    if !context.keep_calls && normalized_suffix(text, &suffix.text, context).is_some() {
        return None;
    }
    let ty @ crate::types::Ty::Named(definition, ..) = context.typed.expr_type(*span).cloned()?
    else {
        return None;
    };
    // `time` literals fold to a constant; one left over overflowed, which
    // validation reports, where an inlined body wrapped it.
    if context.resolved.kind_of(definition) != Some(crate::resolve::DefKind::Struct)
        || context.resolved.lang_of(definition) == Some("time")
    {
        return None;
    }
    // This literal's impl, by its symbol: any `suffix` of the type picked
    // `ms`'s for an `ns`.
    let implementation = context
        .suffixes
        .get(&suffix.text)?
        .iter()
        .find(|entry| entry.target == definition)?;
    let function = implementation.function;
    let (number, number_type, width) = match implementation.domain {
        SuffixDomain::Real => (
            ProcessNumber::Real(real_literal(text)?.to_bits()),
            crate::types::Ty::Real,
            64,
        ),
        SuffixDomain::Integer => (parse_number(text, None), crate::types::Ty::Integer, 64),
    };
    let argument = push_value(
        *span,
        Some(number_type),
        Some(width),
        ProcessValueKind::Number(number),
        context,
    );
    inline_process_function(
        function,
        *span,
        None,
        &[argument],
        process,
        context,
        Some(&ty),
    )
}

fn value_ref_with_type(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    contextual_type: Option<&crate::types::Ty>,
) -> crate::ir::ProcessValueId {
    if let ast::Expr::Call { span, .. } = expression {
        if let Some(&local) = context.family_locals.get(span) {
            return cfg_calls::local_value(local, process, context);
        }
        if context.typed.is_shared_call(*span) {
            if let Some(&value) = context.shared_calls.get(span) {
                return value;
            }
            let value = value_ref_with_type_shared(expression, process, context, contextual_type);
            context.shared_calls.insert(*span, value);
            return value;
        }
    }
    value_ref_with_type_shared(expression, process, context, contextual_type)
}

fn value_ref_with_type_shared(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    contextual_type: Option<&crate::types::Ty>,
) -> crate::ir::ProcessValueId {
    if let Some(value) = process_converted_value(expression, process, context) {
        return value;
    }
    if matches!(expression, ast::Expr::Range { .. })
        && matches!(contextual_type, Some(crate::types::Ty::Named(owner, _))
            if context.resolved.lang("range") == Some(*owner))
    {
        if let Some(argument) = crate::ir::source_index_argument(expression, context.resolved) {
            return value_ref_with_type(&argument, process, context, contextual_type);
        }
    }
    if let Some(value) = struct_suffix_literal(expression, process, context) {
        return value;
    }
    // Arithmetic on literals alone is exact in the vector it fills, as a
    // literal is: `0 - 17262465143367426459` into `signed<65>` wrapped in
    // the 64-bit kernel (also when promoted there) and came out positive.
    let span = ast::expr_span(expression);
    // Numeric promotions must run the source-owned conversion, not fold raw target bits.
    if !matches!(expression, ast::Expr::Int { .. }) && context.typed.promotion(span).is_none() {
        let target = contextual_type
            .or_else(|| context.typed.expr_type(span))
            .cloned();
        // A signed literal's positive magnitude need not fit its kernel type;
        // complete the literal before a consumer extends that magnitude.
        if matches!(target.as_ref(), Some(crate::types::Ty::Integer))
            && matches!(expression, ast::Expr::Unary { op: ast::UnOp::Neg, rhs, .. }
                if matches!(rhs.as_ref(), ast::Expr::Int { .. }))
        {
            if let Some(integer) = literal_i64(expression) {
                let ty = crate::types::Ty::Integer;
                let width = ty.bit_width();
                return push_value(
                    span,
                    Some(ty),
                    width,
                    ProcessValueKind::Number(ProcessNumber::Integer(vec![integer as u64])),
                    context,
                );
            }
        }
        if let (
            Some(
                ty @ crate::types::Ty::Array {
                    family: Some(_),
                    len,
                    ..
                },
            ),
            Some(folded),
        ) = (target, literal_arithmetic(expression))
        {
            if len > 0 {
                let words = folded.words(len);
                let kind = ProcessValueKind::Number(ProcessNumber::Integer(words));
                return push_value(span, Some(ty), Some(len), kind, context);
            }
        }
    }
    if let Some(value) = process_promoted_operand(expression, process, context) {
        return value;
    }
    // A kernel integer widens into `real` by value (language §3.17's one
    // implicit promotion): it is worked out as the integer it is (`v >> 1`
    // shifts the integer), then converted, rather than its bits read as f64.
    let integer = context
        .typed
        .expr_type(ast::expr_span(expression))
        .is_some_and(|ty| matches!(ty, crate::types::Ty::Integer));
    let promoted = integer && matches!(contextual_type, Some(crate::types::Ty::Real));
    let own_type = match promoted {
        true => Some(&crate::types::Ty::Integer),
        false => contextual_type,
    };
    let value = value_ref_with_type_inner(expression, process, context, own_type);
    if promoted {
        return promote_to_real(value, ast::expr_span(expression), context);
    }
    value
}

/// `value` as a real: unchanged when it already is one, else converted from
/// the signed integer it holds.
fn promote_to_real(
    value: ProcessValueId,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    if process_value_is_real(value, context) {
        return value;
    }
    push_value(
        span,
        Some(crate::types::Ty::Real),
        Some(64),
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::IntegerToReal,
            operand: value,
        },
        context,
    )
}

/// Qualifier arguments of the exact selected impl method.
fn qualifier_arguments(
    callee: &ast::Expr,
    qualifier: &ast::Type,
    context: &LoweringContext<'_>,
) -> Option<(crate::resolve::DefId, GenericArguments)> {
    let function = context
        .typed
        .specialized_calls()
        .get(&ast::expr_span(callee))
        .and_then(|id| context.functions.impl_method(*id))
        .or_else(|| context.functions.get(callee))?;
    let owner = context.resolved.declared(function.name.span)?;
    let applied = process_declared_type(qualifier, context)?;
    let arguments = cfg_calls::qualified_impl_arguments(function, &applied, context);
    (!arguments.is_empty()).then_some((owner, arguments))
}

fn value_ref_with_type_inner(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    contextual_type: Option<&crate::types::Ty>,
) -> crate::ir::ProcessValueId {
    if !context.captured.is_empty() {
        if let Some(&value) = context.captured.get(&ast::expr_span(expression)) {
            return value;
        }
    }
    if let ast::Expr::Call {
        callee,
        qualifier: Some(qualifier),
        span,
        ..
    } = expression
    {
        if !context
            .qualified_arguments
            .last()
            .is_some_and(|(active, _, _)| active == span)
        {
            if let Some((function, arguments)) = qualifier_arguments(callee, qualifier, context) {
                let mut values = std::collections::HashMap::new();
                cfg_calls::bind_generic_values(&arguments, *span, &mut values, context);
                context.value_bindings.push(values);
                context.generic_arguments.push(arguments.clone());
                context
                    .qualified_arguments
                    .push((*span, function, arguments));
                let value =
                    value_ref_with_type_inner(expression, process, context, contextual_type);
                context.qualified_arguments.pop();
                context.generic_arguments.pop();
                context.value_bindings.pop();
                return value;
            }
        }
    }
    // `let r: Range = 0..3;`, a `Range` parameter, `rf[0..1] = v` through
    // `IndexAssign<Range, _>`: where a struct is expected, a range literal is
    // the `Range { left, right }` value, as an `Index<Range, _>` argument
    // already was. As a bare range it had no width (#445). A slice index is
    // lowered with no expected type and stays a range.
    if let (ast::Expr::Range { lo, hi, span }, Some(range_type @ crate::types::Ty::Named(..))) =
        (expression, contextual_type)
    {
        let range_type = range_type.clone();
        let integer = Some(crate::types::Ty::Integer);
        let left = value_ref_with_type(lo, process, context, integer.as_ref());
        let right = value_ref_with_type(hi, process, context, integer.as_ref());
        let field = |name: &str, value| ProcessAggregateField {
            name: Some(name.to_string()),
            value: Some(value),
            span: *span,
        };
        let layout = process_aggregate_layout_for_type(&range_type, *span, context);
        let width = layout.as_ref().and_then(|layout| layout.packed_width());
        let value = push_value(
            *span,
            Some(range_type.clone()),
            width,
            ProcessValueKind::Construct {
                ty: Some(range_type),
                fields: vec![field("left", left), field("right", right)],
                spread: None,
            },
            context,
        );
        context.process_ir.value_layouts[value.0 as usize] = layout;
        return value;
    }
    // `format!("..", args)`: the message a `print!` would write, as a new
    // runtime string (alloc proposal).
    if let ast::Expr::Call {
        callee,
        args,
        bang: true,
        span,
        ..
    } = expression
    {
        if matches!(callee.as_ref(), ast::Expr::Path(path) if path_name(path) == "format") {
            let lowered = args
                .iter()
                .skip(1)
                .map(|argument| value_ref(argument, process, context))
                .collect::<Vec<_>>();
            let lowered = std::iter::once(ProcessValueId(u32::MAX))
                .chain(lowered)
                .collect::<Vec<_>>();
            let string = crate::types::Ty::Array {
                elem: Box::new(crate::types::Ty::Char),
                len: 0,
                family: None,
                low: 0,
            };
            let Some(parts) =
                lower_process_format(&ProcessRuntimeOp::Print, args, &lowered, process, context)
            else {
                return push_value(*span, None, None, ProcessValueKind::Default, context);
            };
            let value = push_value(
                *span,
                Some(string.clone()),
                Some(64),
                ProcessValueKind::Format { parts },
                context,
            );
            context.process_ir.value_layouts[value.0 as usize] =
                process_layout_for_type(&string, *span, context);
            return value;
        }
    }
    if let ast::Expr::Call {
        callee,
        type_args,
        args,
        bang,
        span,
        ..
    } = expression
    {
        if let Some((callee, args)) = type_args
            .is_empty()
            .then(|| ufcs_method(callee, args, process, context))
            .flatten()
        {
            let call = ast::Expr::Call {
                callee: Box::new(callee),
                type_args: Vec::new(),
                qualifier: None,
                args,
                bang: *bang,
                span: *span,
            };
            return value_ref_with_type_inner(&call, process, context, contextual_type);
        }
    }
    // `regs.index(2)` spelled out selects its `Index` overload as `regs[2]`
    // does: by name alone, the last declared `index` was taken.
    if let ast::Expr::Call { callee, args, .. } = expression {
        if let (ast::Expr::Field { base, field, .. }, [argument]) =
            (callee.as_ref(), args.as_slice())
        {
            if field.text == "index" {
                if let Some(value) =
                    custom_index_value(expression, base, argument, process, context)
                {
                    return value;
                }
            }
        }
    }
    let span = ast::expr_span(expression);
    let inferred = context
        .typed
        .expr_type(span)
        .filter(|ty| !matches!(ty, crate::types::Ty::Error))
        .cloned();
    let contextual = contextual_type
        .filter(|ty| !matches!(ty, crate::types::Ty::Error))
        .cloned();
    // A reference owns the type of the declaration it names. Assignment or
    // argument context may coerce that value at its use site, but must not
    // rewrite a loop cursor/local from `integer` into the destination type.
    // Literals and constructors still prefer their surrounding context.
    let mut ty = if matches!(expression, ast::Expr::Path(_)) {
        inferred.or(contextual)
    } else {
        contextual.or(inferred)
    }
    .or_else(|| {
        let ast::Expr::Call { callee, .. } = expression else {
            return None;
        };
        context
            .functions
            .get(callee)?
            .ret
            .as_ref()
            .and_then(|ty| declared_process_type(ty, context.resolved))
    })
    .or_else(|| {
        let ast::Expr::Path(path) = expression else {
            return None;
        };
        let definition = context.resolved.resolved(path.span)?;
        enum_variant_type(definition, context.resolved)
    })
    .map(|ty| bind_type_parameters(ty, context));

    if let ast::Expr::Path(path) = expression {
        if let Some(value) = inline_bound_value(path, context) {
            return value;
        }
        // The instance's own generic parameter (`K` of `entity Adder<K>`), in
        // a hardware item: its 64-bit pattern, a negative one's two's
        // complement (#484). An enum's is the source number of its variant,
        // stored as its code.
        if let Some(bound) = instance_parameter(path, context).and_then(|bound| {
            (i64::try_from(bound).map(|bound| bound as u64))
                .or_else(|_| u64::try_from(bound))
                .ok()
        }) {
            let name = &path.segments[0].text;
            let owner = (context.parameter_enums.iter())
                .find_map(|(parameter, owner)| (parameter == name).then_some(*owner));
            let code = owner.and_then(|owner| {
                let key = context.functions.enum_id_key(owner)?;
                let code = context.design.enum_code(&key, bound)?;
                Some((crate::types::Ty::named(owner), code))
            });
            let (ty, width, bound) = match code {
                Some((ty, code)) => {
                    let width = process_layout_for_type(&ty, span, context)
                        .and_then(|layout| layout.packed_width());
                    (ty, width, code)
                }
                None => (crate::types::Ty::Integer, Some(64), bound),
            };
            return push_value(
                ast::expr_span(expression),
                Some(ty),
                width,
                ProcessValueKind::Number(ProcessNumber::Integer(vec![bound])),
                context,
            );
        }
    }

    // Constants are aliases for their initializer values, not runtime
    // storage. Inline them before constructing the surrounding node so the
    // Process IR contains only executable value forms. The stack is merely
    // best-effort recovery for a rejected constant cycle.
    if let ast::Expr::Path(path) = expression {
        if let Some(definition) = context.resolved.resolved(path.span) {
            if let Some(declaration) = context.functions.declarations().constant(definition) {
                // An integer constant expression is its value where it is
                // read, as a constant call is: its operators are not lowered
                // again at every read. A literal lowers as itself.
                let computed = matches!(ty, Some(crate::types::Ty::Integer))
                    && matches!(
                        declaration.value,
                        ast::Expr::Unary { .. } | ast::Expr::Binary { .. } | ast::Expr::Call { .. }
                    );
                if let Some(value) = computed
                    .then(|| {
                        crate::ir::eval_const_fns(
                            &declaration.value,
                            context.parameters,
                            context.functions,
                            0,
                        )
                    })
                    .flatten()
                {
                    return push_value(
                        span,
                        ty,
                        Some(64),
                        ProcessValueKind::Number(ProcessNumber::Integer(vec![value as u64])),
                        context,
                    );
                }
                if context.constant_stack.insert(definition) {
                    let declared = process_declared_type(&declaration.ty, context)
                        .filter(|ty| is_concrete_type(ty, context));
                    let constant_type = context
                        .typed
                        .expr_type(span)
                        .filter(|ty| is_concrete_type(ty, context))
                        .cloned()
                        .or(declared)
                        .or_else(|| ty.clone());
                    let constant_type =
                        literal_type(&declaration.value, constant_type.as_ref()).or(constant_type);
                    // A vector family's bit pattern is the evaluator's value,
                    // as hardware reads it (`Word<4> = "10XZ"`).
                    if let Some(value) = constant_type.as_ref().and_then(|target| {
                        let crate::types::Ty::Array {
                            family: Some(family),
                            ..
                        } = target
                        else {
                            return None;
                        };
                        if !context
                            .functions
                            .constant_source()
                            .bits_constant(declaration)
                        {
                            return None;
                        }
                        let value = process_declared_types(context)
                            .constant(&declaration.value, Some(&declaration.ty))?;
                        let crate::types::consteval::Value::Record { owner, fields } = &value
                        else {
                            return None;
                        };
                        if owner != family
                            || !matches!(
                                fields.as_ref(),
                                [crate::types::consteval::Value::Array { .. }]
                            )
                        {
                            return None;
                        }
                        constants::materialize(&value, target, Some(&declaration.ty), span, context)
                    }) {
                        context.constant_stack.remove(&definition);
                        return value;
                    }
                    // A concatenation, or an element or slice of a call's
                    // result (`wd()[0]`), is the evaluator's value, as
                    // hardware reads it: the inliner below computes a call
                    // as a bare number, with no bits to index, and slices a
                    // constant part of a concatenation from the wrong end.
                    if let Some(value) = constant_type.as_ref().and_then(|target| {
                        if !matches!(declaration.value, ast::Expr::Concat { .. })
                            && !indexes_call(&declaration.value)
                        {
                            return None;
                        }
                        let value = process_declared_types(context)
                            .constant(&declaration.value, Some(&declaration.ty))?;
                        constants::materialize(&value, target, Some(&declaration.ty), span, context)
                    }) {
                        context.constant_stack.remove(&definition);
                        return value;
                    }
                    let mut value = value_ref_with_type(
                        &declaration.value,
                        process,
                        context,
                        constant_type.as_ref(),
                    );
                    context.constant_stack.remove(&definition);
                    if let Some(layout) =
                        process_binding_layout(Some(&declaration.ty), span, value, process, context)
                    {
                        if let Some(width) = layout
                            .packed_width()
                            .filter(|_| matches!(layout.kind, LayoutKind::Scalar { .. }))
                            .filter(|width| {
                                context.process_ir.values[value.0 as usize]
                                    .bit_width
                                    .is_some_and(|actual| actual != *width)
                            })
                        {
                            // Keep the initializer's execution format; bind at the declaration's.
                            let target = constant_type
                                .or_else(|| context.process_ir.values[value.0 as usize].ty.clone());
                            value = push_value(
                                span,
                                target,
                                Some(width),
                                ProcessValueKind::RawResize { operand: value },
                                context,
                            );
                        }
                        let node = &mut context.process_ir.values[value.0 as usize];
                        node.bit_width = node.bit_width.or_else(|| layout.packed_width());
                        context.process_ir.value_layouts[value.0 as usize] = Some(layout);
                    }
                    return value;
                }
            }
        }
    }

    if matches!(expression, ast::Expr::Call { .. }) {
        // Only const initializers may erase source calls here. Runtime calls
        // retain their boundaries even when the shared evaluator knows a value.
        if !context.constant_stack.is_empty() {
            if let Some(value) =
                crate::ir::eval_const_fns(expression, context.parameters, context.functions, 0)
            {
                let number = if matches!(ty, Some(crate::types::Ty::Real)) {
                    ProcessNumber::Real((value as f64).to_bits())
                } else {
                    // An enum's value is its number here; it is stored as its code.
                    let code = ty
                        .as_ref()
                        .and_then(|ty| process_type_key(ty, context))
                        .and_then(|name| context.design.enum_code(&name, value as u64));
                    ProcessNumber::Integer(vec![code.unwrap_or(value as u64)])
                };
                let kind = ProcessValueKind::Number(number);
                let width = source_value_width(&kind, ty.as_ref(), process, context);
                return push_value(span, ty, width, kind, context);
            }
        }
        // A family's `From` impl for the argument's type comes before the
        // kernel's raw resize (spec 3.17): `signed<16>(s)` sign-extends.
        if let Some(value) = lower_process_family_from(expression, process, context, ty.as_ref()) {
            return value;
        }
        if let Some(value) = lower_process_kernel_conversion(expression, process, context) {
            return value;
        }
        if let Some(value) =
            lower_process_named_conversion(expression, process, context, ty.as_ref())
        {
            return value;
        }
        if let Some(value) = lower_process_qualified_call(expression, process, context, ty.as_ref())
        {
            return value;
        }
        if let Some(value) = lower_process_raw_resize(expression, process, context, ty.as_ref()) {
            return value;
        }
        if let Some(value) = lower_process_default(expression, process, context, ty.as_ref()) {
            return value;
        }
        if let Some(value) = lower_process_file_call(expression, process, context, ty.as_ref()) {
            return value;
        }
        if let Some(value) = lower_process_host_call(expression, process, context, ty.as_ref()) {
            return value;
        }
        if let Some(value) = lower_process_foreign_call(expression, process, context, ty.as_ref()) {
            return value;
        }
        if let Some(value) = inline_process_call(expression, process, context, ty.as_ref()) {
            return value;
        }
    }

    // Resolve operator dispatch while declarations and checked nominal types
    // are still available. Backends receive only the inlined semantic value
    // graph; an arbitrary source symbol must never become an LLVM opcode.
    match expression {
        ast::Expr::Binary { op, lhs, rhs, .. } => {
            if let Some(value) =
                lower_process_real_promotion(op, lhs, rhs, span, process, context, ty.as_ref())
            {
                return value;
            }
            if let Some(value) =
                inline_process_binary_operator(op, lhs, rhs, process, context, ty.as_ref())
            {
                return value;
            }
        }
        ast::Expr::Unary { op, rhs, .. } => {
            if let Some(value) =
                inline_process_unary_operator(op, rhs, process, context, ty.as_ref())
            {
                return value;
            }
        }
        _ => {}
    }

    let kind = match expression {
        ast::Expr::Path(path) => {
            if let Some(local) = process_local(path, process, context.resolved) {
                ProcessValueKind::Local {
                    process: process.id,
                    local,
                }
            } else if let Some(signals) = signal_reference(expression, process, context) {
                ProcessValueKind::Signal {
                    signals,
                    state: ProcessSignalState::Current,
                }
            } else if let Some(storage) = testbench_storage(path, process.owner, context) {
                ProcessValueKind::Storage(storage)
            } else if let Some(definition) = context.functions.declarations().enum_variant(path)
                .map(|(_, member)| member)
                .or_else(|| context.resolved.resolved(path.span)) {
                match definition_number(definition, context) {
                    Some(number) => ProcessValueKind::Number(number),
                    None => ProcessValueKind::Definition(definition),
                }
            } else {
                // `Entity::f`: the member of the owner the path selects
                // (#391); with none, a blanket impl's.
                ProcessValueKind::Associated {
                    owner: context
                        .functions
                        .associated_path_owner(path)
                        .map(|owner| context.functions.impl_owner_of(owner)),
                    trait_: None,
                    name: path.segments.last().map_or_else(String::new, |name| name.text.clone()),
                }
            }
        }
        ast::Expr::Int { text, .. } => ProcessValueKind::Number(parse_number(text, ty.as_ref())),
        ast::Expr::SuffixLit { text, suffix, .. } => {
            match normalized_suffix(text, &suffix.text, context) {
                Some(number) => ProcessValueKind::Number(number),
                None => ProcessValueKind::Suffixed {
                    number: parse_number(text, ty.as_ref()),
                    suffix: suffix.text.clone(),
                },
            }
        }
        ast::Expr::BitStrLit { base, digits, .. } => {
            let radix = crate::syntax::radix_of(*base);
            let width = crate::syntax::radix_digits(digits)
                .count()
                .saturating_mul(radix.ilog2() as usize)
                .try_into()
                .unwrap_or(u32::MAX);
            ProcessValueKind::BitString {
                width,
                words: parse_digits_words(digits, radix),
            }
        }
        ast::Expr::CharLit { ch, .. } => match character_number(*ch, ty.as_ref(), context) {
            Some(number) => ProcessValueKind::Number(number),
            None => ProcessValueKind::Char(*ch),
        },
        ast::Expr::StrLit { text, .. } => {
            match contextual_string_bits(text, ty.as_ref(), process, context) {
                Some((width, words)) => ProcessValueKind::BitString { width, words },
                None => ProcessValueKind::String(text.clone()),
            }
        }
        ast::Expr::Field { base, field, .. } => {
            if let Some(signals) = signal_reference(expression, process, context) {
                ProcessValueKind::Signal {
                    signals,
                    state: ProcessSignalState::Current,
                }
            } else {
                let base = value_ref(base, process, context);
                // A field the checker left open (`self.v` of a `Box<T>`
                // method) has the type declared of it, for its base's
                // arguments, or the one its base's layout gives it.
                if ty.as_ref().is_none_or(crate::types::Ty::contains_error) {
                    ty = applied_field_type(base, &field.text, context).or(ty);
                }
                if ty.is_none() {
                    let layout = context
                        .process_ir
                        .value_layouts
                        .get(base.0 as usize)
                        .cloned()
                        .flatten()
                        .or_else(|| {
                            let base_type = process_value_type(base, context)?;
                            process_layout_for_type(&base_type, span, context)
                        });
                    ty = match layout.as_ref().map(|layout| &layout.kind) {
                        Some(LayoutKind::Struct { fields, .. }) => fields
                            .iter()
                            .find(|member| member.name == field.text)
                            .and_then(|member| {
                                process_type_from_layout(&member.layout, context.functions)
                            }),
                        _ => None,
                    };
                }
                // `self.tag` of a method called on the signal `b` is
                // `b.tag`'s own signal, as `b.tag` written out is.
                match field_signals(base, &field.text, span, context) {
                    Some((signals, state)) => ProcessValueKind::Signal { signals, state },
                    None => ProcessValueKind::Field {
                        base,
                        field: field.text.clone(),
                    },
                }
            }
        }
        ast::Expr::SysAttr { base, attr, .. } => {
            let state = match attr.text.as_str() {
                "old" => Some(ProcessSignalState::Old),
                "event" => Some(ProcessSignalState::Event),
                _ => None,
            };
            if let Some(kind) = state
                .and_then(|state| inline_signal_state(base, state, context))
                .or_else(|| {
                    let ast::Expr::Path(path) = base.as_ref() else {
                        return None;
                    };
                    state
                        .zip(testbench_storage(path, process.owner, context))
                        .map(|(state, storage)| ProcessValueKind::StorageState { storage, state })
                })
                .or_else(|| {
                    state
                        .zip(signal_reference(base, process, context))
                        .map(|(state, signals)| ProcessValueKind::Signal { signals, state })
                })
            {
                kind
            } else {
                let is_self_type = matches!(base.as_ref(), ast::Expr::Path(path)
                    if path.segments.len() == 1 && path.segments[0].text == "Self");
                let base = match context.self_formats.last().copied() {
                    Some(format) if is_self_type => format,
                    _ => value_ref(base, process, context),
                };
                if attr.text == "length" && process_value_is_runtime_string(base, process, context)
                {
                    ProcessValueKind::HostCall {
                        operation: ProcessHostValueOp::StringLength,
                        arguments: vec![base],
                    }
                } else if matches!(
                    attr.text.as_str(),
                    "low" | "left" | "high" | "right" | "ascending"
                ) && process_value_is_runtime_string(base, process, context)
                {
                    // A runtime array counts from 0 up (vec phase 4, #471):
                    // `'low`/`'left` are 0, `'high`/`'right` `'length - 1`.
                    let number = |n: u64, context: &mut LoweringContext<'_>| {
                        push_value(
                            span,
                            Some(crate::types::Ty::Integer),
                            Some(64),
                            ProcessValueKind::Number(ProcessNumber::Integer(vec![n])),
                            context,
                        )
                    };
                    match attr.text.as_str() {
                        "low" | "left" => return number(0, context),
                        "ascending" => {
                            let truth = context.typed.expr_type(span).cloned();
                            return push_value(
                                span,
                                truth,
                                Some(1),
                                ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
                                context,
                            );
                        }
                        _ => {
                            let length = push_value(
                                span,
                                Some(crate::types::Ty::Integer),
                                Some(64),
                                ProcessValueKind::HostCall {
                                    operation: ProcessHostValueOp::StringLength,
                                    arguments: vec![base],
                                },
                                context,
                            );
                            let one = number(1, context);
                            ProcessValueKind::Binary {
                                operation: ProcessBinaryOp::SignedSub,
                                left: length,
                                right: one,
                            }
                        }
                    }
                } else if let Some(number) = shape_attribute(base, &attr.text, process, context) {
                    // A bound is an integer; the direction is a truth value.
                    let (ty, width) = match attr.text.as_str() {
                        "ascending" => (context.typed.expr_type(span).cloned(), 1),
                        _ => (Some(crate::types::Ty::Integer), 64),
                    };
                    return push_value(
                        span,
                        ty,
                        Some(width),
                        ProcessValueKind::Number(ProcessNumber::Integer(vec![number as u64])),
                        context,
                    );
                } else if let Some(old) = state.and_then(|_| projected_old(base, context)) {
                    // An element or field of a signal (`xs[0]::event`, which
                    // has no signal of its own): `::old` is that of the
                    // signal's old value, and `::event` whether it differs
                    // from it, as the signal's own does.
                    match state {
                        Some(ProcessSignalState::Event) => ProcessValueKind::Binary {
                            operation: ProcessBinaryOp::Ne,
                            left: base,
                            right: old,
                        },
                        _ => return old,
                    }
                } else {
                    ProcessValueKind::Attribute {
                        base,
                        attribute: attr.text.clone(),
                    }
                }
            }
        }
        // A slice of an element-wise array (`a[0..3]` into a `Bit[4]`): its
        // elements as written, a concatenation of one. It did not lower.
        ast::Expr::Index { base, index, .. }
            // Sized only, the array and its slice: a runtime `T[]` is sliced
            // below, at run time.
            if matches!(
                index.as_ref(),
                ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
            ) && (matches!(
                ty.as_ref(),
                Some(crate::types::Ty::Array { family: None, len, .. }) if *len > 0
            ) || matches!(
                // An argument for a `T[]` parameter has the slice's own
                // sized type, not the parameter's unsized one (#237).
                (ty.as_ref(), context.typed.expr_type(span)),
                (
                    Some(crate::types::Ty::Array { family: None, len: 0, .. }),
                    Some(crate::types::Ty::Array { family: None, len, .. }),
                ) if *len > 0
            )) && matches!(
                context.typed.expr_type(ast::expr_span(base)),
                Some(array @ crate::types::Ty::Array { len, .. })
                    if *len > 0 && !is_packed_array(array, span, context)
            ) =>
        {
            if matches!(ty, Some(crate::types::Ty::Array { len: 0, .. })) {
                ty = context.typed.expr_type(span).cloned();
            }
            match element_array_concat(
                std::slice::from_ref(expression),
                ty.as_ref(),
                process,
                context,
            ) {
                Some(elements) => ProcessValueKind::Array(elements),
                None => {
                    reject_runtime_slice(expression, index, span, process, context);
                    ProcessValueKind::Invalid
                }
            }
        }
        ast::Expr::Index { base, index, .. } => {
            // A struct's own `Index` contract (`regs[2]`), as hardware lowers
            // it. Lowered as an element read, it did not lower at all.
            if let Some(value) = custom_index_value(expression, base, index, process, context) {
                return value;
            }
            if let Some(signals) = signal_reference(expression, process, context) {
                ProcessValueKind::Signal {
                    signals,
                    state: ProcessSignalState::Current,
                }
            } else {
                let base_source = &**base;
                let base = value_ref(base, process, context);
                // An element of a computed vector (`(not u)[2]`) decodes
                // through the vector's layout, which an operator result
                // does not record.
                if context.process_ir.value_layouts[base.0 as usize].is_none() {
                    let value = &context.process_ir.values[base.0 as usize];
                    if let (
                        Some(
                            ty @ crate::types::Ty::Array {
                                family: Some(_),
                                len,
                                ..
                            },
                        ),
                        Some(width),
                    ) = (value.ty.clone(), value.bit_width)
                    {
                        // Only an operator or call result: places and their
                        // projections own declaration layouts (`15..8`).
                        let computed = matches!(
                            value.kind,
                            ProcessValueKind::Unary { .. }
                                | ProcessValueKind::Binary { .. }
                                | ProcessValueKind::InlineCall { .. }
                                | ProcessValueKind::Call { .. }
                        );
                        if len == width && computed {
                            let layout =
                                process_aggregate_layout_for_type(&ty, value.span, context);
                            context.process_ir.value_layouts[base.0 as usize] = layout;
                        }
                    }
                }
                // `arr[lo..hi]` with bounds known only when the test runs, of
                // a fixed array: a runtime array of its elements, sliced as
                // one is (#317). Positions count from the array's first label.
                let runtime_bounds = match index.as_ref() {
                    ast::Expr::Range { lo, hi, .. } => {
                        literal_arithmetic(lo).is_none() || literal_arithmetic(hi).is_none()
                    }
                    ast::Expr::PartialRange { lo, hi, .. } => [lo, hi]
                        .into_iter()
                        .flatten()
                        .any(|bound| literal_arithmetic(bound).is_none()),
                    _ => false,
                };
                let base = match process_value_type(base, context) {
                    Some(crate::types::Ty::Array {
                        elem,
                        len,
                        family: None,
                        ..
                    }) if runtime_bounds && len > 0 => {
                        let runtime = crate::types::Ty::Array {
                            elem,
                            len: 0,
                            family: None,
                            low: 0,
                        };
                        runtime_array_copy(base, Some(&runtime), context)
                    }
                    _ => base,
                };
                if process_value_is_runtime_string(base, process, context) {
                    // `s[1..3]`: a new string (or array) of those elements.
                    // As an index, the range had no native form (#160).
                    let bounds = match index.as_ref() {
                        ast::Expr::Range { lo, hi, .. } => Some((Some(&**lo), Some(&**hi))),
                        ast::Expr::PartialRange { lo, hi, .. } => {
                            Some((lo.as_deref(), hi.as_deref()))
                        }
                        _ => None,
                    };
                    if let Some((lo, hi)) = bounds {
                        let integer = Some(crate::types::Ty::Integer);
                        let mut bound = |bound: Option<&ast::Expr>, last: bool| match bound {
                            Some(bound) => {
                                value_ref_with_type(bound, process, context, integer.as_ref())
                            }
                            None if !last => push_value(
                                span,
                                integer.clone(),
                                Some(64),
                                ProcessValueKind::Number(ProcessNumber::Integer(vec![0])),
                                context,
                            ),
                            None => {
                                let length = push_value(
                                    span,
                                    integer.clone(),
                                    Some(64),
                                    ProcessValueKind::HostCall {
                                        operation: ProcessHostValueOp::StringLength,
                                        arguments: vec![base],
                                    },
                                    context,
                                );
                                let one = push_value(
                                    span,
                                    integer.clone(),
                                    Some(64),
                                    ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
                                    context,
                                );
                                push_value(
                                    span,
                                    integer.clone(),
                                    Some(64),
                                    ProcessValueKind::Binary {
                                        operation: ProcessBinaryOp::Sub,
                                        left: length,
                                        right: one,
                                    },
                                    context,
                                )
                            }
                        };
                        let left = bound(lo, false);
                        let right = bound(hi, true);
                        // A handle, typed as the runtime array it came from:
                        // the checked `Char[3]` of `r[1..3]` is not its form.
                        let sliced = process_value_type(base, context).or_else(|| {
                            ty.clone()
                                .filter(|ty| !matches!(ty, crate::types::Ty::Error))
                        });
                        let layout = operand_source_layout(base, process, context);
                        let slice = push_value(
                            span,
                            sliced,
                            Some(64),
                            ProcessValueKind::HostCall {
                                operation: ProcessHostValueOp::ArraySlice,
                                arguments: vec![base, left, right],
                            },
                            context,
                        );
                        context.process_ir.value_layouts[slice.0 as usize] = layout;
                        return slice;
                    }
                    let index_span = ast::expr_span(index);
                    let index = value_ref_with_type(
                        index,
                        process,
                        context,
                        Some(&crate::types::Ty::Integer),
                    );
                    let kind = ProcessValueKind::HostCall {
                        operation: ProcessHostValueOp::StringIndex,
                        arguments: vec![base, index],
                    };
                    // An attribute's base (`rows[i]'length`) has no recorded
                    // type: the element type is the array's.
                    let ty = ty
                        .filter(|ty| !matches!(ty, crate::types::Ty::Error))
                        .or_else(|| {
                            runtime_array_element(process_value_type(base, context).as_ref())
                                .cloned()
                        })
                        .or(Some(crate::types::Ty::Char));
                    // `self.items.buf[i]` two generic structs deep: the
                    // checker has no element type, the base's layout has
                    // (a 128-bit struct read as a 64-bit word, #889).
                    let element = matches!(ty, Some(crate::types::Ty::Error))
                        .then(|| match operand_source_layout(base, process, context)?.kind {
                            LayoutKind::Array { range: None, element } => Some(*element),
                            _ => None,
                        })
                        .flatten();
                    if let Some(element) = element {
                        let ty = process_type_from_layout(&element, context.functions);
                        let width = element.packed_width();
                        let value = push_value(index_span, ty, width, kind, context);
                        context.process_ir.value_layouts[value.0 as usize] = Some(element);
                        return value;
                    }
                    let width = source_value_width(&kind, ty.as_ref(), process, context);
                    return push_value(index_span, ty, width, kind, context);
                }
                let base_layout = process_value_source_layout(base, context.process_ir)
                    .cloned()
                    .or_else(|| {
                        let ProcessValueKind::Local {
                            process: owner,
                            local,
                        } = &context.process_ir.values.get(base.0 as usize)?.kind
                        else {
                            return None;
                        };
                        (*owner == process.id)
                            .then(|| process.locals.get(local.0 as usize)?.layout.clone())?
                    })
                    // A child's array port (`rx.data`) or an instance array
                    // (`rxs`) read as its group of signals: the layout the
                    // design keeps for its path (#309, #310, #312).
                    .or_else(|| {
                        let path = format!(
                            "{}.{}",
                            context.root_path,
                            crate::syntax::pretty::expr_string(base_source)
                        );
                        let layout = context.design.source_layouts.get(&path)?.clone();
                        let layout = instance_array_layout(&path, layout, context.design);
                        context.process_ir.value_layouts[base.0 as usize] = Some(layout.clone());
                        Some(layout)
                    })
                    // A group of signals bound to a name of another (a
                    // function's parameter): the layout declared where its
                    // leaves are.
                    .or_else(|| {
                        let layout = signal_group_layout(base, context)?;
                        context.process_ir.value_layouts[base.0 as usize] = Some(layout.clone());
                        Some(layout)
                    });
                let bounds = base_layout
                    .as_ref()
                    .and_then(|layout| packed_slice_bounds(index, layout, context));
                // `self[self'right..self'left]` in a function: attribute
                // bounds fold once the receiver's layout is known.
                let bounds = match (bounds, index.as_ref()) {
                    (None, ast::Expr::Range { lo, hi, .. })
                        if base_layout.as_ref().is_some_and(|layout| {
                            matches!(&layout.kind, LayoutKind::Packed { range: Some(_), .. })
                        }) =>
                    {
                        let integer = Some(&crate::types::Ty::Integer);
                        let left = value_ref_with_type(lo, process, context, integer);
                        let right = value_ref_with_type(hi, process, context, integer);
                        constant_integer(left, context).zip(constant_integer(right, context))
                    }
                    (bounds, _) => bounds,
                };
                if let Some((left, right)) = bounds {
                    // `x[i + 8..i]` of an 8-bit `x`, its bounds folded: the
                    // bits that are not there read as 0.
                    if let Some(LayoutKind::Packed {
                        range: Some(range), ..
                    }) = base_layout.as_ref().map(|layout| &layout.kind)
                    {
                        let (low, high) =
                            (range.left.min(range.right), range.left.max(range.right));
                        for bound in [left, right] {
                            if bound < low || bound > high {
                                (context.rejected.borrow_mut()).push(index_outside(
                                    i128::from(bound),
                                    (range.left, range.right),
                                    true,
                                    span,
                                ));
                            }
                        }
                    }
                    let kind = ProcessValueKind::PackedSlice { base, left, right };
                    let layout = base_layout
                        .as_ref()
                        .and_then(|layout| packed_slice_layout(layout, left, right, span));
                    let width = layout.as_ref().and_then(SourceLayout::packed_width);
                    let id = push_value(span, ty, width, kind, context);
                    context.process_ir.value_layouts[id.0 as usize] = layout;
                    return id;
                }
                let index_span = ast::expr_span(index);
                let packed = base_layout
                    .as_ref()
                    .is_some_and(|layout| matches!(&layout.kind, LayoutKind::Packed { .. }));
                // `v[hi..lo]` with bounds known only at run time has no width
                // to give the value. Read as an element index of a range, it
                // lowered to a block nothing could run (#173, #195).
                if packed
                    && matches!(
                        index.as_ref(),
                        ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
                    )
                {
                    context.rejected.borrow_mut().push(
                        crate::diag::Diagnostic::error(format!(
                            "`{}` has bounds known only at run time",
                            crate::syntax::pretty::expr_string(expression)
                        ))
                        .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                        .at(span)
                        .help(
                            "packed-vector slice bounds must be constant; shift and resize \
                             instead, e.g. `resize(v >> lo, N)`",
                        ),
                    );
                    return push_value(span, ty, None, ProcessValueKind::Invalid, context);
                }
                let index = value_ref(index, process, context);
                let range = base_layout
                    .as_ref()
                    .and_then(crate::ir::SourceLayout::index_range);
                // An array of vectors or structs kept in one signal has
                // elements, not bits.
                let bit = packed
                    && (base_layout.as_ref())
                        .is_some_and(|layout| layout.composite_element().is_none());
                let index = range.map_or(index, |range| {
                    checked_process_index(index, index_span, range, bit, context)
                });
                let kind = ProcessValueKind::Index { base, index };
                let recovered = process_index_type(base, context);
                let ty = ty
                    .filter(|ty| !matches!(ty, crate::types::Ty::Error))
                    .or(recovered);
                // The selected element is a source enum, not a raw bit.
                // Named enum widths come from the elaborated declaration;
                // Ty::bit_width alone cannot represent a Logic discriminant.
                // An element whose type has no width of its own (an instance
                // of an instance array, a struct element of a child's port)
                // takes its element layout's, and that layout for the field
                // read after it (#309, #312).
                let element = base_layout.as_ref().and_then(array_element_layout);
                // A scalar element is a place in its declaration's frame, as a
                // variable is: an element of a testbench `[integer<0..3>; 2]`
                // is 2 bits, not the 64 of its type, which its layout then
                // contradicted. So is an array of them, an element of
                // `[[integer<0..3>; 2]; 2]`.
                let scalar = (element.as_ref())
                    .filter(|element| in_frame(element))
                    .and_then(SourceLayout::packed_width);
                // An element of an array of vectors in one signal is as wide
                // as its fields there, whatever its type says: a parameter
                // bound to the signal is that signal.
                let composite = (element.as_ref())
                    .filter(|element| element.holds_composite())
                    .and_then(SourceLayout::packed_width);
                let width = scalar
                    .or(composite)
                    .or_else(|| source_value_width(&kind, ty.as_ref(), process, context))
                    .or_else(|| base_layout.as_ref().filter(|_| packed).map(SourceLayout::field))
                    .or_else(|| {
                        element
                            .as_ref()
                            .and_then(crate::ir::SourceLayout::bit_width)
                            .and_then(|width| u32::try_from(width).ok())
                    });
                let id = push_value(span, ty, width, kind, context);
                if composite.is_some() || context.process_ir.value_layouts[id.0 as usize].is_none()
                {
                    context.process_ir.value_layouts[id.0 as usize] = element;
                }
                return id;
            }
        }
        ast::Expr::Range { lo, hi, .. } => ProcessValueKind::Range {
            left: Some(value_ref(lo, process, context)),
            right: Some(value_ref(hi, process, context)),
        },
        ast::Expr::PartialRange { lo, hi, .. } => ProcessValueKind::Range {
            left: lo
                .as_deref()
                .map(|bound| value_ref(bound, process, context)),
            right: hi
                .as_deref()
                .map(|bound| value_ref(bound, process, context)),
        },
        ast::Expr::Unary { op, rhs, .. } => ProcessValueKind::Unary {
            operation: match op {
                ast::UnOp::Neg => ProcessUnaryOp::Neg,
                ast::UnOp::Not => ProcessUnaryOp::Not,
                // A user operator runs its impl, inlined before this; one
                // that reaches here had none.
                ast::UnOp::Custom { .. } => {
                    return unsupported_process_value(span, contextual_type, context);
                }
            },
            operand: value_ref(rhs, process, context),
        },
        ast::Expr::Binary { op, lhs, rhs, .. } => {
            // Character literals are context-typed enum values. Type checking
            // records the counterpart but deliberately keeps the literal's
            // standalone `Char` identity, so retain the counterpart here
            // before its declaration identity disappears.
            let mut left_type = operand_type(lhs, process, context);
            let mut right_type = operand_type(rhs, process, context);
            let (mut left, mut right) = if matches!(left_type, Some(crate::types::Ty::Real))
                || matches!(right_type, Some(crate::types::Ty::Real))
            {
                // Integer literals in a real arithmetic/comparison context
                // are real values, not integer bit patterns. Paths retain
                // their declaration type inside `value_ref_with_type`, while
                // literals and aggregate projections adopt this context.
                let real = crate::types::Ty::Real;
                (
                    value_ref_with_type(lhs, process, context, Some(&real)),
                    value_ref_with_type(rhs, process, context, Some(&real)),
                )
            } else if let Some((left, right)) = logic_string_comparison(
                lhs,
                rhs,
                left_type.as_ref(),
                right_type.as_ref(),
                process,
                context,
            ) {
                (left, right)
            } else if matches!(rhs.as_ref(), ast::Expr::CharLit { .. }) {
                let left = value_ref_with_type(lhs, process, context, None);
                left_type = left_type.or_else(|| process_value_type(left, context));
                let right = value_ref_with_type(rhs, process, context, left_type.as_ref());
                (left, right)
            } else if matches!(lhs.as_ref(), ast::Expr::CharLit { .. }) {
                let right = value_ref_with_type(rhs, process, context, None);
                right_type = right_type.or_else(|| process_value_type(right, context));
                let left = value_ref_with_type(lhs, process, context, right_type.as_ref());
                (left, right)
            } else {
                (
                    value_ref_with_type(lhs, process, context, None),
                    value_ref_with_type(rhs, process, context, None),
                )
            };
            if matches!(op, ast::BinOp::Eq | ast::BinOp::Ne) {
                right = variant_numbered(rhs, right, left, context);
                left = variant_numbered(lhs, left, right, context);
                // Text compares by its characters; another runtime array
                // (`Vec<integer>`) by its type's `Eq` (std's `Vec` impl).
                let text = |value: ProcessValueId, context: &LoweringContext<'_>| {
                    !matches!(process_value_type(value, context),
                        Some(crate::types::Ty::Array { elem, len: 0, family: None, .. })
                            if !matches!(elem.as_ref(), crate::types::Ty::Char))
                };
                let mut left_handle = string_store_element(left, process, context)
                    || process_value_is_runtime_string(left, process, context)
                        && text(left, context);
                let mut right_handle = string_store_element(right, process, context)
                    || process_value_is_runtime_string(right, process, context)
                        && text(right, context);
                // Fixed text beside a `String` (`s == u` of a `Char[5]` and a
                // `String`) compares as text: it becomes a runtime string.
                let fixed_text = |value: ProcessValueId, context: &LoweringContext<'_>| {
                    !process_value_is_string_literal(value, context)
                        && matches!(process_value_type(value, context),
                            Some(crate::types::Ty::Array { elem, len, family: None, .. })
                                if len > 0 && matches!(elem.as_ref(), crate::types::Ty::Char))
                };
                let runtime = crate::types::Ty::Array {
                    elem: Box::new(crate::types::Ty::Char),
                    len: 0,
                    family: None,
                    low: 0,
                };
                if left_handle && fixed_text(right, context) {
                    right = runtime_array_copy(right, Some(&runtime), context);
                    right_handle = true;
                } else if right_handle && fixed_text(left, context) {
                    left = runtime_array_copy(left, Some(&runtime), context);
                    left_handle = true;
                }
                let operands = if left_handle && process_value_is_string_literal(right, context) {
                    Some((ProcessHostValueOp::StringEqualsUtf8, left, right))
                } else if right_handle && process_value_is_string_literal(left, context) {
                    Some((ProcessHostValueOp::StringEqualsUtf8, right, left))
                } else if left_handle && right_handle {
                    // Two `String`s compare by their text (alloc proposal).
                    Some((ProcessHostValueOp::StringEquals, left, right))
                } else {
                    None
                };
                if let Some((operation, handle, other)) = operands {
                    let bool_type = ty.clone();
                    let equals = push_value(
                        span,
                        bool_type.clone(),
                        Some(1),
                        ProcessValueKind::HostCall {
                            operation,
                            arguments: vec![handle, other],
                        },
                        context,
                    );
                    if matches!(op, ast::BinOp::Eq) {
                        return equals;
                    }
                    return push_value(
                        span,
                        bool_type,
                        Some(1),
                        ProcessValueKind::Unary {
                            operation: ProcessUnaryOp::Not,
                            operand: equals,
                        },
                        context,
                    );
                }
            }
            // Two `String`s order by their text: std's `Ord for String`.
            // A generic body (`BTreeSet<String>`'s search) reached neither
            // it nor the element's type: a store element reads untyped, and
            // a key argument stays the fixed text it was written as.
            if matches!(
                op,
                ast::BinOp::Lt | ast::BinOp::Le | ast::BinOp::Gt | ast::BinOp::Ge
            ) {
                let runtime = crate::types::Ty::Array {
                    elem: Box::new(crate::types::Ty::Char),
                    len: 0,
                    family: None,
                    low: 0,
                };
                let left_element = string_store_element(left, process, context);
                let right_element = string_store_element(right, process, context);
                let text = |value: ProcessValueId, context: &LoweringContext<'_>| {
                    matches!(process_value_type(value, context),
                        Some(crate::types::Ty::Array { elem, family: None, .. })
                            if matches!(elem.as_ref(), crate::types::Ty::Char))
                };
                let runtime_text = |value: ProcessValueId, context: &mut LoweringContext<'_>| {
                    match process_value_type(value, context) {
                        Some(crate::types::Ty::Array { len, .. }) if len > 0 => {
                            runtime_array_copy(value, Some(&runtime), context)
                        }
                        Some(_) => value,
                        None => {
                            context.process_ir.values[value.0 as usize].ty = Some(runtime.clone());
                            value
                        }
                    }
                };
                let strings = (left_element
                    || right_element
                    || process_value_is_runtime_string(left, process, context)
                    || process_value_is_runtime_string(right, process, context))
                    && text(left, context)
                    && text(right, context);
                if strings {
                    let left = runtime_text(left, context);
                    let right = runtime_text(right, context);
                    let (method, receiver, argument) = match op {
                        ast::BinOp::Lt => ("lt", left, right),
                        ast::BinOp::Le => ("le", left, right),
                        ast::BinOp::Gt => ("lt", right, left),
                        _ => ("le", right, left),
                    };
                    // `receiver.lt(argument)`, left for the CFG: the body
                    // loops, so it is no single value to inline.
                    let callee = push_value(
                        span,
                        None,
                        None,
                        ProcessValueKind::Field {
                            base: receiver,
                            field: method.to_string(),
                        },
                        context,
                    );
                    return push_value(
                        span,
                        ty.clone(),
                        Some(1),
                        ProcessValueKind::Call {
                            callee,
                            type_arguments: Vec::new(),
                            arguments: vec![argument],
                            bang: false,
                        },
                        context,
                    );
                }
            }
            // An operand that is a real, by its checked type or its value
            // (`real(n)`), makes the operation a float one; an integer beside
            // it is then promoted by value.
            let real_operand =
                process_value_is_real(left, context) || process_value_is_real(right, context);
            let real_type = Some(crate::types::Ty::Real);
            let operation = if real_operand {
                lower_binary_operator(context.resolved, op, real_type.as_ref(), right_type.as_ref())
            } else {
                lower_binary_operator(context.resolved, op, left_type.as_ref(), right_type.as_ref())
            };
            let (left, right) = if is_float_operation(&operation) {
                (
                    promote_to_real(left, span, context),
                    promote_to_real(right, span, context),
                )
            } else {
                (left, right)
            };
            ProcessValueKind::Binary {
                operation,
                left,
                right,
            }
        }
        ast::Expr::IfExpr {
            cond, then, els, ..
        } => ProcessValueKind::Select {
            condition: value_ref(cond, process, context),
            then_value: value_ref_with_type(then, process, context, ty.as_ref()),
            else_value: value_ref_with_type(els, process, context, ty.as_ref()),
        },
        ast::Expr::Match {
            scrutinee, arms, ..
        } => {
            let scrutinee_type = context.typed.expr_type(ast::expr_span(scrutinee)).cloned();
            // Arms that are conditions (`match_needs_guards`) fold into a
            // first-match chain of selects, last arm innermost.
            if match_needs_guards(arms, scrutinee_type.as_ref(), context) {
                let scrutinee = lower_scrutinee(scrutinee, process, context);
                // Without a `_`, the arms are taken to cover the scrutinee
                // (the checker says when they do not): the last one is the
                // fallback rather than a value no arm produces.
                let mut result = (missing_value(span, context), span);
                let covered = !arms.iter().any(|arm| pattern_has_wildcard(&arm.pattern));
                for (position, arm) in arms.iter().enumerate().rev() {
                    let last = covered && position + 1 == arms.len();
                    let value = match arm.value_expr() {
                        Some(value) => (
                            value_ref_with_type(value, process, context, ty.as_ref()),
                            ast::expr_span(value),
                        ),
                        None => (missing_value(arm.span, context), arm.span),
                    };
                    result = if last || pattern_has_wildcard(&arm.pattern) {
                        value
                    } else {
                        let Some(condition) = scrutinee_condition(
                            &arm.pattern,
                            &scrutinee,
                            arm.span,
                            process,
                            context,
                        ) else {
                            return unsupported_process_value(span, ty.as_ref(), context);
                        };
                        inline_select_value(arm.span, condition, value, result, context)
                            .unwrap_or_else(|| {
                                (unsupported_process_value(span, ty.as_ref(), context), span)
                            })
                    };
                }
                return result.0;
            }
            let scrutinee = value_ref(scrutinee, process, context);
            let arms = arms
                .iter()
                .map(|arm| {
                    let value = match arm.value_expr() {
                        Some(value) => value_ref_with_type(value, process, context, ty.as_ref()),
                        None => missing_value(arm.span, context),
                    };
                    ProcessValueMatchArm {
                        pattern: lower_pattern(&arm.pattern, scrutinee_type.as_ref(), context),
                        value,
                        span: arm.span,
                    }
                })
                .collect();
            ProcessValueKind::Match { scrutinee, arms }
        }
        ast::Expr::Call {
            callee,
            type_args,
            args,
            bang,
            ..
        } => {
            let callee_expression = callee.as_ref();
            let callee = value_ref(callee, process, context);
            let receiver = match context.process_ir.values[callee.0 as usize].kind {
                ProcessValueKind::Field { base, .. } => Some(base),
                _ => None,
            };
            // The callee's declared parameters type the arguments, as when
            // the call inlines as a value: a literal has no checked type.
            let selected = context.typed.specialized_calls().get(&ast::expr_span(callee_expression));
            let function = match (selected, callee_expression) {
                (Some(id), _) => context.functions.impl_method(*id),
                (None, ast::Expr::Field { field, .. }) => receiver
                    .and_then(|receiver| process_value_type(receiver, context))
                    .and_then(|ty| process_impl_owner(&ty, context))
                    .and_then(|owner| {
                        context.functions.get_associated_of(Some(owner), &field.text)
                    }),
                (None, callee) => context.functions.get(callee),
            };
            let declared = match function {
                Some(function)
                    if function.params.iter().filter(|p| !p.is_self).count() == args.len() =>
                {
                    function
                        .params
                        .iter()
                        .filter(|parameter| !parameter.is_self)
                        .map(|parameter| {
                            let ty = parameter.ty.as_ref()?;
                            // `bounce<unsigned<8>>(42)`: a parameter of type
                            // `T` takes the written type argument (#389).
                            let explicit = match ty {
                                ast::Type::Path(path) if path.segments.len() == 1 => function
                                    .generics
                                    .params
                                    .iter()
                                    .zip(type_args)
                                    .find(|(generic, _)| {
                                        generic.name.text == path.segments[0].text
                                    })
                                    .and_then(|(_, argument)| argument.as_type()),
                                _ => None,
                            };
                            process_declared_type(explicit.as_ref().unwrap_or(ty), context)
                        })
                        .collect::<Vec<_>>()
                }
                _ => args
                    .iter()
                    .map(|argument| context.typed.expr_type(ast::expr_span(argument)).cloned())
                    .collect(),
            };
            let mut arguments = lower_call_arguments(args, &declared, receiver, process, context);
            // A call of a function in itself stays one: what it passes is
            // checked here, where any other is as it is expanded.
            if let Some(function) = function.filter(|function| {
                (context.inline_functions.iter()).any(|active| active.declaration == function.span)
            }) {
                let parameters = (function.params.iter()).filter(|parameter| !parameter.is_self);
                for (argument, parameter) in arguments.iter_mut().zip(parameters) {
                    if !function_writes_parameter(function, Some(parameter)) {
                        let ty = parameter.ty.as_ref();
                        *argument = ranges::declared(*argument, ty, process, context);
                    }
                }
            }
            // A deferred call must own the result shape even if no value
            // inlining occurred (for example, recursive fixed-array returns).
            let bare = match ty.as_ref() {
                None | Some(crate::types::Ty::Named(_, None)) => true,
                Some(ty) => !is_concrete_type(ty, context),
            };
            if let Some(function) = function.filter(|function| bare && function.body.is_some()) {
                let actual =
                    cfg_calls::call_generic_arguments(function, receiver, &arguments, process, context, span);
                let scope = DeclaredTypes {
                    resolved: context.resolved,
                    functions: context.functions,
                    typed: context.typed,
                    parameters: context.parameters,
                    arguments: &actual,
                };
                if let Some(result) = function.ret.as_ref()
                    .and_then(|ret| declared_source_type(ret, &scope))
                    .filter(|result| is_concrete_type(result, context))
                {
                    ty = Some(result);
                }
            }
            // A Siox function inlines with the call's checked type, so its
            // explicit type arguments (`Helper::bounce<unsigned<8>>(42)`)
            // are already applied; kept, they stopped the inlining (#389).
            let siox_body = function.is_some_and(|function| function.body.is_some());
            let type_arguments = if type_args.is_empty() || siox_body {
                Vec::new()
            } else {
                // Explicit type arguments are currently accepted only by
                // `read<T>`, whose expression type is exactly `T`.
                ty.iter().cloned().collect()
            };
            ProcessValueKind::Call {
                callee,
                type_arguments,
                arguments,
                bang: *bang,
            }
        }
        ast::Expr::Construct {
            args,
            spread,
            ty: written,
            ..
        } => {
            // `Pair { .. }` names its type: an argument of a generic method
            // (`d.transform(Pair { .. })`) had no expected type, and the
            // construct had no layout (#234).
            if ty.is_none() {
                ty = written
                    .as_ref()
                    .and_then(|written| process_declared_type(written, context));
            }
            // `Buffer<3> { .data = [10, 20, 30] }`: a generic struct's fields
            // take their types from the written arguments, or `[10, 20, 30]`
            // has no element type (#454).
            let layout_fields = ty
                .as_ref()
                .and_then(|ty| process_aggregate_layout_for_type(ty, span, context))
                .or_else(|| {
                    written
                        .as_ref()
                        .and_then(|written| generic_struct_layout(written, span, context))
                })
                .and_then(|layout| match layout.kind {
                    LayoutKind::Struct { fields, .. } => Some(fields),
                    _ => None,
                });
            let mut positional = 0usize;
            let fields = args
                .iter()
                .map(|field| {
                    let field_index = match &field.field {
                        Some(name) => layout_fields.as_ref().and_then(|fields| {
                            fields
                                .iter()
                                .position(|candidate| candidate.name == name.text)
                        }),
                        None => {
                            let index = positional;
                            positional = positional.saturating_add(1);
                            Some(index)
                        }
                    };
                    let field_type = field_index
                        .and_then(|index| layout_fields.as_ref()?.get(index))
                        .and_then(|field| {
                            process_type_from_layout(&field.layout, context.functions)
                        });
                    ProcessAggregateField {
                        name: field.field.as_ref().map(|name| name.text.clone()),
                        value: field.value.as_ref().map(|value| {
                            let lowered =
                                value_ref_with_type(value, process, context, field_type.as_ref());
                            // A fixed value for a runtime field (`.s = "world"`
                            // of a `String`, `(42, "hello")`) becomes a runtime
                            // one, as a `let` of it does (#440).
                            let runtime_field = matches!(
                                &field_type,
                                Some(crate::types::Ty::Array { len: 0, family: None, .. })
                            );
                            if runtime_field
                                && !process_value_is_runtime_string(lowered, process, context)
                            {
                                runtime_array_copy(lowered, field_type.as_ref(), context)
                            } else {
                                lowered
                            }
                        }),
                        span: field.span,
                    }
                })
                .collect();
            let spread = spread
                .as_deref()
                .map(|value| value_ref_with_type(value, process, context, ty.as_ref()));
            ProcessValueKind::Construct {
                ty: ty.clone(),
                fields,
                spread,
            }
        }
        ast::Expr::Concat { parts, .. }
            if matches!(
                ty.as_ref(),
                Some(crate::types::Ty::Named(definition, ..))
                    if context.resolved.kind_of(*definition)
                        == Some(crate::resolve::DefKind::Struct)
            ) =>
        {
            let layout_fields = ty
                .as_ref()
                .and_then(|ty| process_aggregate_layout_for_type(ty, span, context))
                .and_then(|layout| match layout.kind {
                    LayoutKind::Struct { fields, .. } => Some(fields),
                    _ => None,
                });
            ProcessValueKind::Construct {
                ty: ty.clone(),
                fields: parts
                    .iter()
                    .enumerate()
                    .map(|(index, part)| {
                        let field_type = layout_fields
                            .as_ref()
                            .and_then(|fields| fields.get(index))
                            .and_then(|field| {
                                process_type_from_layout(&field.layout, context.functions)
                            });
                        ProcessAggregateField {
                            name: None,
                            value: Some(value_ref_with_type(
                                part,
                                process,
                                context,
                                field_type.as_ref(),
                            )),
                            span: ast::expr_span(part),
                        }
                    })
                    .collect(),
                spread: None,
            }
        }
        // A tuple is a value only as a `match` scrutinee or an assignment
        // target, which are lowered position by position; everywhere else it
        // was rewritten to a struct literal before lowering.
        ast::Expr::Tuple { .. } => ProcessValueKind::Invalid,
        ast::Expr::Concat { parts, .. } => {
            match element_array_concat(parts, ty.as_ref(), process, context) {
                Some(elements) => ProcessValueKind::Array(elements),
                None => {
                    // A character is an element of the array being built.
                    let element = match ty.as_ref() {
                        Some(array @ crate::types::Ty::Array { elem, .. })
                            if is_packed_array(array, span, context) =>
                        {
                            Some(elem.as_ref().clone())
                        }
                        _ => None,
                    };
                    ProcessValueKind::Concat(
                        parts
                            .iter()
                            .map(|part| match (part, &element) {
                                (ast::Expr::CharLit { .. }, Some(element)) => {
                                    value_ref_with_type(part, process, context, Some(element))
                                }
                                _ => value_ref(part, process, context),
                            })
                            .collect(),
                    )
                }
            }
        }
        ast::Expr::Array { elems, .. } => {
            let expected_elem = match contextual_type {
                Some(crate::types::Ty::Array { elem, .. }) => Some(elem.as_ref().clone()),
                _ => None,
            };
            // `[d, d]` of `unsigned<W>`s is checked with `W` open: the
            // place it is written to says how wide its elements are.
            if let (
                Some(crate::types::Ty::Array { len: have, .. }),
                Some(expected @ crate::types::Ty::Array { len: wanted, .. }),
            ) = (ty.as_ref(), contextual_type)
            {
                let placed = have == wanted
                    && ty.as_ref().is_some_and(holds_open_vector)
                    && !holds_open_vector(expected);
                if placed {
                    ty = Some(expected.clone());
                }
            }
            let element_type = expected_elem.clone().or_else(|| match ty.as_ref() {
                Some(crate::types::Ty::Array { elem, .. }) => Some(elem.as_ref().clone()),
                _ => None,
            });
            let runtime_elem = element_type.as_ref().is_some_and(|elem| {
                runtime_array_element(Some(elem)).is_some() || is_runtime_string_ty(elem, context)
            });
            if !elems.is_empty()
                && (runtime_elem
                    || matches!(ty, None | Some(crate::types::Ty::Array { len: 0, .. })))
            {
                if let (Some(elem), Ok(len)) = (element_type.clone(), u32::try_from(elems.len())) {
                    ty = Some(crate::types::Ty::Array {
                        elem: Box::new(elem),
                        len,
                        family: None,
                        low: 0,
                    });
                }
            }
            let mut lowered: Vec<ProcessValueId> = Vec::with_capacity(elems.len());
            for element in elems {
                let before = lowering_marks(context);
                let value = value_ref_with_type(element, process, context, element_type.as_ref());
                let value = if runtime_elem {
                    runtime_array_copy(value, element_type.as_ref(), context)
                } else {
                    repeated_literal(value, &lowered, before, context).unwrap_or(value)
                };
                lowered.push(value);
            }
            ProcessValueKind::Array(lowered)
        }
    };

    // A local of the CFG under construction is not in process_ir.processes
    // yet, so later lookups through the arena cannot find its declaration.
    // Give the read its declared type now: a `print!` argument has no
    // checked expression type, and an untyped `unsigned` local had no
    // display kind, so its `print!` was rejected.
    if ty.is_none() {
        if let ProcessValueKind::Local { local, .. } = &kind {
            ty = process.locals.get(local.0 as usize).and_then(|local| {
                local.ty.clone().or_else(|| {
                    local
                        .layout
                        .as_ref()
                        .and_then(|layout| process_type_from_layout(layout, context.functions))
                })
            });
        }
    }
    ty = ty.or_else(|| process_kind_type(&kind, context));
    let width = source_value_width(&kind, ty.as_ref(), process, context);
    if let ProcessValueKind::Concat(parts) = &kind {
        // Concatenation evaluates its parts at their own widths, then the
        // consumer resizes the result; its target cannot enlarge a part.
        // A plain array keeps its elements whole; a vector's are one bit each.
        let field = match ty.as_ref() {
            Some(array @ crate::types::Ty::Array { family: None, .. }) => {
                process_layout_for_type(array, span, context).and_then(|layout| match layout.kind {
                    LayoutKind::Packed { field, .. } => Some(field),
                    _ => None,
                })
            }
            _ => None,
        };
        let natural = parts.iter().try_fold(0u32, |width, part| {
            let logic = process_value_type(*part, context)
                .filter(|ty| matches!(ty, crate::types::Ty::Named(_, _)))
                .and_then(|ty| process_type_key(&ty, context))
                .is_some_and(|key| context.design.logic_encodings.contains_key(&key));
            width.checked_add(if logic {
                field.unwrap_or(1)
            } else {
                context.process_ir.values.get(part.0 as usize)?.bit_width?
            })
        });
        if let Some(natural) = natural {
            let target = ty.clone();
            if let Some(crate::types::Ty::Array { len, .. }) = &mut ty {
                *len = natural / field.unwrap_or(1);
            }
            let value = push_value(span, ty, Some(natural), kind, context);
            return match (target, width) {
                (Some(target), Some(width)) if width != natural => push_converted(
                    span,
                    target,
                    width,
                    ProcessValueKind::RawResize { operand: value },
                    context,
                ),
                _ => value,
            };
        }
    }
    // The CFG under construction is not yet in process_ir.processes. Bind
    // local reads to its declaration now so nested fields/indices retain the
    // concrete layout during source lowering, not only after CFG publication.
    // `Box<integer> { .. }` names its arguments, which its checked type
    // drops: its layout comes from the written type, as a local's does.
    // Without it the value had no width and did not lower (#454).
    let written_generic = match expression {
        ast::Expr::Construct {
            ty: Some(written @ ast::Type::Generic { .. }),
            ..
        } => generic_struct_layout(written, span, context),
        _ => None,
    };
    let local_layout = match &kind {
        _ if written_generic.is_some() => written_generic,
        ProcessValueKind::Local { local, .. } => process
            .locals
            .get(local.0 as usize)
            .and_then(|local| local.layout.clone()),
        ProcessValueKind::Field { base, field } => {
            field_layout(*base, field, process, context.process_ir)
                .cloned()
                .or_else(|| {
                    process_aggregate_layout_for_type(ty.as_ref()?, span, context)
                        .filter(|layout| layout.bit_width().is_some())
                })
        }
        ProcessValueKind::Call {
            callee: callee_value,
            arguments,
            ..
        } => match expression {
            // A deferred method call returning its receiver's type has the
            // receiver's format, as an inlined one does (`x.sqrt().to_real()`
            // reads the result's `self'high`).
            ast::Expr::Call { callee, .. } => match (
                callee.as_ref(),
                &context.process_ir.values[callee_value.0 as usize].kind,
            ) {
                (ast::Expr::Field { field, .. }, ProcessValueKind::Field { base, .. }) => {
                    let receiver = *base;
                    let function = if let Some(id) = context
                        .typed
                        .specialized_calls()
                        .get(&ast::expr_span(callee))
                    {
                        context.functions.impl_method(*id)
                    } else {
                        process_value_type(receiver, context)
                            .and_then(|ty| process_impl_owner(&ty, context))
                            .and_then(|owner| {
                                context
                                    .functions
                                    .get_associated_of(Some(owner), &field.text)
                            })
                    };
                    function.and_then(|function| {
                        if returns_receiver_type(function, receiver, context) {
                            operand_source_layout(receiver, process, context)
                        } else {
                            unsized_call_layout(
                                function,
                                ast::expr_span(expression),
                                Some(receiver),
                                arguments,
                                process,
                                context,
                            )
                            .or_else(|| {
                                applied_return_layout(
                                    function,
                                    Some(receiver),
                                    arguments,
                                    span,
                                    process,
                                    context,
                                )
                            })
                        }
                    })
                }
                _ => context.functions.get(callee).and_then(|function| {
                    unsized_call_layout(
                        function,
                        ast::expr_span(expression),
                        None,
                        arguments,
                        process,
                        context,
                    )
                    .or_else(|| {
                        applied_return_layout(function, None, arguments, span, process, context)
                    })
                }),
            },
            _ => None,
        }
        .or_else(|| {
            // Deferred calls have not populated their CFG result locals yet.
            // Their checked, sized aggregate result still has the shape used
            // by projections and format operands built before CFG expansion.
            process_aggregate_layout_for_type(ty.as_ref()?, span, context)
                .filter(|layout| layout.bit_width().is_some())
        }),
        // `Boxed { .val = x }` of a generic struct, inside an inlined
        // `wrap<T>`: `Boxed<T>` has no declared layout, so its field values
        // give it one. Without it the construct did not lower (#204).
        ProcessValueKind::Construct {
            ty: Some(struct_type @ crate::types::Ty::Named(..)),
            fields,
            spread: None,
        } if process_aggregate_layout_for_type(struct_type, span, context).is_none() => (|| {
            let fields = fields
                .iter()
                .map(|field| {
                    Some(crate::ir::LayoutField {
                        name: field.name.clone()?,
                        direction: None,
                        layout: operand_source_layout(field.value?, process, context)?,
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some(SourceLayout {
                span,
                kind: LayoutKind::Struct {
                    name: process_type_key(struct_type, context)?,
                    view: None,
                    owner: process_impl_owner(struct_type, context),
                    overlay: context.functions.is_sum_overlay(&fields),
                    fields,
                },
            })
        })(
        ),
        _ => None,
    };
    let width = match (&kind, &local_layout) {
        (ProcessValueKind::Call { .. } | ProcessValueKind::Field { .. }, Some(layout))
            if layout.packed_width().is_some() =>
        {
            layout.packed_width()
        }
        _ => width.or_else(|| local_layout.as_ref().and_then(SourceLayout::packed_width)),
    };
    let id = push_value(span, ty, width, kind, context);
    if local_layout.is_some() {
        context.process_ir.value_layouts[id.0 as usize] = local_layout;
    }
    id
}

/// The shape of a call to a function with an unsized result (`-> Logic[]`),
/// which its body sets: a returned `let`'s declared type, or a returned
/// parameter's argument.
fn unsized_call_layout(
    function: &ast::FnDecl,
    span: crate::diag::Span,
    receiver: Option<ProcessValueId>,
    arguments: &[ProcessValueId],
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<SourceLayout> {
    unsized_call_layout_inner(function, span, receiver, arguments, process, context, 0)
}

fn unsized_call_layout_inner(
    function: &ast::FnDecl,
    span: crate::diag::Span,
    receiver: Option<ProcessValueId>,
    arguments: &[ProcessValueId],
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
    depth: usize,
) -> Option<SourceLayout> {
    if depth > 8 {
        return None;
    }
    let declared = process_declared_type(function.ret.as_ref()?, context)?;
    if !matches!(declared, crate::types::Ty::Array { len: 0, .. }) {
        return None;
    }
    let parameters = function
        .params
        .iter()
        .filter(|parameter| !parameter.is_self);
    let resolve_param = |name: &str| -> Option<ProcessValueId> {
        if name == "self" {
            return receiver;
        }
        let index = parameters
            .clone()
            .position(|parameter| parameter.name.as_ref().is_some_and(|n| n.text == name))?;
        arguments.get(index).copied()
    };
    // Follow a thin forwarding wrapper (`impl Into<Logic[]> for unsigned { fn
    // into() -> Logic[] { return elements(self); } }`) to the callee that
    // declares the returned local's length (#542).
    if let Some(body) = &function.body {
        if let [ast::Stmt::Return {
            value:
                Some(ast::Expr::Call {
                    callee,
                    args,
                    bang: false,
                    ..
                }),
            ..
        }] = body.stmts.as_slice()
        {
            if let Some(helper) = context.functions.get(callee) {
                let forwarded: Option<Vec<ProcessValueId>> = args
                    .iter()
                    .map(|arg| match arg {
                        ast::Expr::Path(path) if path.segments.len() == 1 => {
                            resolve_param(&path.segments[0].text)
                        }
                        _ => None,
                    })
                    .collect();
                if let Some(forwarded) = forwarded {
                    if let Some(layout) = unsized_call_layout_inner(
                        helper,
                        span,
                        None,
                        &forwarded,
                        process,
                        context,
                        depth + 1,
                    ) {
                        return Some(layout);
                    }
                }
            }
        }
    }
    super::source_bindings::returned_shapes(function)
        .into_iter()
        .find_map(|(name, ty)| match ty {
            Some(ty) => {
                if let Some(declared) = process_declared_type(ty, context) {
                    if let Some(mut layout) = process_layout_for_type(&declared, span, context) {
                        if apply_process_declared_ranges(
                            &mut layout,
                            ty,
                            context,
                            &mut Default::default(),
                        )
                        .is_some()
                            && layout.bit_width().is_some()
                        {
                            return Some(layout);
                        }
                    }
                }
                // `let r: Logic[value'length]; return r;` where `value` is a
                // parameter or `self` with a known layout (#542).
                if let ast::Type::Indexed {
                    base,
                    index: Some(index),
                    ..
                } = ty
                {
                    if let ast::Expr::SysAttr {
                        base: attr_base,
                        attr,
                        ..
                    } = index.as_ref()
                    {
                        if attr.text == "length" {
                            if let ast::Expr::Path(path) = attr_base.as_ref() {
                                if path.segments.len() == 1 {
                                    let arg = resolve_param(&path.segments[0].text)?;
                                    let len = operand_source_layout(arg, process, context)?
                                        .index_range()?
                                        .len()?;
                                    let elem = process_declared_type(base, context)?;
                                    let sized = crate::types::Ty::Array {
                                        elem: Box::new(elem),
                                        len: u32::try_from(len).ok().filter(|n| *n > 0)?,
                                        family: None,
                                        low: 0,
                                    };
                                    return process_layout_for_type(&sized, span, context);
                                }
                            }
                        }
                    }
                }
                None
            }
            None => {
                let argument = resolve_param(name)?;
                // A string literal argument is its `Char[N]`, whatever the
                // `string` parameter typed it as (#737).
                if let ProcessValueKind::String(text) =
                    &context.process_ir.values[argument.0 as usize].kind
                {
                    let sized = crate::types::Ty::Array {
                        elem: Box::new(crate::types::Ty::Char),
                        len: u32::try_from(text.chars().count())
                            .ok()
                            .filter(|n| *n > 0)?,
                        family: None,
                        low: 0,
                    };
                    return process_layout_for_type(&sized, span, context);
                }
                operand_source_layout(argument, process, context)
            }
        })
}

/// Insert one already-lowered value node.
fn truncate_process_values(context: &mut LoweringContext<'_>, length: usize) {
    context.cfg_call_cache.truncate(length);
    context.shown_calls.truncate(length);
    let selected = &mut context.selected_operator_calls;
    selected.truncate(selected.partition_point(|(call, _)| (call.0 as usize) < length));
    // A call lowered for a dropped attempt is lowered again: its number is
    // soon that of another value, even one that reads it.
    let kept = |value: &mut ProcessValueId| (value.0 as usize) < length;
    context.shared_calls.retain(|_, value| kept(value));
    context.process_ir.values.truncate(length);
    context.process_ir.value_layouts.truncate(length);
    let mut called = context.called_bodies.borrow_mut();
    let bodies = called.ends.partition_point(|end| *end <= length);
    called.ends.truncate(bodies);
    called.bodies.truncate(bodies);
    (called.known).retain(|_, body| body.is_none_or(|body| (body as usize) < bodies));
    drop(called);
    // Shared bodies and recorded calls built in the removed range go too.
    // Bodies are appended as they complete, so only a tail is ever removed.
    let process_ir = &mut *context.process_ir;
    process_ir
        .functions
        .retain(|function| (function.result.0 as usize) < length);
    let functions = process_ir.functions.len() as u32;
    process_ir
        .calls
        .retain(|call| (call.value.0 as usize) < length && call.function.0 < functions);
    context
        .shared_functions
        .borrow_mut()
        .retain(|_, shared| shared.is_none_or(|id| id.0 < functions));
}

/// Whether a layout is an array whose elements share one register.
fn is_plain_packed(layout: &SourceLayout) -> bool {
    matches!(&layout.kind, LayoutKind::Packed { family, .. } if family.is_empty())
}

/// Whether the elements of a fixed array share one register.
fn is_packed_array(
    ty: &crate::types::Ty,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
) -> bool {
    let crate::types::Ty::Array {
        elem, family: None, ..
    } = ty
    else {
        return false;
    };
    let one = crate::types::Ty::Array {
        elem: elem.clone(),
        len: 1,
        family: None,
        low: 0,
    };
    process_layout_for_type(&one, span, context)
        .is_some_and(|layout| matches!(layout.kind, LayoutKind::Packed { .. }))
}

/// `{ v[3..0], '1' }` into a `[Bit; N]`/`[Logic; N]`: the parts' elements in
/// order (a slice as written, a whole array from `'left`), as the elements
/// of an array value. `None` for a packed (numeric) target.
fn element_array_concat(
    parts: &[ast::Expr],
    ty: Option<&crate::types::Ty>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<Vec<crate::ir::ProcessValueId>> {
    let Some(crate::types::Ty::Array {
        elem, family: None, ..
    }) = ty
    else {
        return None;
    };
    // Any element with a packed form: a nominal one (`Bit`), a kernel one
    // (`integer[4]`, #158) or a vector (`unsigned<8>[4]`).
    let element_layout = process_layout_for_type(elem, ast::expr_span(&parts[0]), context);
    if is_packed_array(ty?, ast::expr_span(&parts[0]), context) {
        return None;
    }
    // A struct or array element too (`[Pair; 4]`, `[[unsigned<8>; 4]; 4]`, #182):
    // anything with a packed width.
    let element_width = match element_layout.as_ref().map(|layout| &layout.kind) {
        Some(
            LayoutKind::Scalar { .. }
            | LayoutKind::Packed { .. }
            | LayoutKind::Struct { .. }
            | LayoutKind::Array { .. },
        ) => element_layout.as_ref()?.field_width()?,
        _ => return None,
    };
    let range_of = |value: crate::ir::ProcessValueId, context: &mut LoweringContext<'_>| {
        match operand_source_layout(value, process, context)?.kind {
            LayoutKind::Array {
                range: Some(range), ..
            } => Some((range.left, range.right)),
            _ => None,
        }
    };
    let mut elements = Vec::new();
    for part in parts {
        let span = ast::expr_span(part);
        let (base, labels) = match part {
            ast::Expr::Index { base, index, .. }
                if matches!(
                    index.as_ref(),
                    ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
                ) =>
            {
                let base = value_ref(base, process, context);
                let (declared_left, declared_right) = range_of(base, context)?;
                let (left, right) = match index.as_ref() {
                    ast::Expr::Range { lo, hi, .. } => (Some(&**lo), Some(&**hi)),
                    ast::Expr::PartialRange { lo, hi, .. } => (lo.as_deref(), hi.as_deref()),
                    _ => unreachable!(),
                };
                let mut bound = |bound: Option<&ast::Expr>, default| match bound {
                    Some(bound) => constant_integer(value_ref(bound, process, context), context),
                    None => Some(default),
                };
                let left = bound(left, declared_left)?;
                let right = bound(right, declared_right)?;
                (base, crate::ir::loop_range(left, right))
            }
            _ => {
                let value = value_ref_with_type(part, process, context, Some(elem));
                match range_of(value, context) {
                    Some((left, right)) => (value, crate::ir::loop_range(left, right)),
                    None => {
                        elements.push(value);
                        continue;
                    }
                }
            }
        };
        for label in labels {
            let index = push_value(
                span,
                Some(crate::types::Ty::Integer),
                Some(64),
                ProcessValueKind::Number(ProcessNumber::Integer(vec![label as u64])),
                context,
            );
            let element = push_value(
                span,
                Some(elem.as_ref().clone()),
                Some(element_width),
                ProcessValueKind::Index { base, index },
                context,
            );
            context.process_ir.value_layouts[element.0 as usize] = element_layout.clone();
            elements.push(element);
        }
    }
    Some(elements)
}

/// The declared layout of the value that `signal` alone stores: its own,
/// or, where the value is of another shape (a struct of one field, whose
/// field is its only leaf), the enclosing declaration's that has no other
/// leaf.
fn stored_value_layout<'a>(
    signal: SignalId,
    ty: Option<&crate::types::Ty>,
    span: crate::diag::Span,
    context: &'a LoweringContext<'_>,
) -> Option<&'a SourceLayout> {
    let design = context.design;
    let path = &design.signals.get(signal.0 as usize)?.path;
    let own = design.source_layouts.get(path);
    let Some(typed) = stored_type_layout(ty, span, context) else {
        return own;
    };
    let shape = |layout: &SourceLayout| same_stored_shape(layout, &typed);
    if own.is_some_and(shape) {
        return own;
    }
    // Only this signal under the enclosing path: derived signals (`$meta`,
    // `$driver`) aside.
    let alone = |prefix: &str| {
        design.signals.iter().enumerate().all(|(index, other)| {
            index == signal.0 as usize
                || other.path.contains('$')
                || !(other.path == prefix
                    || (other.path.strip_prefix(prefix))
                        .is_some_and(|rest| rest.starts_with(['.', '['])))
        })
    };
    // A struct of one field of its own type (`Box<Box<T>>`) is of that
    // field's shape by name: the one whose fields are of the type's too is
    // the value, the innermost by name where none is.
    let mut named = None;
    let mut prefix = path.as_str();
    while let Some(end) = prefix.rfind(['.', '[']) {
        prefix = &prefix[..end];
        if !alone(prefix) {
            break;
        }
        let Some(layout) = (design.source_layouts.get(prefix)).filter(|layout| shape(layout))
        else {
            continue;
        };
        if same_stored_fields(layout, &typed) {
            return Some(layout);
        }
        named = named.or(Some(layout));
    }
    named.or(own)
}

/// The declared layout of the value a group of signals stores, where it is
/// a struct: the declaration over exactly those leaves that is of the
/// value's struct (`c: Container<Pair>`, not the `Pair` that is its one
/// field). `None` leaves the backend to find it.
fn group_value_layout<'a>(
    signals: &[SignalId],
    ty: Option<&crate::types::Ty>,
    span: crate::diag::Span,
    context: &'a LoweringContext<'_>,
) -> Option<&'a SourceLayout> {
    let typed = stored_type_layout(ty, span, context)?;
    let design = context.design;
    let leaves = (signals.iter())
        .map(|signal| design.signals.get(signal.0 as usize))
        .collect::<Option<Vec<_>>>()?;
    let width = leaves.iter().map(|leaf| leaf.width).sum::<u32>();
    let first = leaves.first()?.path.as_str();
    let under = |prefix: &str| {
        leaves.iter().all(|leaf| {
            (leaf.path.strip_prefix(prefix)).is_some_and(|rest| rest.starts_with(['.', '[']))
        })
    };
    // From the innermost declaration over all of them outwards, while one
    // holds no more than they do.
    for (at, _) in first
        .match_indices(['.', '['])
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let prefix = &first[..at];
        if !under(prefix) {
            continue;
        }
        let Some(layout) = design.source_layouts.get(prefix) else {
            continue;
        };
        if layout.packed_width() != Some(width) {
            return None;
        }
        if same_stored_shape(layout, &typed) {
            return Some(layout);
        }
    }
    None
}

/// The layout a value of `ty` has, where a declaration enclosing the
/// signals that store it may be of another shape: a struct, or an array
/// of unpacked elements.
fn stored_type_layout(
    ty: Option<&crate::types::Ty>,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
) -> Option<SourceLayout> {
    match ty? {
        named @ crate::types::Ty::Named(..) => struct_layout_with_arguments(named, span, context)
            .or_else(|| process_layout_for_type(named, span, context)),
        array @ crate::types::Ty::Array {
            family: None, len, ..
        } if *len > 0 => process_layout_for_type(array, span, context),
        _ => None,
    }
}

/// Whether a declared layout is of the shape a value's type lays out: the
/// same kind, a struct of the same name, an array of as many elements.
fn same_stored_shape(layout: &SourceLayout, typed: &SourceLayout) -> bool {
    match (&layout.kind, &typed.kind) {
        (LayoutKind::Struct { name, .. }, LayoutKind::Struct { name: other, .. }) => name == other,
        (LayoutKind::Array { range, .. }, LayoutKind::Array { range: other, .. }) => {
            range.as_ref().and_then(|range| range.len())
                == other.as_ref().and_then(|other| other.len())
        }
        (kind, other) => std::mem::discriminant(kind) == std::mem::discriminant(other),
    }
}

/// Whether a declared layout is of a type's shape through its fields: a
/// struct's are of the type's fields' shapes, in order.
fn same_stored_fields(layout: &SourceLayout, typed: &SourceLayout) -> bool {
    match (&layout.kind, &typed.kind) {
        (
            LayoutKind::Struct { fields, .. },
            LayoutKind::Struct {
                fields: typed_fields,
                ..
            },
        ) => {
            same_stored_shape(layout, typed)
                && fields.len() == typed_fields.len()
                && (fields.iter().zip(typed_fields)).all(|(field, typed)| {
                    field.name == typed.name && same_stored_fields(&field.layout, &typed.layout)
                })
        }
        _ => same_stored_shape(layout, typed),
    }
}

fn push_value(
    span: crate::diag::Span,
    ty: Option<crate::types::Ty>,
    width: Option<u32>,
    kind: ProcessValueKind,
    context: &mut LoweringContext<'_>,
) -> crate::ir::ProcessValueId {
    match &kind {
        ProcessValueKind::Index { base, index } => {
            if let Some(entry) = tabulated_entry(*base, *index, span, &ty, context) {
                return entry;
            }
        }
        ProcessValueKind::Field { base, field } => {
            if let Some(value) = constructed_field(*base, field, context.process_ir) {
                return value;
            }
        }
        _ => {}
    }
    let id = crate::ir::ProcessValueId(context.process_ir.values.len() as u32);
    // Places and projections already have a declaration-owned layout whose
    // labels and direction are more precise than `Ty` (which stores only an
    // array length). Retain a type-derived layout only for values that own
    // their aggregate representation; otherwise `[Bit; 3..0]` would silently
    // become `[Bit; 0..3]` merely because it was read into the arena.
    let mut kind = kind;
    let layout = match &kind {
        // Entity-qualified ports do not enter through a lexical storage node.
        // Carry their declaration's range/nominal shape before indexing; a
        // backend cannot recover a missing source slice from a Range value.
        ProcessValueKind::Signal { signals, state }
            if signals.len() == 1 && !matches!(state, ProcessSignalState::Event) =>
        {
            stored_value_layout(signals[0], ty.as_ref(), span, context).cloned()
        }
        ProcessValueKind::Signal { signals, state }
            if !matches!(state, ProcessSignalState::Event) =>
        {
            group_value_layout(signals, ty.as_ref(), span, context).cloned()
        }
        // A default needs its scalar nominal identity too: a derived enum's
        // first discriminant may be nonzero and can collide by leaf name with
        // another module's enum. LLVM cannot recover that from width alone.
        ProcessValueKind::Default => ty
            .as_ref()
            .and_then(|ty| process_layout_for_type(ty, span, context)),
        ProcessValueKind::Array(_)
        | ProcessValueKind::Construct { .. }
        | ProcessValueKind::String(_) => ty
            .as_ref()
            .and_then(|ty| process_aggregate_layout_for_type(ty, span, context)),
        // The elements an array keeps in one register are codes of its enum,
        // not the bits a vector has.
        ProcessValueKind::Concat(_) => ty
            .as_ref()
            .and_then(|ty| process_aggregate_layout_for_type(ty, span, context))
            .filter(is_plain_packed),
        ProcessValueKind::Index { base, .. } => {
            process_value_source_layout(*base, context.process_ir)
                .filter(|layout| is_plain_packed(layout))
                .and_then(array_element_layout)
        }
        // A recursive call may survive inlining; its aggregate result must
        // already carry a layout before consumers project any field/index.
        ProcessValueKind::Call { .. } => match ty.as_ref() {
            Some(applied @ crate::types::Ty::Named(_, Some(_))) => {
                struct_layout_with_arguments(applied, span, context)
                    .or_else(|| process_layout_for_type(applied, span, context))
            }
            Some(named @ crate::types::Ty::Named(..)) => {
                process_aggregate_layout_for_type(named, span, context)
            }
            Some(
                array @ crate::types::Ty::Array {
                    len, family: None, ..
                },
            ) if *len > 0 => process_layout_for_type(array, span, context),
            _ => None,
        },
        // A match of aggregates (`"one"`/`"two"`, `Char[3]`) has its arms'
        // layout when they share one, as a `Select` does (#778).
        ProcessValueKind::Match { arms, .. } => {
            let mut layouts = arms
                .iter()
                .map(|arm| process_value_source_layout(arm.value, context.process_ir));
            let first = layouts.next().flatten();
            first
                .filter(|first| {
                    layouts.all(|layout| {
                        layout.is_some_and(|layout| process_layout_same_shape(first, layout))
                    })
                })
                .cloned()
        }
        // An element of `string[]` or `integer[][]` is a runtime handle the
        // backend recognizes by its layout (printing it, reading its text).
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::StringIndex,
            ..
        } if matches!(
            ty,
            Some(crate::types::Ty::Array {
                len: 0,
                family: None,
                ..
            })
        ) =>
        {
            ty.as_ref()
                .and_then(|ty| process_layout_for_type(ty, span, context))
        }
        // An element of `Vec<Point>`, `Vec<(A, B)>` or `Vec<integer[2]>` is
        // the composite its type lays out: the runtime keeps it in as many
        // words as it takes, and it read as one word (#424, #470).
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::StringIndex,
            ..
        } => composite_element_layout(ty.as_ref(), span, context),
        // A file read into an array of vectors or structs is stored as one.
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::ReadBinary,
            ..
        } => ty
            .as_ref()
            .and_then(|ty| process_layout_for_type(ty, span, context))
            .filter(|layout| layout.composite_element().is_some()),
        _ => None,
    };
    // The elements of an array that share a register are joined, the first
    // one highest.
    if matches!(&layout, Some(layout) if matches!(layout.kind, LayoutKind::Packed { .. })) {
        if let ProcessValueKind::Array(elements) = kind {
            kind = ProcessValueKind::Concat(elements);
        }
    }
    // Only the composite arm above: a runtime-array element (`rows[0]` of
    // `integer[][]`) is a handle with its own layout, read as one word.
    let composite = matches!(
        kind,
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::StringIndex,
            ..
        }
    ) && composite_element_layout(ty.as_ref(), span, context).is_some();
    // An array of vectors or structs is as wide as its fields.
    let composite = composite || layout.as_ref().is_some_and(SourceLayout::holds_composite);
    let width = if composite {
        layout.as_ref().and_then(SourceLayout::packed_width)
    } else {
        width.or_else(|| layout.as_ref().and_then(SourceLayout::packed_width))
    };
    context.process_ir.value_layouts.resize(id.0 as usize, None);
    context.process_ir.value_layouts.push(layout);
    context.process_ir.values.push(ProcessValue {
        span,
        ty,
        bit_width: width,
        kind,
    });
    id
}

/// Copy a runtime array into a fixed one, `fixed = xs` (#457): the lengths
/// must agree, as a VHDL array assignment's do, and each element is read
/// from the runtime array and written into the fixed array's place. The
/// handle's bits went into the fixed array whole: `fixed[0]` took the handle.
#[allow(clippy::too_many_arguments)]
fn copy_runtime_into_fixed(
    place: impl Fn(&mut ProcessCfg, &mut LoweringContext<'_>) -> Option<ProcessValueId>,
    length: u32,
    element: &crate::types::Ty,
    runtime: ProcessValueId,
    span: crate::diag::Span,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
    context: &mut LoweringContext<'_>,
) -> Option<()> {
    let number = |n: u64, context: &mut LoweringContext<'_>| {
        push_value(
            span,
            Some(crate::types::Ty::Integer),
            Some(64),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![n])),
            context,
        )
    };
    let actual = push_value(
        span,
        Some(crate::types::Ty::Integer),
        Some(64),
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::StringLength,
            arguments: vec![runtime],
        },
        context,
    );
    let expected = number(u64::from(length), context);
    let agree = push_value(
        span,
        None,
        Some(1),
        ProcessValueKind::Binary {
            operation: ProcessBinaryOp::Eq,
            left: actual,
            right: expected,
        },
        context,
    );
    process.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Runtime {
            operation: ProcessRuntimeOp::Assert,
            arguments: vec![agree],
            format: Some(vec![ProcessFormatPart::Text(format!(
                "a runtime array copied into a fixed array of {length} elements must have \
                 {length}"
            ))]),
            span,
        });
    let width =
        process_layout_for_type(element, span, context).and_then(|layout| layout.packed_width());
    for k in 0..length {
        let index = number(u64::from(k), context);
        let read = push_value(
            span,
            Some(element.clone()),
            width,
            ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::StringIndex,
                arguments: vec![runtime, index],
            },
            context,
        );
        let base = place(process, context)?;
        let index = number(u64::from(k), context);
        let target = push_value(
            span,
            Some(element.clone()),
            width,
            ProcessValueKind::Index { base, index },
            context,
        );
        let semantics = process_place_assignment(target, context.process_ir)?;
        process.blocks[block.0 as usize]
            .instructions
            .push(ProcessInstruction::Assign {
                semantics,
                driver_context: None,
                target,
                value: read,
                span,
            });
    }
    Some(())
}

/// A runtime array's text (`ProcessHostValueOp::ArrayText`), when its
/// elements are ones the runtime renders: numbers, `real`, `Char`, runtime
/// strings, `Bool`.
fn runtime_array_text(
    expression: Option<&ast::Expr>,
    value: ProcessValueId,
    debug: bool,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    use crate::types::Ty;
    let ty = process_value_type(value, context).or_else(|| {
        context
            .typed
            .expr_type(ast::expr_span(expression?))
            .filter(|ty| !matches!(ty, Ty::Error))
            .cloned()
    })?;
    let Ty::Array {
        elem,
        len: 0,
        family: None,
        ..
    } = &ty
    else {
        return None;
    };
    let (kind, width) = match elem.as_ref() {
        Ty::Integer => (0, 64),
        Ty::Natural => (1, 64),
        Ty::Real => (2, 64),
        Ty::Char => return None,
        Ty::Array {
            elem: text,
            len: 0,
            family: None,
            ..
        } if matches!(text.as_ref(), Ty::Char) => (4, 64),
        Ty::Array {
            len,
            family: Some(family),
            ..
        } if (1..=64).contains(len) => {
            let signed = crate::types::is_signed_word(context.resolved, *family);
            (if signed { 0 } else { 1 }, *len)
        }
        Ty::Named(definition, ..) if context.resolved.lang_of(*definition) == Some("bool") => {
            (5, 1)
        }
        _ => return None,
    };
    let span = context.process_ir.values[value.0 as usize].span;
    let number = |n: u64, context: &mut LoweringContext<'_>| {
        push_value(
            span,
            Some(Ty::Integer),
            Some(64),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![n])),
            context,
        )
    };
    let arguments = vec![
        value,
        number(kind, context),
        number(u64::from(width), context),
        number(u64::from(debug), context),
    ];
    let text_ty = Ty::Array {
        elem: Box::new(Ty::Char),
        len: 0,
        family: None,
        low: 0,
    };
    let text = push_value(
        span,
        Some(text_ty.clone()),
        Some(64),
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::ArrayText,
            arguments,
        },
        context,
    );
    context.process_ir.value_layouts[text.0 as usize] =
        process_layout_for_type(&text_ty, span, context);
    Some(text)
}

/// The layout of a runtime array's composite element type (a struct, a
/// tuple, a fixed array), which the runtime stores in as many words as it
/// takes; `None` for a scalar, vector or handle element, read as one word.
fn composite_element_layout(
    ty: Option<&crate::types::Ty>,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
) -> Option<crate::ir::SourceLayout> {
    let ty = ty?;
    if matches!(ty, crate::types::Ty::Array { len: 0, .. }) {
        return None;
    }
    process_layout_for_type(ty, span, context).filter(|layout| {
        matches!(
            layout.kind,
            LayoutKind::Struct { .. } | LayoutKind::Array { range: Some(_), .. }
        ) || matches!(&layout.kind, LayoutKind::Packed { family, .. } if family.is_empty())
    })
}

/// Packed width known at the typed source-lowering boundary. Composite
/// runtime values retain their recursive layout elsewhere; this records only
/// the scalar width a direct LLVM operation may rely on.
fn source_value_width(
    kind: &ProcessValueKind,
    ty: Option<&crate::types::Ty>,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<u32> {
    let value_width = |id: &ProcessValueId| context.process_ir.values.get(id.0 as usize)?.bit_width;
    let typed_width = |ty: &crate::types::Ty| {
        ty.bit_width()
            .or_else(|| {
                let crate::types::Ty::Named(definition, ..) = ty else {
                    return None;
                };
                context.functions.enum_width(*definition)
            })
            .or_else(|| {
                let mut widths = context
                    .process_ir
                    .storages
                    .iter()
                    .filter(|storage| storage.ty.as_ref() == Some(ty))
                    .filter_map(|storage| storage.layout.as_ref())
                    .chain(
                        process
                            .locals
                            .iter()
                            .filter(|local| local.ty.as_ref() == Some(ty))
                            .filter_map(|local| local.layout.as_ref()),
                    )
                    .filter_map(SourceLayout::packed_width);
                let first = widths.next()?;
                widths.all(|width| width == first).then_some(first)
            })
    };
    // A place is represented by its declaration-owned frame, not by the
    // kernel type's ordinary expression width. Consumers widen constrained
    // integers through `process_value_at`; recording them as i64 here would
    // make the place disagree with the storage/local object that owns it.
    match kind {
        ProcessValueKind::Local { local, .. } => {
            let local = process.locals.get(local.0 as usize)?;
            return local
                .layout
                .as_ref()
                .and_then(SourceLayout::packed_width)
                .or_else(|| runtime_handle_width(local.layout.as_ref()))
                .or_else(|| local.ty.as_ref().and_then(typed_width))
                .filter(|width| *width != 0);
        }
        ProcessValueKind::Storage(storage) => {
            let storage = context.process_ir.storages.get(storage.0 as usize)?;
            return storage
                .layout
                .as_ref()
                .and_then(SourceLayout::packed_width)
                // A named alias may deliberately retain an opaque source
                // layout while the checked storage type already names its
                // concrete scalar representation. Prefer any declared layout
                // (especially constrained integers), then use that terminal
                // type only when the layout carries no width of its own.
                .or_else(|| runtime_handle_width(storage.layout.as_ref()))
                .or_else(|| storage.ty.as_ref().and_then(typed_width))
                .filter(|width| *width != 0);
        }
        ProcessValueKind::StorageState {
            state: ProcessSignalState::Event,
            ..
        } => return Some(1),
        ProcessValueKind::StorageState { storage, .. } => {
            let storage = context.process_ir.storages.get(storage.0 as usize)?;
            return storage
                .layout
                .as_ref()
                .and_then(SourceLayout::packed_width)
                .or_else(|| runtime_handle_width(storage.layout.as_ref()))
                .or_else(|| storage.ty.as_ref().and_then(typed_width))
                .filter(|width| *width != 0);
        }
        // A DUT port read (`dut.k`) is its signals, typed since the checker
        // names a port's type: a ranged `integer<0..15>` is 4 bits, not 64.
        ProcessValueKind::Signal {
            signals,
            state: ProcessSignalState::Current | ProcessSignalState::Old,
        } => {
            return signals
                .iter()
                .map(|signal| Some(context.design.signals.get(signal.0 as usize)?.width))
                .sum::<Option<u32>>()
                .filter(|width| *width != 0);
        }
        // A `Vec` or `String` field is its runtime handle.
        ProcessValueKind::Field { base, field }
            if field_layout(*base, field, process, context.process_ir).is_some_and(|layout| {
                matches!(layout.kind, LayoutKind::Array { range: None, .. })
            }) =>
        {
            return Some(64);
        }
        // So is an element of a fixed array of them, `[String; 2]` (#871).
        ProcessValueKind::Index { base, index } if holds_handles(*base, *index, context) => {
            return Some(64);
        }
        // A fixed array field is in its struct's frame: `xs` of `struct S {
        // xs: [integer<0..3>; 2] }` is 4 bits, not the 128 of its type.
        ProcessValueKind::Field { base, field } => {
            if let Some(width) = field_layout(*base, field, process, context.process_ir)
                .filter(|layout| matches!(layout.kind, LayoutKind::Array { range: Some(_), .. }))
                .and_then(SourceLayout::packed_width)
            {
                return Some(width);
            }
        }
        _ => {}
    }
    if let ProcessValueKind::Number(ProcessNumber::Integer(words)) = kind {
        let natural = integer_words_width(words)?;
        return Some(
            ty.and_then(&typed_width)
                .map_or(natural, |contextual| natural.max(contextual)),
        );
    }
    if let Some(contextual) = ty.and_then(&typed_width).filter(|width| *width != 0) {
        // `integer` is mathematically unbounded even though its ordinary ABI
        // floor is one word. Preserve a wider operand through value-producing
        // expressions so a multiword literal is not truncated merely because
        // the checker correctly names the result `integer`. Fixed-width
        // families and explicit `integer(value)` conversions deliberately do
        // not take this path.
        let natural = if matches!(ty, Some(crate::types::Ty::Integer)) {
            match kind {
                ProcessValueKind::Unary {
                    operation: ProcessUnaryOp::Neg,
                    operand,
                } => value_width(operand),
                ProcessValueKind::Binary {
                    operation:
                        ProcessBinaryOp::Add
                        | ProcessBinaryOp::Sub
                        | ProcessBinaryOp::Mul
                        | ProcessBinaryOp::Div
                        | ProcessBinaryOp::Rem
                        | ProcessBinaryOp::SignedAdd
                        | ProcessBinaryOp::SignedSub
                        | ProcessBinaryOp::SignedMul
                        | ProcessBinaryOp::SignedDiv
                        | ProcessBinaryOp::SignedRem
                        | ProcessBinaryOp::Shr
                        | ProcessBinaryOp::ArithmeticShr,
                    left,
                    right,
                } => Some(value_width(left)?.max(value_width(right)?)),
                // A constant shifted by a constant keeps every bit (`1 << 100`
                // is multiword); any other kernel integer keeps its width, so
                // `(1 << f) + x` stays the word its local is declared as.
                ProcessValueKind::Binary {
                    operation: ProcessBinaryOp::Shl,
                    left,
                    right,
                } => match crate::ir::process::arena_constant_integer(
                    *left,
                    &context.process_ir.values,
                ) {
                    Some(constant) if constant >= 0 => {
                        shifted_width((128 - constant.leading_zeros()).max(1), *right, context)
                    }
                    _ => value_width(left),
                },
                ProcessValueKind::Select {
                    then_value,
                    else_value,
                    ..
                } => Some(value_width(then_value)?.max(value_width(else_value)?)),
                _ => None,
            }
        } else {
            None
        };
        return Some(natural.map_or(contextual, |natural| contextual.max(natural)));
    }
    let width = match kind {
        ProcessValueKind::Number(ProcessNumber::Integer(words)) => integer_words_width(words),
        ProcessValueKind::Number(ProcessNumber::Real(_))
        | ProcessValueKind::ForeignCall { .. }
        | ProcessValueKind::HostCall { .. }
        | ProcessValueKind::Format { .. } => Some(64),
        // Made of a value that has its width.
        ProcessValueKind::BodyCall { .. } | ProcessValueKind::SharedCall { .. } => None,
        ProcessValueKind::Suffixed { number, .. } => match number {
            ProcessNumber::Integer(_) | ProcessNumber::Real(_) => Some(64),
        },
        ProcessValueKind::BitString { width, .. } => Some(*width),
        // A parameter is pushed with its argument's width.
        ProcessValueKind::Parameter { .. } => None,
        ProcessValueKind::Char(_) => Some(32),
        ProcessValueKind::String(value) => {
            u32::try_from(value.chars().count()).ok()?.checked_mul(32)
        }
        ProcessValueKind::Local { .. }
        | ProcessValueKind::Storage(_)
        | ProcessValueKind::StorageState { .. } => unreachable!("places return above"),
        ProcessValueKind::Signal {
            state: ProcessSignalState::Event,
            ..
        } => Some(1),
        ProcessValueKind::Signal { signals, .. } => {
            signals.iter().try_fold(0u32, |total, signal| {
                total.checked_add(context.design.signal_width(*signal)?)
            })
        }
        ProcessValueKind::BitSlice { high, low, .. } => high.checked_sub(*low)?.checked_add(1),
        ProcessValueKind::PackedSlice { base, left, right } => {
            let count = u32::try_from(left.abs_diff(*right).checked_add(1)?).ok()?;
            let layout = process_value_source_layout(*base, context.process_ir);
            count.checked_mul(layout.map_or(1, SourceLayout::field))
        }
        ProcessValueKind::CheckedIndex { index, .. } => value_width(index),
        ProcessValueKind::TableLookup { table, .. } => context
            .design
            .lookup_tables
            .get(table.0)
            .map(|table| table.element_width),
        ProcessValueKind::Unary { operation, operand } => match operation {
            ProcessUnaryOp::RealToInteger
            | ProcessUnaryOp::IntegerToReal
            | ProcessUnaryOp::IntegerToNatural
            | ProcessUnaryOp::NaturalToInteger
            | ProcessUnaryOp::RealToNatural
            | ProcessUnaryOp::NaturalToReal
            | ProcessUnaryOp::Real(_) => Some(64),
            ProcessUnaryOp::Neg => {
                let natural = value_width(operand)?;
                let literal_sign_headroom = matches!(
                    context
                        .design
                        .process_ir
                        .values
                        .get(operand.0 as usize)
                        .map(|value| &value.kind),
                    Some(ProcessValueKind::Number(ProcessNumber::Integer(_)))
                );
                Some(if literal_sign_headroom {
                    natural.saturating_add(1).min(64.max(natural))
                } else {
                    natural
                })
            }
            ProcessUnaryOp::Not => value_width(operand),
        },
        ProcessValueKind::RawResize { operand } | ProcessValueKind::InlineCall { operand, .. } => {
            value_width(operand)
        }
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } => match operation {
            ProcessBinaryOp::Eq
            | ProcessBinaryOp::Ne
            | ProcessBinaryOp::Lt
            | ProcessBinaryOp::Le
            | ProcessBinaryOp::Gt
            | ProcessBinaryOp::Ge
            | ProcessBinaryOp::SignedLt
            | ProcessBinaryOp::SignedLe
            | ProcessBinaryOp::SignedGt
            | ProcessBinaryOp::SignedGe
            | ProcessBinaryOp::FloatEq
            | ProcessBinaryOp::FloatNe
            | ProcessBinaryOp::FloatLt
            | ProcessBinaryOp::FloatLe
            | ProcessBinaryOp::FloatGt
            | ProcessBinaryOp::FloatGe => Some(1),
            ProcessBinaryOp::FloatAdd
            | ProcessBinaryOp::FloatSub
            | ProcessBinaryOp::FloatMul
            | ProcessBinaryOp::FloatDiv
            | ProcessBinaryOp::FloatRem
            | ProcessBinaryOp::FloatPow => Some(64),
            ProcessBinaryOp::Shl => shifted_width(value_width(left)?, *right, context),
            _ => Some(value_width(left)?.max(value_width(right)?)),
        },
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => Some(value_width(then_value)?.max(value_width(else_value)?)),
        ProcessValueKind::MetaCompare { .. } => Some(1),
        ProcessValueKind::Concat(values) | ProcessValueKind::Array(values) => values
            .iter()
            .try_fold(0u32, |total, value| total.checked_add(value_width(value)?)),
        ProcessValueKind::Field { base, field } => {
            let layout = process_value_source_layout(*base, context.process_ir)?;
            let LayoutKind::Struct { fields, .. } = &layout.kind else {
                return None;
            };
            fields
                .iter()
                .find(|candidate| candidate.name == *field)?
                .layout
                .packed_width()
        }
        ProcessValueKind::Index { base, .. } => {
            match &process_value_source_layout(*base, context.process_ir)?.kind {
                LayoutKind::Array { element, .. } => element.packed_width(),
                // An element of an array of vectors or structs is its value,
                // not the field holding it.
                LayoutKind::Packed {
                    element: Some(element),
                    ..
                } => element.packed_width(),
                LayoutKind::Packed { field, .. } => Some(*field),
                _ => None,
            }
        }
        ProcessValueKind::Definition(_)
        | ProcessValueKind::Intrinsic(_)
        | ProcessValueKind::Associated { .. }
        | ProcessValueKind::Default
        | ProcessValueKind::Attribute { .. }
        | ProcessValueKind::Range { .. }
        | ProcessValueKind::Call { .. }
        | ProcessValueKind::Construct { .. }
        | ProcessValueKind::Invalid => None,
        // As a `Select` is: its widest arm. A `Char[3]` match had no width,
        // and nothing could store or print it (#778).
        ProcessValueKind::Match { arms, .. } => arms
            .iter()
            .map(|arm| value_width(&arm.value))
            .try_fold(0u32, |widest, width| Some(widest.max(width?))),
    };
    width.filter(|width| *width != 0)
}

/// Add a constant shift to a value's natural width; dynamic shifts retain the
/// left operand's width, matching normalized digital expression inference.
fn shifted_width(left: u32, right: ProcessValueId, context: &LoweringContext<'_>) -> Option<u32> {
    shifted_arena_width(left, right, &context.process_ir.values)
}

/// Error-recovery value for a malformed value-level match arm. Correct source
/// never contains this node because type checking rejects a missing arm value.
fn missing_value(
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> crate::ir::ProcessValueId {
    push_value(
        span,
        None,
        None,
        ProcessValueKind::Intrinsic("<missing-match-value>".to_string()),
        context,
    )
}

/// Find the process-local declaration selected by a path.
fn process_local(
    path: &ast::Path,
    process: &ProcessCfg,
    resolved: &Resolved,
) -> Option<ProcessLocalId> {
    let definition = resolved.resolved(path.span)?;
    process
        .locals
        .iter()
        .rev()
        .find(|local| local.source == Some(definition))
        .map(|local| local.id)
}

/// The persistent testbench storage a path names, if any.
///
/// Tried only after process locals and hardware signals, so lexical shadowing
/// and DUT references keep their existing meaning; this catches the entity-level
/// `let`s of a test entity, which digital lowering deliberately gives no signal.
/// Matching is by resolved declaration, so two roots declaring the same name
/// stay distinct.
fn testbench_storage(
    path: &ast::Path,
    owner: crate::elab::InstanceId,
    context: &LoweringContext<'_>,
) -> Option<ProcessStorageId> {
    let declaration = context.resolved.resolved(path.span)?;
    context
        .process_ir
        .storages
        .iter()
        .find(|storage| storage.owner == owner && storage.source == Some(declaration))
        .map(|storage| storage.id)
}

/// Resolve a source value to its flattened storage leaves. Process locals win
/// over equal signal spellings, preserving lexical shadowing.
fn signal_reference(
    expression: &ast::Expr,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<Vec<SignalId>> {
    if assignment_base(expression)
        .and_then(|path| process_local(path, process, context.resolved))
        .is_some()
    {
        return None;
    }
    // A name an inlined function binds (its parameter `p`) is that value,
    // not a signal of the instance that has the same name.
    let bound = assignment_base(expression)
        .and_then(|path| context.resolved.resolved(path.span))
        .is_some_and(|definition| {
            (context.value_bindings.iter()).any(|bindings| bindings.contains_key(&definition))
        });
    if bound {
        return None;
    }
    if !matches!(
        expression,
        ast::Expr::Path(_) | ast::Expr::Field { .. } | ast::Expr::Index { .. }
    ) {
        return None;
    }

    let source_path = crate::syntax::pretty::expr_string(expression);
    let qualified = format!("{}.{}", context.root_path, source_path);
    let net = |signal: SignalId| {
        (context.aliases.iter())
            .find_map(|(port, net)| (*port == signal).then_some(*net))
            .unwrap_or(signal)
    };
    let exact = context
        .design
        .signals
        .iter()
        .enumerate()
        .find(|(_, signal)| signal.path == qualified)
        .and_then(|(index, _)| u32::try_from(index).ok())
        .filter(|id| !is_representation_signal(context.design, *id));
    if let Some(id) = exact {
        return Some(vec![net(SignalId(id))]);
    }

    let field_prefix = format!("{qualified}.");
    let index_prefix = format!("{qualified}[");
    let signals = context
        .design
        .signals
        .iter()
        .enumerate()
        .filter(|(_, signal)| {
            signal.path.starts_with(&field_prefix) || signal.path.starts_with(&index_prefix)
        })
        .filter_map(|(index, _)| u32::try_from(index).ok())
        .filter(|id| !is_representation_signal(context.design, *id))
        .map(|id| net(SignalId(id)))
        .collect::<Vec<_>>();
    (!signals.is_empty()).then_some(signals)
}

/// Turn an integer/real spelling into a source-independent numeric payload.
fn parse_number(text: &str, ty: Option<&crate::types::Ty>) -> ProcessNumber {
    let normalized = text.trim().replace('_', "");
    if normalized.contains('.') || matches!(ty, Some(crate::types::Ty::Real)) {
        return ProcessNumber::Real(normalized.parse::<f64>().unwrap_or(0.0).to_bits());
    }
    let (digits, radix) = if let Some(digits) = normalized
        .strip_prefix("0x")
        .or_else(|| normalized.strip_prefix("0X"))
    {
        (digits, 16)
    } else if let Some(digits) = normalized
        .strip_prefix("0b")
        .or_else(|| normalized.strip_prefix("0B"))
    {
        (digits, 2)
    } else if let Some(digits) = normalized
        .strip_prefix("0o")
        .or_else(|| normalized.strip_prefix("0O"))
    {
        (digits, 8)
    } else {
        (normalized.as_str(), 10)
    };
    ProcessNumber::Integer(parse_digits_words(digits, radix))
}

/// The exact value of arithmetic on integer literals alone (`0 - 5`), from
/// the shared constant evaluator, past `i128` too: `None` for anything
/// else. Division truncates toward zero and `%` takes the dividend's sign.
pub(super) fn literal_arithmetic(expression: &ast::Expr) -> Option<crate::types::consteval::Wide> {
    fn closed(expression: &ast::Expr) -> bool {
        match expression {
            ast::Expr::Int { text, .. } => !text.contains('.'),
            ast::Expr::Unary {
                op: ast::UnOp::Neg,
                rhs,
                ..
            } => closed(rhs),
            ast::Expr::Binary { op, lhs, rhs, .. } => {
                matches!(
                    op,
                    ast::BinOp::Add
                        | ast::BinOp::Sub
                        | ast::BinOp::Mul
                        | ast::BinOp::Div
                        | ast::BinOp::Rem
                ) && closed(lhs)
                    && closed(rhs)
            }
            _ => false,
        }
    }
    closed(expression)
        .then(|| crate::types::consteval::exact_integer(expression))
        .flatten()
}

/// A literal sum's number as an `i64`, when it is one.
fn literal_i64(expression: &ast::Expr) -> Option<i64> {
    i64::try_from(literal_arithmetic(expression)?.to_i128()?).ok()
}

/// Accumulate arbitrary-width digits into low-word-first storage.
fn parse_digits_words(digits: &str, radix: u32) -> Vec<u64> {
    let mut words = Vec::<u64>::new();
    for digit in crate::syntax::radix_digits(digits) {
        let Some(digit) = digit.to_digit(radix) else {
            return vec![0];
        };
        let mut carry = u128::from(digit);
        for word in &mut words {
            let next = u128::from(*word) * u128::from(radix) + carry;
            *word = next as u64;
            carry = next >> 64;
        }
        if carry != 0 || words.is_empty() {
            words.push(carry as u64);
        }
    }
    words
}

/// Convert a parsed operator to its precedence-free process form.
/// Whether a lowered binary operation works on reals.
fn is_float_operation(operation: &ProcessBinaryOp) -> bool {
    matches!(
        operation,
        ProcessBinaryOp::FloatAdd
            | ProcessBinaryOp::FloatSub
            | ProcessBinaryOp::FloatMul
            | ProcessBinaryOp::FloatDiv
            | ProcessBinaryOp::FloatRem
            | ProcessBinaryOp::FloatPow
            | ProcessBinaryOp::FloatEq
            | ProcessBinaryOp::FloatNe
            | ProcessBinaryOp::FloatLt
            | ProcessBinaryOp::FloatLe
            | ProcessBinaryOp::FloatGt
            | ProcessBinaryOp::FloatGe
    )
}

/// `real op x` (or `x op real`) for an `x` whose type has `impl From<S> for
/// real`: `x` promotes to `real` through that conversion, the top of the
/// numeric ladder, and the operation is the float one. `None` when the
/// operands do not mix `real` with such a type; an `integer` side keeps its
/// own coercion.
fn lower_process_real_promotion(
    op: &ast::BinOp,
    lhs: &ast::Expr,
    rhs: &ast::Expr,
    span: crate::diag::Span,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
    ty: Option<&crate::types::Ty>,
) -> Option<ProcessValueId> {
    let real = crate::types::Ty::Real;
    let left_type = operand_type(lhs, process, context);
    let right_type = operand_type(rhs, process, context);
    let left_real = matches!(left_type, Some(crate::types::Ty::Real));
    if left_real == matches!(right_type, Some(crate::types::Ty::Real)) {
        return None;
    }
    let (other, other_type, real_side) = if left_real {
        (rhs, right_type, lhs)
    } else {
        (lhs, left_type, rhs)
    };
    let function = other_type
        .as_ref()
        .filter(|ty| !matches!(ty, crate::types::Ty::Integer))
        .and_then(|ty| context.functions.get_conversion(&real, ty))?;
    let first_value = context.process_ir.values.len();
    let other_value = value_ref_with_type(other, process, context, other_type.as_ref());
    let Some(converted) = inline_process_function(
        function,
        span,
        None,
        &[other_value],
        process,
        context,
        Some(&real),
    ) else {
        truncate_process_values(context, first_value);
        return None;
    };
    let real_value = value_ref_with_type(real_side, process, context, Some(&real));
    let (left, right) = if left_real {
        (real_value, converted)
    } else {
        (converted, real_value)
    };
    let kind = ProcessValueKind::Binary {
        operation: lower_binary_operator(context.resolved, op, Some(&real), Some(&real)),
        left,
        right,
    };
    let ty = ty.cloned().or(Some(real));
    let width = source_value_width(&kind, ty.as_ref(), process, context);
    Some(push_value(span, ty, width, kind, context))
}

fn lower_binary_operator(
    resolved: &Resolved,
    operator: &ast::BinOp,
    left: Option<&crate::types::Ty>,
    right: Option<&crate::types::Ty>,
) -> ProcessBinaryOp {
    let real = [left, right]
        .into_iter()
        .flatten()
        .any(|ty| matches!(ty, crate::types::Ty::Real));
    // A contextual integer literal adopts the numeric vector family beside
    // it. `unsigned<4> * 2` is therefore unsigned even though the standalone
    // literal's fallback type is the signed kernel integer; a `signed`
    // family beside that same literal selects signed operations, and a
    // `natural` unsigned ones (`n + 1`).
    let types = [left, right].into_iter().flatten().collect::<Vec<_>>();
    let signed = types
        .iter()
        .find_map(|ty| match ty {
            crate::types::Ty::Array {
                family: Some(family),
                ..
            } => Some(crate::types::is_signed_word(resolved, *family)),
            crate::types::Ty::Natural => Some(false),
            _ => None,
        })
        .unwrap_or_else(|| types.iter().any(|ty| process_type_is_signed(ty, resolved)));
    let signed_vector = types.iter().any(|ty| {
        matches!(ty, crate::types::Ty::Array { family: Some(family), .. }
            if crate::types::is_signed_word(resolved, *family))
    });
    match operator {
        ast::BinOp::Add if real => ProcessBinaryOp::FloatAdd,
        ast::BinOp::Sub if real => ProcessBinaryOp::FloatSub,
        ast::BinOp::Mul if real => ProcessBinaryOp::FloatMul,
        ast::BinOp::Div if real => ProcessBinaryOp::FloatDiv,
        ast::BinOp::Rem if real => ProcessBinaryOp::FloatRem,
        ast::BinOp::Eq if real => ProcessBinaryOp::FloatEq,
        ast::BinOp::Ne if real => ProcessBinaryOp::FloatNe,
        ast::BinOp::Lt if real => ProcessBinaryOp::FloatLt,
        ast::BinOp::Le if real => ProcessBinaryOp::FloatLe,
        ast::BinOp::Gt if real => ProcessBinaryOp::FloatGt,
        ast::BinOp::Ge if real => ProcessBinaryOp::FloatGe,
        ast::BinOp::Add if signed => ProcessBinaryOp::SignedAdd,
        ast::BinOp::Sub if signed => ProcessBinaryOp::SignedSub,
        ast::BinOp::Mul if signed => ProcessBinaryOp::SignedMul,
        // A built-in `/` or `%` on `signed` vectors is reached only inside
        // std's sign-handling bodies, which divide magnitudes: the unsigned
        // word operation, as in hardware. Signed, the magnitude of -128 read
        // back as -128 and `-128 % 87` came out 41.
        ast::BinOp::Div if signed && !signed_vector => ProcessBinaryOp::SignedDiv,
        ast::BinOp::Rem if signed && !signed_vector => ProcessBinaryOp::SignedRem,
        ast::BinOp::Shr if signed => ProcessBinaryOp::ArithmeticShr,
        ast::BinOp::Lt if signed => ProcessBinaryOp::SignedLt,
        ast::BinOp::Le if signed => ProcessBinaryOp::SignedLe,
        ast::BinOp::Gt if signed => ProcessBinaryOp::SignedGt,
        ast::BinOp::Ge if signed => ProcessBinaryOp::SignedGe,
        ast::BinOp::Add => ProcessBinaryOp::Add,
        ast::BinOp::Sub => ProcessBinaryOp::Sub,
        ast::BinOp::Mul => ProcessBinaryOp::Mul,
        ast::BinOp::Div => ProcessBinaryOp::Div,
        ast::BinOp::Rem => ProcessBinaryOp::Rem,
        ast::BinOp::And => ProcessBinaryOp::And,
        ast::BinOp::Or => ProcessBinaryOp::Or,
        ast::BinOp::Custom { symbol, .. } => ProcessBinaryOp::Custom(symbol.clone()),
        ast::BinOp::Shl => ProcessBinaryOp::Shl,
        ast::BinOp::Shr => ProcessBinaryOp::Shr,
        ast::BinOp::Eq => ProcessBinaryOp::Eq,
        ast::BinOp::Ne => ProcessBinaryOp::Ne,
        ast::BinOp::Lt => ProcessBinaryOp::Lt,
        ast::BinOp::Le => ProcessBinaryOp::Le,
        ast::BinOp::Gt => ProcessBinaryOp::Gt,
        ast::BinOp::Ge => ProcessBinaryOp::Ge,
    }
}

/// Whether a checked source type carries signed numeric semantics. The
/// compiler is allowed to identify type families; their values and operator
/// tables remain owned by std.
fn process_type_is_signed(ty: &crate::types::Ty, resolved: &Resolved) -> bool {
    matches!(ty, crate::types::Ty::Integer)
        || matches!(
            ty,
            crate::types::Ty::Array {
                family: Some(family),
                ..
            } if crate::types::is_signed_word(resolved, *family)
        )
}

/// Namespace-qualified spelling of a path used as an intrinsic dispatch key.
fn path_name(path: &ast::Path) -> String {
    path.segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect::<Vec<_>>()
        .join("::")
}

/// The callee's rendered name: a `::`-joined path, or the method name for a
/// `.method` call.
fn callee_name(callee: &ast::Expr) -> String {
    match callee {
        ast::Expr::Path(path) => path
            .segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect::<Vec<_>>()
            .join("::"),
        _ => crate::syntax::pretty::expr_string(callee),
    }
}

/// Whether a path names one compiler-provided intrinsic. Runtime primitives
/// deliberately have no declaration; a resolved same-named path is accepted
/// only for a builtin fallback and otherwise belongs to the user.
fn builtin_callee_is(callee: &ast::Expr, expected: &str, context: &LoweringContext<'_>) -> bool {
    let ast::Expr::Path(path) = callee else {
        return false;
    };
    path.segments
        .last()
        .is_some_and(|leaf| leaf.text == expected)
        && context
            .resolved
            .resolved(path.span)
            .is_none_or(|definition| {
                context.resolved.def(definition).is_some_and(|definition| {
                    definition.kind == crate::resolve::DefKind::Builtin
                        && definition.name == expected
                })
            })
}

/// The root and the instance at hierarchical `path`.
fn instance_at(
    hierarchy: &Hierarchy,
    path: &str,
) -> Option<(crate::elab::InstanceId, crate::elab::InstanceId)> {
    fn find(
        hierarchy: &Hierarchy,
        id: crate::elab::InstanceId,
        at: &str,
        path: &str,
    ) -> Option<crate::elab::InstanceId> {
        if at == path {
            return Some(id);
        }
        let rest = path.strip_prefix(at)?.strip_prefix('.')?;
        hierarchy.instance(id).children.iter().find_map(|&child| {
            let name = &hierarchy.instance(child).name;
            rest.starts_with(name.as_str())
                .then(|| find(hierarchy, child, &format!("{at}.{name}"), path))
                .flatten()
        })
    }
    hierarchy.roots.iter().find_map(|&root| {
        find(hierarchy, root, &hierarchy.root_path(root), path).map(|id| (root, id))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::{DiagnosticSink, FileId};

    #[test]
    fn local_record_layouts_keep_aliases_named_arguments_ranges_and_cycles() {
        let mut sink = DiagnosticSink::new();
        let mut modules = [crate::syntax::parse_module(
            FileId(0),
            "module shapes;
             struct Packet<N: integer> { pub value: integer }
             type Short = Packet<N = 8>;
             struct Wrapper<T> { pub payload: T }
             struct Derived<M: integer>(Packet<M>);
             struct Loop<N: integer> { pub next: Loop<N> }
             type SampleRange<N: integer> = [integer; N..-1];
             struct Sampled<N: integer> { pub samples: SampleRange<N> }
             struct DerivedSamples<M: integer>(Sampled<M>);
             struct PlainSamples {
                 pub samples: [integer; 2..-1], pub grid: [[integer; 4..3]; -1..-2]
             }
             type CInt = integer<-2147483648..2147483647>;
             type CFloat = real;
             struct ForeignRecord { pub quot: CInt, pub rem: CInt, pub sample: CFloat }
             fn shapes(a: Short, b: [Short; 3..2], c: Wrapper<T = Short>,
                       d: Derived<8>, bad: Loop<1>, repeat: Short,
                       nested: Wrapper<Wrapper<Short>>, plain: PlainSamples,
                       sampled: Sampled<2>, derived: DerivedSamples<2>,
                       foreign: ForeignRecord) {}",
            &mut sink,
        )];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let typed = Typed::default();
        let functions = process_functions(&modules, &resolved, &typed);
        let foreign = modules[0]
            .items
            .iter()
            .find_map(|item| match item {
                ast::Item::Struct(declaration) if declaration.name.text == "ForeignRecord" => {
                    Some(declaration)
                }
                _ => None,
            })
            .unwrap();
        let scalar = |name: &str, width, domain, nominal, value_range| crate::ir::LayoutField {
            name: name.into(),
            direction: None,
            layout: SourceLayout {
                span: foreign.span,
                kind: LayoutKind::Scalar {
                    width,
                    domain,
                    nominal,
                    owner: None,
                    value_range,
                },
            },
        };
        let foreign_layout = SourceLayout {
            span: foreign.span,
            kind: LayoutKind::Struct {
                name: "shapes::ForeignRecord".into(),
                view: None,
                owner: None,
                overlay: false,
                fields: vec![
                    scalar(
                        "quot",
                        32,
                        crate::ir::ScalarDomain::Integer,
                        None,
                        Some((-2147483648, 2147483647)),
                    ),
                    scalar(
                        "rem",
                        32,
                        crate::ir::ScalarDomain::Integer,
                        None,
                        Some((-2147483648, 2147483647)),
                    ),
                    scalar(
                        "sample",
                        64,
                        crate::ir::ScalarDomain::Real,
                        Some("std::ffi::c_float".into()),
                        None,
                    ),
                ],
            },
        };
        let mut design = Design::default();
        design.type_layouts.insert(
            resolved.declared(foreign.name.span).unwrap(),
            foreign_layout.clone(),
        );
        let context = LoweringContext {
            modules: &modules,
            resolved: &resolved,
            typed: &typed,
            design: &design,
            hierarchy: &Hierarchy::default(),
            root_path: "",
            aliases: &[],
            parameter_enums: &[],
            keep_calls: false,
            process_ir: &mut ProcessIr::default(),
            suffixes: &Default::default(),
            constant_stack: Default::default(),
            constant_lets: Default::default(),
            family_locals: Default::default(),
            shared_calls: Default::default(),
            captured: Default::default(),
            functions: &functions,
            parameters: &Default::default(),
            value_bindings: vec![],
            generic_arguments: vec![],
            qualified_arguments: vec![],
            self_formats: vec![],
            widening: Default::default(),
            inline_self_values: vec![],
            inline_return_types: vec![],
            inline_return_blocks: vec![],
            inline_functions: Default::default(),
            inline_scope: None,
            inline_value_locals: vec![],
            inline_value_branches: vec![],
            cfg_call_cache: vec![],
            shown_calls: vec![],
            selected_operator_calls: Vec::new(),
            shared_functions: &std::cell::RefCell::new(SharedFunctions::new()),
            called_bodies: &Default::default(),
            building_body: false,
            only_body: None,
            recursive_calls: &std::cell::RefCell::new(vec![]),
            rejected: &std::cell::RefCell::new(vec![]),
            self_calls: &std::cell::RefCell::new(Default::default()),
            notes: &Default::default(),
            frames: vec![],
            frame_functions: Default::default(),
            body_functions: Default::default(),
        };
        let ast::Item::Fn(function) = modules[0].items.last().unwrap() else {
            panic!("expected shape parameters");
        };
        let layouts = function
            .params
            .iter()
            .map(|parameter| {
                generic_struct_layout(parameter.ty.as_ref().unwrap(), function.span, &context)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            layouts
                .iter()
                .map(|layout| layout.as_ref().and_then(SourceLayout::bit_width))
                .collect::<Vec<_>>(),
            [
                Some(64),
                Some(128),
                Some(64),
                Some(64),
                None,
                Some(64),
                Some(64),
                Some(512),
                Some(256),
                Some(256),
                Some(128)
            ],
            "{layouts:#?}"
        );
        // Its records share a signal; apart, each is one element.
        let records = layouts[1].as_ref().unwrap().spread();
        let LayoutKind::Array { range, element } = &records.kind else {
            panic!("record array lost its shape");
        };
        assert_eq!(*range, Some(crate::ir::LayoutRange { left: 3, right: 2 }));
        for layout in [
            layouts[0].as_ref().unwrap(),
            element,
            layouts[3].as_ref().unwrap(),
        ] {
            let LayoutKind::Struct { fields, .. } = &layout.kind else {
                panic!("record fields lost");
            };
            assert_eq!(fields.len(), 1);
            assert_eq!(fields[0].name, "value");
        }
        let LayoutKind::Struct { fields, .. } = &layouts[2].as_ref().unwrap().kind else {
            panic!("wrapper lost its shape");
        };
        assert_eq!(fields[0].name, "payload");
        assert_eq!(layouts[10].as_ref(), Some(&foreign_layout));
        for layout in &layouts[7..10] {
            let LayoutKind::Struct { fields, .. } = &layout.as_ref().unwrap().kind else {
                panic!("sample record lost its fields");
            };
            assert_eq!(fields[0].name, "samples");
            assert_eq!(
                fields[0].layout.index_range(),
                Some(crate::ir::LayoutRange { left: 2, right: -1 })
            );
        }
        let LayoutKind::Struct { fields, .. } = &layouts[7].as_ref().unwrap().kind else {
            unreachable!();
        };
        let LayoutKind::Array { range, element } = &fields[1].layout.kind else {
            panic!("nested array field lost its shape");
        };
        assert_eq!(
            *range,
            Some(crate::ir::LayoutRange {
                left: -1,
                right: -2
            })
        );
        assert_eq!(
            element.index_range(),
            Some(crate::ir::LayoutRange { left: 4, right: 3 })
        );
    }

    #[test]
    fn packed_layout_recovery_reads_the_recorded_owner_not_the_spelling() {
        let mut sources = [
            "module model; pub enum Cell { A, B } #[vector] pub struct Word([Cell]);",
            "module other; pub struct Other(integer);",
        ];
        for _ in 0..2 {
            for collision in [false, true] {
                let mut sink = DiagnosticSink::new();
                let mut modules = sources
                    .iter()
                    .enumerate()
                    .map(|(index, source)| {
                        let source = if collision && source.contains("module other;") {
                            "module other; pub struct Word(integer);"
                        } else {
                            source
                        };
                        crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                    })
                    .collect::<Vec<_>>();
                let resolved = crate::resolve::resolve(&mut modules, &mut sink);
                assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
                let mut functions = crate::ir::FunctionIndex::new(&resolved);
                for item in modules.iter().flat_map(|module| &module.items) {
                    functions.insert_declaration(item);
                }
                let declared = |name: &str| {
                    (0..resolved.defs().len())
                        .map(|index| DefId(index as u32))
                        .find(|id| resolved.qualified_name(*id).as_deref() == Some(name))
                };
                let (word, cell) = (declared("model::Word"), declared("model::Cell"));
                assert!(word.is_some() && cell.is_some());
                let span = crate::diag::Span::new(FileId(0), 0..1);
                // The recorded declaration decides, however the family is
                // spelled and whatever namesake is loaded; none recovers none.
                for physical in ["model::Word", "Word", "unresolved"] {
                    for owner in [word, None] {
                        let layout = SourceLayout {
                            span,
                            kind: LayoutKind::Packed {
                                width: 9,
                                field: 1,
                                family: physical.into(),
                                owner,
                                signed: false,
                                range: Some(crate::ir::LayoutRange { left: 8, right: 0 }),
                                element_enum: Some("model::Cell".into()),
                                element: None,
                                element_owner: None,
                            },
                        };
                        let crate::types::Ty::Array {
                            elem, len, family, ..
                        } = process_type_from_layout(&layout, &functions).unwrap()
                        else {
                            panic!("packed layout must recover an array");
                        };
                        assert_eq!(family, owner);
                        assert_eq!(len, 9);
                        assert_eq!(
                            *elem,
                            owner
                                .and(cell)
                                .map_or(crate::types::Ty::Error, crate::types::Ty::named)
                        );
                    }
                }
            }
            sources.reverse();
        }
    }

    #[test]
    fn selected_operator_instances_keep_shared_default_implementations_distinct() {
        let mut sources = [
            "module model;
             pub enum Group { First = 3, Second = 9 }
             pub enum Token { A = 9, B = 2 }
             impl core::cmp::Equal<Group> for Group {
                 fn eq(rhs: Group) -> core::primitive::Flag { return core::primitive::Flag::true; }
             }
             impl core::cmp::Equal<Token> for Group {
                 fn eq(rhs: Token) -> core::primitive::Flag { return core::primitive::Flag::false; }
             }
             impl core::cmp::Equal<Token> for Token {
                 fn eq(rhs: Token) -> core::primitive::Flag { return self == rhs; }
             }",
            "module core::cmp;
             pub trait Equal<Rhs> {
                 fn eq(rhs: Rhs) -> core::primitive::Flag;
                 fn ne(rhs: Rhs) -> core::primitive::Flag {
                     return if self.eq(rhs) { core::primitive::Flag::false } else { core::primitive::Flag::true };
                 }
             }
             attr lang for Equal = \"eq\";",
            "module core::primitive;
             pub enum Flag { false = 5, true = 17 } attr lang for Flag = \"bool\";",
        ];
        for _ in 0..2 {
            let mut sink = DiagnosticSink::new();
            let mut modules = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                })
                .collect::<Vec<_>>();
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let mut functions = crate::ir::FunctionIndex::new(&resolved);
            for item in modules.iter().flat_map(|module| &module.items) {
                functions.insert_declaration(item);
            }
            let default = modules
                .iter()
                .flat_map(|module| &module.items)
                .find_map(|item| {
                    let ast::Item::Trait(declaration) = item else {
                        return None;
                    };
                    declaration
                        .items
                        .iter()
                        .find(|function| function.name.text == "ne")
                })
                .unwrap();
            let implementations = modules
                .iter()
                .flat_map(|module| &module.items)
                .filter_map(|item| {
                    if let ast::Item::Impl(implementation) = item {
                        Some(implementation)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            for implementation in &implementations {
                functions.insert_operator_impl(implementation);
                functions.insert_comparison_default(implementation, default);
            }
            let mut keys = Vec::new();
            for implementation in implementations {
                let owner = functions.impl_owner(&implementation.target).unwrap();
                let input = functions
                    .written_input(&implementation.trait_args[0].as_type().unwrap(), owner);
                let selected = functions
                    .select_binary_operator("!=", owner, Some(&input))
                    .unwrap();
                assert!(std::ptr::eq(selected.function, default));
                assert!(std::ptr::eq(selected.implementation, implementation));
                let key = FunctionInstance::operator(selected).key();
                assert!(key.conflicts(key));
                assert!(InlineFunctionKey::plain(default).conflicts(key));
                assert!(keys
                    .iter()
                    .all(|previous: &InlineFunctionKey| !previous.conflicts(key)));
                keys.push(key);
            }
            assert_eq!(
                keys.len(),
                3,
                "different receivers and rhs implementations must coexist"
            );
            sources.reverse();
        }
    }

    #[test]
    fn constant_arrays_keep_declaration_ranges_and_nominal_scope() {
        let mut sources = [
            "module left; pub const VALUES: [integer; 6..4] = [11, 13, 17];
             pub type Text = [Char];
             pub const TEXT: Text = \"é🦀\";
             pub const LABELLED: [Char; 6..4] = \"Aé🦀\";
             pub const OPEN: [integer] = [41, 43];
             pub struct Config { pub width: integer, pub count: integer }
             pub const CFG: Config = match 0 {
                 0 => { .width = 6, .count = 2 },
                 _ => { .width = 1, .count = 1 },
             };",
            "module right; pub const VALUES: [integer; -1..-2] = [23, 29];
             pub const TEXT: [Char] = \"xy\";",
            "module tests;
             #[test] entity Smoke {}
             impl Smoke {
                 const VALUES: [integer; 10..11] = [31, 37];
                 process {
                     print!(\"{} {} {} {}\", left::VALUES[6], right::VALUES[-2], VALUES[11], left::CFG.width);
                     print!(\"{} {} {} {}\", left::TEXT[0], left::LABELLED[4], right::TEXT[1], left::OPEN[1]);
                 }
             }",
            "module std::logic; pub enum Bool { false, true } attr lang for Bool = \"bool\";",
            "module std::attrs; pub attr test: std::logic::Bool for entity; attr lang for test = \"test\";",
            "module std::prelude; pub use std::logic::Bool; pub use std::attrs::test;",
        ];
        for _ in 0..2 {
            let mut sink = DiagnosticSink::new();
            let mut modules = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                })
                .collect::<Vec<_>>();
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            let typed = crate::types::check(&modules, &resolved, &mut sink);
            let (hierarchy, plan) =
                crate::testbench::elaborate(&modules, &resolved, &typed, &mut sink);
            let design = crate::ir::lower_in(
                &modules,
                &resolved,
                &typed,
                &hierarchy,
                Some(&plan),
                &mut sink,
                std::path::Path::new(""),
                false,
            );
            assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());
            assert!(design.process_ir.validate(0).is_empty());
            let mut records = 0;
            for (value, layout) in design
                .process_ir
                .values
                .iter()
                .zip(&design.process_ir.value_layouts)
            {
                if let Some(layout) = layout {
                    if matches!(layout.kind, LayoutKind::Struct { .. }) {
                        records += 1;
                    }
                    assert_eq!(
                        value.bit_width,
                        layout.packed_width(),
                        "{value:?}: {layout:?}"
                    );
                }
            }
            assert!(
                records > 0,
                "the record match must retain its binding layout"
            );
            let ranges = design
                .process_ir
                .values
                .iter()
                .enumerate()
                .filter(|(_, value)| matches!(value.kind, ProcessValueKind::Array(_)))
                .map(|(index, value)| {
                    let range = design.process_ir.value_layouts[index]
                        .as_ref()
                        .and_then(SourceLayout::index_range)
                        .expect("each constant array retains its source range");
                    let Some(crate::types::Ty::Array { low, .. }) = value.ty.as_ref() else {
                        panic!("constant array needs its declared type: {value:?}");
                    };
                    assert_eq!(*low, range.left.min(range.right));
                    range
                })
                .collect::<Vec<_>>();
            for (left, right) in [(6, 4), (-1, -2), (10, 11), (0, 1)] {
                assert!(
                    ranges.contains(&crate::ir::LayoutRange { left, right }),
                    "missing {left}..{right}: {ranges:?}"
                );
            }
            for (text, left, right) in [("é🦀", 0, 1), ("Aé🦀", 6, 4), ("xy", 0, 1)] {
                let mut found = false;
                for (value, layout) in design
                    .process_ir
                    .values
                    .iter()
                    .zip(&design.process_ir.value_layouts)
                    .filter(|(value, _)| matches!(&value.kind, ProcessValueKind::String(value) if value == text))
                {
                    found = true;
                    let Some(crate::types::Ty::Array {
                        elem,
                        len,
                        family: None,
                        low,
                    }) = value.ty.as_ref()
                    else {
                        panic!("constant text retains its array type: {value:?}");
                    };
                    assert_eq!(elem.as_ref(), &crate::types::Ty::Char);
                    assert_eq!(usize::try_from(*len).unwrap(), text.chars().count());
                    assert_eq!(*low, left.min(right));
                    assert_eq!(
                        value.bit_width,
                        len.checked_mul(crate::types::Ty::Char.bit_width().unwrap())
                    );
                    assert_eq!(
                        layout.as_ref().and_then(SourceLayout::index_range),
                        Some(crate::ir::LayoutRange { left, right })
                    );
                }
                assert!(found, "missing constant text {text:?}");
            }
            sources.reverse();
        }
    }

    #[test]
    fn scalar_constants_bind_their_format_without_relabelling_initializers() {
        let mut sources = [
            "module units;
             pub struct Bytes(integer);
             pub type Alias = Bytes;
             impl Suffix<\"kB\", integer> for Bytes {
                 static fn suffix(value: integer) -> Bytes { return Bytes(value * 1024); }
             }
             pub struct Tick(integer);
             impl Suffix<\"ns\", integer> for Tick {
                 static fn suffix(value: integer) -> Tick { return Tick(value * 1000000); }
             }
             pub const MEM: Bytes = 4kB;
             pub const COPY: Alias = MEM;
             pub const HALF: Tick = 1.5ns;
             pub entity Dut { mem: Bytes out, half: Tick out }
             impl Dut { mem = MEM; half = HALF; }",
            "module tests;
             #[test] entity Smoke {}
             impl Smoke {
                 let dut: units::Dut = {};
                 process { print!(\"{} {} {}\", integer(units::MEM), integer(units::COPY), integer(units::HALF)); }
             }",
            "module std::logic; pub enum Bool { false, true } attr lang for Bool = \"bool\";",
            "module std::attrs; pub attr test: std::logic::Bool for entity; attr lang for test = \"test\";",
            "module std::prelude; pub use std::logic::Bool; pub use std::attrs::test;",
        ];
        for _ in 0..2 {
            let mut sink = DiagnosticSink::new();
            let mut modules = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                })
                .collect::<Vec<_>>();
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            let typed = crate::types::check(&modules, &resolved, &mut sink);
            let (hierarchy, plan) =
                crate::testbench::elaborate(&modules, &resolved, &typed, &mut sink);
            let design = crate::ir::lower_in(
                &modules,
                &resolved,
                &typed,
                &hierarchy,
                Some(&plan),
                &mut sink,
                std::path::Path::new(""),
                false,
            );
            assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());
            let errors = design
                .process_ir
                .validate(u32::try_from(design.signals.len()).unwrap());
            assert!(errors.is_empty(), "{errors:?}");
            let mut resized = Vec::new();
            for (node, layout) in design
                .process_ir
                .values
                .iter()
                .zip(&design.process_ir.value_layouts)
            {
                let (ProcessValueKind::RawResize { operand }, Some(layout)) = (&node.kind, layout)
                else {
                    continue;
                };
                if !matches!(layout.kind, LayoutKind::Scalar { .. }) {
                    continue;
                }
                let original = &design.process_ir.values[operand.0 as usize];
                let ProcessValueKind::Number(ProcessNumber::Integer(words)) = &original.kind else {
                    continue;
                };
                if words.as_slice() == [4096] || words.as_slice() == [1_500_000] {
                    assert_eq!(node.bit_width, layout.packed_width());
                    assert_eq!(node.bit_width, Some(i64::BITS));
                    assert_ne!(
                        original.bit_width, node.bit_width,
                        "the binding must not mutate its minimal-width initializer"
                    );
                    resized.push(words[0]);
                }
            }
            assert!(
                resized.contains(&4096) && resized.contains(&1_500_000),
                "{resized:?}"
            );
            sources.reverse();
        }
    }

    #[test]
    fn range_constant_aliases_retain_process_array_width_and_direction() {
        let mut sources = [
            "module tests;
             #[test] entity Smoke {}
             impl Smoke {
                 const SPAN: range = 2..0;
                 const COPY: range = SPAN;
                 process {
                     let xs: [integer; COPY] = [11, 13, 17];
                     print!(\"{} {} {}\", xs::left, xs::right, xs[2]);
                 }
             }",
            "module std::logic; pub enum Bool { false, true } attr lang for Bool = \"bool\";",
            "module std::attrs; pub attr test: std::logic::Bool for entity; attr lang for test = \"test\";",
            "module std::prelude; pub use std::logic::Bool; pub use std::attrs::test;",
            "module core::ops; pub struct Bounds { pub l: integer, pub r: integer } attr lang for Bounds = \"range\";",
        ];
        for _ in 0..2 {
            let mut sink = DiagnosticSink::new();
            let mut modules = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                })
                .collect::<Vec<_>>();
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            let typed = crate::types::check(&modules, &resolved, &mut sink);
            let (hierarchy, plan) =
                crate::testbench::elaborate(&modules, &resolved, &typed, &mut sink);
            let design = crate::ir::lower_in(
                &modules,
                &resolved,
                &typed,
                &hierarchy,
                Some(&plan),
                &mut sink,
                std::path::Path::new(""),
                false,
            );
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let errors = design
                .process_ir
                .validate(u32::try_from(design.signals.len()).unwrap());
            assert!(errors.is_empty(), "{errors:?}");
            let local = design
                .process_ir
                .processes
                .iter()
                .flat_map(|process| &process.locals)
                .find(|local| local.name == "xs")
                .expect("range-sized local");
            let layout = local.layout.as_ref().expect("declared local layout");
            assert_eq!(layout.packed_width(), Some(3 * i64::BITS));
            assert_eq!(
                layout.index_range(),
                Some(crate::ir::LayoutRange { left: 2, right: 0 })
            );
            sources.reverse();
        }
    }

    #[test]
    fn checked_scalar_aliases_fill_only_incomplete_layouts() {
        let span = crate::diag::Span::new(FileId(0), 0..1);
        let opaque = SourceLayout {
            span,
            kind: LayoutKind::Opaque {
                name: "m::Scalar".into(),
                width: None,
            },
        };
        for (ty, domain) in [
            (crate::types::Ty::Integer, crate::ir::ScalarDomain::Integer),
            (crate::types::Ty::Real, crate::ir::ScalarDomain::Real),
            (crate::types::Ty::Char, crate::ir::ScalarDomain::Character),
        ] {
            assert_eq!(
                process_layout_with_type(&opaque, Some(&ty), &|_| false),
                SourceLayout {
                    span,
                    kind: LayoutKind::Scalar {
                        width: ty.bit_width().unwrap(),
                        domain,
                        nominal: None,
                        owner: None,
                        value_range: None,
                    },
                }
            );
        }
        let constrained = SourceLayout {
            span,
            kind: LayoutKind::Scalar {
                width: 4,
                domain: crate::ir::ScalarDomain::Integer,
                nominal: None,
                owner: None,
                value_range: Some((0, 10)),
            },
        };
        assert_eq!(
            process_layout_with_type(&constrained, Some(&crate::types::Ty::Integer), &|_| false),
            constrained
        );
        assert_eq!(process_layout_with_type(&opaque, None, &|_| false), opaque);
    }

    #[test]
    fn receiver_format_normalizes_the_result_without_retyping_its_intermediate() {
        let span = crate::diag::Span::new(FileId(0), 0..1);
        let ty = crate::types::Ty::Array {
            elem: Box::new(crate::types::Ty::Error),
            len: 8,
            family: Some(crate::resolve::DefId(0)),
            low: 0,
        };
        let layout = SourceLayout {
            span,
            kind: LayoutKind::Packed {
                width: 8,
                field: 1,
                family: "Format".into(),
                owner: None,
                signed: false,
                range: Some(crate::ir::LayoutRange { left: 3, right: -4 }),
                element_enum: None,
                element: None,
                element_owner: None,
            },
        };
        let mut ir = ProcessIr {
            values: vec![
                ProcessValue {
                    span,
                    ty: Some(ty.clone()),
                    bit_width: Some(8),
                    kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
                },
                ProcessValue {
                    span,
                    ty: Some(ty),
                    bit_width: Some(64),
                    kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![0x1ff])),
                },
            ],
            value_layouts: vec![Some(layout.clone()), None],
            ..ProcessIr::default()
        };
        let resolved = Resolved::default();
        let mut context = LoweringContext {
            keep_calls: false,
            modules: &[],
            resolved: &resolved,
            typed: &Typed::default(),
            design: &Design::default(),
            hierarchy: &Hierarchy::default(),
            root_path: "",
            aliases: &[],
            parameter_enums: &[],
            process_ir: &mut ir,
            suffixes: &Default::default(),
            constant_stack: Default::default(),
            functions: &crate::ir::FunctionIndex::new(&resolved),
            parameters: &Default::default(),
            value_bindings: vec![],
            constant_lets: Default::default(),
            generic_arguments: Vec::new(),
            qualified_arguments: Vec::new(),
            family_locals: std::collections::HashMap::new(),
            shared_calls: std::collections::HashMap::new(),
            captured: std::collections::HashMap::new(),
            self_formats: vec![],

            widening: std::collections::HashSet::new(),
            inline_self_values: vec![],
            inline_return_types: vec![],
            inline_return_blocks: vec![],
            inline_functions: Default::default(),
            inline_scope: None,
            inline_value_locals: Vec::new(),
            inline_value_branches: Vec::new(),
            cfg_call_cache: vec![],
            shown_calls: vec![],
            selected_operator_calls: Vec::new(),
            shared_functions: &std::cell::RefCell::new(SharedFunctions::new()),
            called_bodies: &Default::default(),
            building_body: false,
            only_body: None,
            recursive_calls: &std::cell::RefCell::new(Vec::new()),
            rejected: &std::cell::RefCell::new(Vec::new()),
            self_calls: &std::cell::RefCell::new(std::collections::HashSet::new()),
            notes: &std::cell::RefCell::new(SourceNotes::default()),
            frames: Vec::new(),
            frame_functions: Default::default(),
            body_functions: Default::default(),
        };

        let result = inherit_receiver_layout(ProcessValueId(1), ProcessValueId(0), &mut context);
        assert_eq!(result, ProcessValueId(2));
        assert_eq!(ir.values[1].bit_width, Some(64));
        assert!(ir.value_layouts[1].is_none());
        assert_eq!(ir.values[2].bit_width, Some(8));
        assert_eq!(ir.value_layouts[2], Some(layout));
        assert!(matches!(
            ir.values[2].kind,
            ProcessValueKind::RawResize {
                operand: ProcessValueId(1)
            }
        ));
        assert!(ir.validate(0).is_empty(), "{:?}", ir.validate(0));
    }

    #[test]
    /// End-to-end check that a test body fills `Design::process_ir` with the
    /// branches and suspension points its source implies.
    fn fills_design_process_cfg_with_branches_and_suspension() {
        let sources = [
            "module tests;\n\
             enum Mode { Off, On }\n\
             enum Cell { Low, High }\n\
             impl Not<Cell> for Cell {\n\
               fn not() -> Cell {\n\
                 if self == Cell::Low { return Cell::High; }\n\
                 return Cell::Low;\n\
               }\n\
             }\n\
             struct Wrap(integer);\n\
             impl Eq<Wrap> for Wrap {\n\
               fn eq(rhs: Wrap) -> Bool { return true; }\n\
             }\n\
             entity Device { input: Bool in, output: Bool out }\n\
             impl Device { output = input; }\n\
             #[test] entity Smoke {}\n\
             impl Smoke {\n\
               let flag: Bool = true;\n\
               let i: integer = 9;\n\
               let observed: Bool;\n\
               let wrapped: Wrap = Wrap(12);\n\
               let concat_high: Bool = false;\n\
               let concat_low: Bool = false;\n\
               let cells: [Cell; 2] = [Cell::Low, Cell::High];\n\
               let flipped: [Cell; 2] = not cells;\n\
               let dut: Device = { .input = flag, .output = observed };\n\
               clock: process { flag = not flag after 1ns; }\n\
               stimulus: process {\n\
                 let seen: Bool = flag;\n\
                 let mode: Mode = Mode::On;\n\
                 if seen { print!(\"set\"); } else { warn!(true, \"clear\"); mode = Mode::Off; }\n\
                 match mode {\n\
                   Mode::Off => { warn!(true, \"off\"); }\n\
                   Mode::On => { print!(\"on\"); }\n\
                 }\n\
                 assert!(wrapped == Wrap(12), \"constructor without assignment context\");\n\
                 assert!((18446744073709551616 + 1) != 1, \"wide integer expression\");\n\
                 print!(\"before loop\");\n\
                 for k in 0..i { print!(\"loop {}\", k); }\n\
                 i = 7;\n\
                 seen = false;\n\
                 { concat_high, concat_low } = 2;\n\
                 flag = false after 1;\n\
                 flag = false;\n\
                 await 2ns;\n\
                 await true;\n\
                 assert!(flag == false, \"done\");\n\
                 finish();\n\
               }\n\
             }",
            "module std::logic; pub enum Bool { false, true } attr lang for Bool = \"bool\";
             #[vector] pub struct Word([Bool]); attr lang for Word = \"packed_word\";",
            "module std::attrs; use std::logic::Bool; pub attr test: Bool for entity; attr lang for test = \"test\";",
            "module std::ops; use std::logic::Bool; pub enum Ordering { Less, Equal, Greater } \
             pub trait Boolean { fn as_bool() -> Bool; } attr lang for Boolean = \"boolean\"; \
             pub trait Not<Out> { fn not() -> Out; } attr lang for Not = \"not\"; \
             impl Boolean for Bool { fn as_bool() -> Bool { return self; } } \
             impl Not<Bool> for Bool { fn not() -> Bool { return self; } } \
             impl<T: Not<T>> Not<T> for [T] { \
               fn not() -> [T] { let result: [T] = self; \
                 for i in self::range { result[i] = not self[i]; } return result; } } \
             pub trait Suffix<symbol: [Char], input> { static fn suffix(data: input) -> Self {} } \
             attr lang for Suffix = \"suffix\";",
            "module std::prelude; pub use std::logic::Bool; pub use std::attrs::test; \
             pub use std::ops::{Boolean, Not};",
            "module std::sim; use std::ops::Suffix; pub struct time(integer); attr lang for time = \"time\"; \
             impl Suffix<\"ns\", integer> for time { \
               static fn suffix(value: integer) -> time { return time(value * 37); } \
             }",
        ];
        let mut sink = DiagnosticSink::new();
        let mut modules: Vec<Module> = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let typed = crate::types::check(&modules, &resolved, &mut sink);
        let (hierarchy, plan) = crate::testbench::elaborate(&modules, &resolved, &typed, &mut sink);
        let design = crate::ir::lower_in(
            &modules,
            &resolved,
            &typed,
            &hierarchy,
            Some(&plan),
            &mut sink,
            std::path::Path::new(""),
            false,
        );
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());

        assert!(design
            .process_ir
            .validate(design.signals.len() as u32)
            .is_empty());
        assert!(design.process_ir.values.iter().all(|value| !matches!(
            value.kind,
            ProcessValueKind::Definition(_) | ProcessValueKind::Call { .. }
        )));
        assert!(
            design.process_ir.values.iter().any(|value| matches!(
                &value.kind,
                // The elements joined: `[Bit; 2]` is one register.
                ProcessValueKind::Concat(elements)
                    if elements.len() == 2 && elements.iter().all(|element| {
                        let ProcessValueKind::InlineCall { operand, .. } =
                            &design.process_ir.values[element.0 as usize].kind else { return false };
                        matches!(design.process_ir.values[operand.0 as usize].kind,
                            ProcessValueKind::Select { .. })
                    })
            )),
            "blanket array operators should inline each element's source implementation"
        );
        let wide_literal = design
            .process_ir
            .values
            .iter()
            .position(|value| {
                matches!(
                    &value.kind,
                    ProcessValueKind::Number(ProcessNumber::Integer(words))
                        if words == &[0, 1]
                )
            })
            .map(|index| ProcessValueId(index as u32))
            .expect("wide integer literal");
        let wide_add = design
            .process_ir
            .values
            .iter()
            .find(|value| {
                matches!(
                    value.kind,
                    ProcessValueKind::Binary {
                        operation: ProcessBinaryOp::SignedAdd,
                        left,
                        ..
                    } if left == wide_literal
                )
            })
            .expect("wide integer addition");
        assert_eq!(wide_add.bit_width, Some(65));
        assert_eq!(design.process_ir.tests.len(), 1);
        assert_eq!(design.process_ir.processes.len(), 4);
        assert!(!design.process_ir.values.is_empty());
        let descriptor = &design.process_ir.tests[0];
        assert_eq!(descriptor.qualified_name, "tests::Smoke");
        assert_eq!(
            descriptor.processes,
            [ProcessId(0), ProcessId(1), ProcessId(2), ProcessId(3)]
        );
        let flag_storage = design
            .process_ir
            .storages
            .iter()
            .find(|storage| storage.name == "flag")
            .expect("flag storage")
            .id;
        let initialization = &design.process_ir.processes[0];
        assert_eq!(initialization.activation, ProcessActivation::Initialization);
        assert!(initialization
            .blocks
            .iter()
            .any(|block| !block.instructions.is_empty()));
        let clock = &design.process_ir.processes[1];
        assert_eq!(clock.label.as_deref(), Some("Smoke::clock"));
        assert_eq!(clock.region, ProcessRegion::Procedural);
        assert_eq!(
            clock.activation,
            ProcessActivation::Reactive {
                sensitivity: vec![ProcessSensitivity::Storage(flag_storage)]
            },
            "a self-toggle clock wakes on its persistent testbench storage"
        );
        assert!(clock
            .blocks
            .iter()
            .any(
                |block| block.instructions.iter().any(|instruction| matches!(
                    instruction,
                    ProcessInstruction::Schedule { delay, .. }
                        if matches!(
                            &design.process_ir.values[delay.0 as usize].kind,
                            ProcessValueKind::Number(ProcessNumber::Integer(words))
                                if words == &[37]
                        )
                ))
            ));
        let process = &design.process_ir.processes[2];
        assert_eq!(process.label.as_deref(), Some("Smoke::stimulus"));
        assert_eq!(process.region, ProcessRegion::Procedural);
        assert_eq!(process.locals.len(), 3);
        assert!(process
            .blocks
            .iter()
            .any(|block| matches!(block.terminator, ProcessTerminator::Branch { .. })));
        assert!(process.blocks.iter().any(|block| matches!(
            &block.terminator,
            ProcessTerminator::Suspend {
                operation: ProcessSuspendOp::AwaitTime,
                arguments,
                ..
            }
                if matches!(
                    &design.process_ir.values[arguments[0].0 as usize].kind,
                    ProcessValueKind::Number(ProcessNumber::Integer(words))
                        if words == &[74]
                )
        )));
        assert!(
            process.blocks.iter().any(|block| matches!(
                &block.terminator,
                ProcessTerminator::Suspend {
                    operation: ProcessSuspendOp::Settle,
                    arguments,
                    ..
                } if arguments.is_empty()
            )),
            "a foreground drive into the DUT must yield until reactive settling"
        );
        let hardware = &design.process_ir.processes[3];
        let input = design
            .signals
            .iter()
            .position(|signal| signal.path.ends_with(".dut.input"))
            .map(|index| SignalId(index as u32))
            .expect("DUT input signal");
        let output = design
            .signals
            .iter()
            .position(|signal| signal.path.ends_with(".dut.output"))
            .map(|index| SignalId(index as u32))
            .expect("DUT output signal");
        assert_eq!(hardware.root, descriptor.root);
        assert_ne!(hardware.owner, descriptor.root);
        assert_eq!(hardware.region, ProcessRegion::Procedural);
        assert_eq!(
            hardware.activation,
            ProcessActivation::Reactive {
                sensitivity: vec![ProcessSensitivity::Signal(input)]
            }
        );
        assert!(hardware
            .blocks
            .iter()
            .any(
                |block| block.instructions.iter().any(|instruction| matches!(
                    instruction,
                    ProcessInstruction::Assign {
                        semantics: ProcessAssignment::StagedSignal,
                        driver_context: Some(_),
                        target,
                        value,
                        ..
                    } if matches!(
                        &design.process_ir.values[target.0 as usize].kind,
                        ProcessValueKind::Signal { signals, .. } if signals == &[output]
                    ) && matches!(
                        &design.process_ir.values[value.0 as usize].kind,
                        ProcessValueKind::Signal { signals, .. } if signals == &[input]
                    )
                ))
            ));
        assert!(process
            .blocks
            .iter()
            .any(|block| matches!(block.terminator, ProcessTerminator::Match { .. })));
        assert!(process
            .blocks
            .iter()
            .any(|block| matches!(block.terminator, ProcessTerminator::For { .. })));
        let loop_header = process
            .blocks
            .iter()
            .find(|block| matches!(block.terminator, ProcessTerminator::For { .. }))
            .expect("missing loop header");
        assert!(
            loop_header.instructions.is_empty(),
            "loop back-edge would replay pre-loop instructions: {loop_header:?}"
        );
        assert!(process
            .blocks
            .iter()
            .any(|block| matches!(block.terminator, ProcessTerminator::Finish { .. })));
        assert!(process.blocks.iter().any(|block| block
            .instructions
            .iter()
            .any(|instruction| matches!(instruction, ProcessInstruction::Schedule { .. }))));
        assert!(clock
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .any(|instruction| matches!(
                instruction,
                ProcessInstruction::Schedule {
                    driver_context: None,
                    ..
                }
            )));
        let assignments = process
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .filter_map(|instruction| match instruction {
                ProcessInstruction::Assign { semantics, .. } => Some(*semantics),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(assignments.contains(&ProcessAssignment::ImmediateLocal));
        assert!(assignments.contains(&ProcessAssignment::ImmediateStorage));
        assert!(assignments.contains(&ProcessAssignment::PerPlace));
        let post_loop_i = process
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .find_map(|instruction| match instruction {
                ProcessInstruction::Assign {
                    semantics, target, ..
                } if matches!(
                    &design.process_ir.values[target.0 as usize].kind,
                    ProcessValueKind::Storage(storage)
                        if design.process_ir.storages[storage.0 as usize].name == "i"
                ) => Some(*semantics),
                _ => None,
            })
            .unwrap_or_else(|| {
                panic!(
                    "missing post-loop write to the shadowed entity-level `i`; storages={:?}, values={:?}",
                    design
                        .process_ir
                        .storages
                        .iter()
                        .map(|storage| &storage.name)
                        .collect::<Vec<_>>(),
                    design.process_ir.values
                )
            });
        // `i` inside the loop is a process local and `i` after it is the
        // entity-level declaration, so finding storage here is also the
        // shadowing check.
        assert_eq!(post_loop_i, ProcessAssignment::ImmediateStorage);
        assert!(
            design
                .process_ir
                .storages
                .iter()
                .any(|storage| storage.name == "i" && storage.owner == descriptor.root),
            "the entity-level `let i` should be testbench storage owned by the test root"
        );
        let flag = design
            .process_ir
            .storages
            .iter()
            .find(|storage| storage.name == "flag")
            .expect("flag storage");
        assert!(flag.initializer.is_some());
        assert!(flag.bindings.iter().any(|binding| {
            binding.direction == LayoutDirection::In
                && design.signals[binding.signal.0 as usize]
                    .path
                    .ends_with(".dut.input")
        }));
        let observed = design
            .process_ir
            .storages
            .iter()
            .find(|storage| storage.name == "observed")
            .expect("observed storage");
        assert!(observed.bindings.iter().any(|binding| {
            binding.direction == LayoutDirection::Out
                && design.signals[binding.signal.0 as usize]
                    .path
                    .ends_with(".dut.output")
        }));
        let dump = design.process_ir.to_ir_string();
        assert!(dump.contains("value %v0"));
        assert!(dump.contains(&format!(
            "test @tests::Smoke root {} processes [%p0, %p1, %p2, %p3]",
            descriptor.root.0
        )));
        // The storage arena is part of the product, so `--emit ir` style dumps
        // have to show it or a migration bug there is invisible.
        assert!(
            dump.contains(&format!("storage %g1 root {} i", descriptor.root.0)),
            "the dump should name the entity-level `i` storage:\n{dump}"
        );
        assert!(dump.contains(&format!(
            "process %p{} root {} owner {} [Smoke::stimulus]",
            process.id.0, descriptor.root.0, descriptor.root.0
        )));
        assert!(design.process_ir.values.iter().any(|value| matches!(
            value.kind,
            ProcessValueKind::Binary {
                operation: ProcessBinaryOp::Eq,
                ..
            }
        )));
        assert!(
            design.process_ir.values.iter().all(|value| {
                !matches!(
                    value.kind,
                    ProcessValueKind::Local { .. } | ProcessValueKind::Storage(_)
                ) || value.bit_width.is_some()
            }),
            "scalar state references need direct-backend widths: {:#?}",
            design.process_ir.values
        );
        for (index, value) in design.process_ir.values.iter().enumerate() {
            assert!(
                crate::ir::process::process_value_dependencies(&value.kind)
                    .into_iter()
                    .all(|dependency| dependency.0 < index as u32),
                "value %{index} is not in dependency order: {value:?}"
            );
        }
        assert_eq!(
            design.process_ir.value_layouts.len(),
            design.process_ir.values.len(),
            "production lowering keeps aggregate metadata arena-aligned"
        );
        assert!(design
            .process_ir
            .values
            .iter()
            .enumerate()
            .any(|(index, value)| {
                matches!(value.kind, ProcessValueKind::Concat(_))
                    && matches!(
                        design.process_ir.value_layouts[index]
                            .as_ref()
                            .map(|layout| &layout.kind),
                        Some(LayoutKind::Packed { .. })
                    )
            }));
    }

    #[test]
    /// Display metadata belongs to the derived Process value, not to the AST
    /// spelling that happened to produce it. Attributes, enum variants and
    /// selects, and an indexed runtime string must therefore retain their
    /// respective Bool/enum/Char identities.
    fn derived_display_values_retain_source_types() {
        let sources = [
            "module tests;\n\
             enum State { Idle, Run, Done }\n\
             #[test] entity Smoke {}\n\
             impl Smoke {\n\
               let flags: [Bool; 0..1] = [false, true];\n\
               let state: State = State::Run;\n\
               let text: string = \"hello\";\n\
               run: process {\n\
                 print!(\"{} {} {} {}\", flags::ascending, state, State::Done,\n\
                   if true { state } else { State::Idle });\n\
                 print!(\"{} {}\", text, text[2]);\n\
               }\n\
             }",
            "module std::logic; pub enum Bool { false, true } attr lang for Bool = \"bool\";",
            "module std::attrs; use std::logic::Bool; pub attr test: Bool for entity; attr lang for test = \"test\";",
            "module std::ops; use std::logic::Bool; pub trait Boolean { fn as_bool() -> Bool; } attr lang for Boolean = \"boolean\"; \
             impl Boolean for Bool { fn as_bool() -> Bool { return self; } }",
            "module std::text; pub type string = [Char];",
            "module std::prelude; pub use std::logic::Bool; pub use std::attrs::test; \
             pub use std::ops::Boolean; pub use std::text::string;",
        ];
        let mut sink = DiagnosticSink::new();
        let mut modules = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect::<Vec<_>>();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let typed = crate::types::check(&modules, &resolved, &mut sink);
        let (hierarchy, plan) = crate::testbench::elaborate(&modules, &resolved, &typed, &mut sink);
        let design = crate::ir::lower_in(
            &modules,
            &resolved,
            &typed,
            &hierarchy,
            Some(&plan),
            &mut sink,
            std::path::Path::new(""),
            false,
        );
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());

        let formatted = design
            .process_ir
            .processes
            .iter()
            .flat_map(|process| &process.blocks)
            .flat_map(|block| &block.instructions)
            .filter_map(|instruction| match instruction {
                ProcessInstruction::Runtime {
                    format: Some(format),
                    ..
                } => Some(format),
                _ => None,
            })
            .flatten()
            .filter_map(|part| match part {
                ProcessFormatPart::Value { value, kind, .. } => Some((*value, kind)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(formatted.len(), 6, "{formatted:#?}");
        assert!(
            formatted.iter().any(|(value, kind)| {
                matches!(kind, ProcessDisplayKind::String)
                    && process_value_source_layout(*value, &design.process_ir)
                        .and_then(crate::ir::SourceLayout::index_range)
                        .and_then(crate::ir::LayoutRange::len)
                        == Some(5)
            }),
            "formatted={formatted:#?} storages={:#?}",
            design.process_ir.storages
        );
        assert!(formatted.iter().any(|(value, kind)| {
            matches!(kind, ProcessDisplayKind::Character)
                && design.process_ir.values[value.0 as usize].bit_width == Some(32)
        }));
        assert!(formatted.iter().any(|(value, kind)| {
            matches!(kind, ProcessDisplayKind::Enum(name) if name.ends_with("Bool"))
                && design.process_ir.values[value.0 as usize].bit_width == Some(1)
        }));
        assert_eq!(
            formatted
                .iter()
                .filter(|(value, kind)| {
                    matches!(kind, ProcessDisplayKind::Enum(name) if name.ends_with("State"))
                        && design.process_ir.values[value.0 as usize].bit_width == Some(2)
                })
                .count(),
            3,
            "{formatted:#?}"
        );
        assert!(design
            .process_ir
            .validate(design.signals.len() as u32)
            .is_empty());
    }

    #[test]
    /// Storage bindings retain the direction of each applied-view field. A
    /// whole bus connection can therefore drive some DUT leaves and observe
    /// others without inventing a direction for the backing struct itself.
    fn storage_bindings_follow_applied_view_directions() {
        let sources = [
            "module tests;\n\
             struct Link { pub request: Bool, pub response: Bool }\n\
             view Slave for Link { request in, response out }\n\
             entity Device { bus: Link Slave }\n\
             impl Device { bus.response = bus.request; }\n\
             #[test] entity Smoke {}\n\
             impl Smoke {\n\
               let link: Link;\n\
               let dut: Device = { .bus = link };\n\
               stimulus: process {}\n\
             }",
            "module std::logic; pub enum Bool { false, true } attr lang for Bool = \"bool\";",
            "module std::attrs; use std::logic::Bool; pub attr test: Bool for entity; attr lang for test = \"test\";",
            "module std::ops; use std::logic::Bool; pub trait Boolean { fn as_bool() -> Bool; } attr lang for Boolean = \"boolean\"; \
             impl Boolean for Bool { fn as_bool() -> Bool { return self; } }",
            "module std::prelude; pub use std::logic::Bool; pub use std::attrs::test; \
             pub use std::ops::Boolean;",
        ];
        let mut sink = DiagnosticSink::new();
        let mut modules = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect::<Vec<_>>();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let typed = crate::types::check(&modules, &resolved, &mut sink);
        let (hierarchy, plan) = crate::testbench::elaborate(&modules, &resolved, &typed, &mut sink);
        let design = crate::ir::lower_in(
            &modules,
            &resolved,
            &typed,
            &hierarchy,
            Some(&plan),
            &mut sink,
            std::path::Path::new(""),
            false,
        );
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());

        let link = design
            .process_ir
            .storages
            .iter()
            .find(|storage| storage.name == "link")
            .expect("link storage");
        let binding = |projection: &str, direction| {
            link.bindings.iter().any(|binding| {
                binding.projection == projection
                    && binding.direction == direction
                    && design.signals[binding.signal.0 as usize]
                        .path
                        .contains(".dut.bus.")
            })
        };
        assert!(binding(".request", LayoutDirection::In));
        assert!(binding(".response", LayoutDirection::Out));
        assert!(design
            .process_ir
            .validate(design.signals.len() as u32)
            .is_empty());
    }

    #[test]
    /// Hardware CFG construction is not conditional on native-test discovery:
    /// ordinary IR/object compilations carry the same canonical process graph.
    fn hardware_processes_lower_without_a_test_plan() {
        let sources = [
            "module gates; entity Gate { input: Bool in, output: Bool out } \
             impl Gate { output = input; }",
            "module std::logic; pub enum Bool { false, true } attr lang for Bool = \"bool\";",
            "module std::ops; use std::logic::Bool; pub trait Boolean { fn as_bool() -> Bool; } attr lang for Boolean = \"boolean\"; \
             impl Boolean for Bool { fn as_bool() -> Bool { return self; } }",
            "module std::prelude; pub use std::logic::Bool; pub use std::ops::Boolean;",
        ];
        let mut sink = DiagnosticSink::new();
        let mut modules = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect::<Vec<_>>();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let typed = crate::types::check(&modules, &resolved, &mut sink);
        let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
        let design = crate::ir::lower_in(
            &modules,
            &resolved,
            &typed,
            &hierarchy,
            None,
            &mut sink,
            std::path::Path::new(""),
            false,
        );
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());
        // The item is simulated as a process: the CFG lowering builds it,
        // with or without a test plan.
        assert_eq!(design.procedural_items.len(), 1);
        assert!(design.process_ir.tests.is_empty());
        assert_eq!(design.process_ir.processes.len(), 1);
        let process = &design.process_ir.processes[0];
        assert_eq!(process.root, process.owner);
        assert_eq!(process.region, ProcessRegion::Procedural);
        assert!(matches!(
            process.activation,
            ProcessActivation::Reactive { ref sensitivity }
                if matches!(sensitivity.as_slice(), [ProcessSensitivity::Signal(_)])
        ));
        assert!(
            design
                .process_ir
                .values
                .iter()
                .all(|value| value.bit_width.is_some()),
            "normalized hardware values must carry backend-ready widths: {:#?}",
            design.process_ir.values
        );
        assert!(design
            .process_ir
            .validate(design.signals.len() as u32)
            .is_empty());
    }

    #[test]
    /// Resolver-selected constants become their executable initializer graph;
    /// a backend must never need the frontend declaration behind a `DefId`.
    fn module_constants_do_not_survive_as_definitions() {
        let sources = [
            "module tests; const EXPECTED: integer = 3; \
             fn choose(a: integer, b: integer) -> integer { \
               let left: integer = a; \
               if left > b { return left; } return b; \
             } \
             #[test] entity Smoke {} \
             impl Smoke { let observed: integer = 0; \
               run: process { observed = choose(observed, EXPECTED); } }",
            "module std::logic; pub enum Bool { false, true } attr lang for Bool = \"bool\";",
            "module std::attrs; use std::logic::Bool; pub attr test: Bool for entity; attr lang for test = \"test\";",
            "module std::ops; use std::logic::Bool; \
             pub trait Boolean { fn as_bool() -> Bool; } attr lang for Boolean = \"boolean\"; \
             impl Boolean for Bool { fn as_bool() -> Bool { return self; } }",
            "module std::prelude; pub use std::logic::Bool; \
             pub use std::attrs::test; pub use std::ops::Boolean;",
        ];
        let mut sink = DiagnosticSink::new();
        let mut modules = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect::<Vec<_>>();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let typed = crate::types::check(&modules, &resolved, &mut sink);
        let (hierarchy, plan) = crate::testbench::elaborate(&modules, &resolved, &typed, &mut sink);
        let design = crate::ir::lower_in(
            &modules,
            &resolved,
            &typed,
            &hierarchy,
            Some(&plan),
            &mut sink,
            std::path::Path::new(""),
            false,
        );
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());

        assert!(design.process_ir.values.iter().any(|value| matches!(
            value.kind,
            ProcessValueKind::Number(ProcessNumber::Integer(ref words))
                if words.as_slice() == [3]
        )));
        assert!(design
            .process_ir
            .values
            .iter()
            .all(|value| !matches!(value.kind, ProcessValueKind::Definition(_))));
        assert!(design
            .process_ir
            .values
            .iter()
            .any(|value| matches!(value.kind, ProcessValueKind::Select { .. })));
        assert!(design
            .process_ir
            .values
            .iter()
            .all(|value| !matches!(value.kind, ProcessValueKind::Call { .. })));
    }

    #[test]
    fn module_metadata_uses_borrowed_constants_without_scalar_seed_tables() {
        let mut sources = [
            "module left;
             pub const COUNT: integer = 3;
             pub const REAL: real = 2.5;
             pub const NAT: natural = 4;
             pub struct Count(integer);
             pub const NOMINAL: Count = Count(6);
             pub fn width() -> integer { return COUNT; }",
            "module right;
             pub const COUNT: integer = 5;
             pub fn width() -> integer { return COUNT; }",
            "module caller;
             const COUNT: integer = 99;
             fn shadow(COUNT: integer) -> integer { return COUNT; }
             const SUM: integer = left::COUNT + right::COUNT;
             const WIDTH: integer = left::width() + right::width();
             const LOCAL: integer = COUNT;
             const SHADOW: integer = shadow(7);
             const REAL_COPY: real = left::REAL;
             const NAT_COPY: natural = left::NAT;
             const NOMINAL_COPY: left::Count = left::NOMINAL;",
        ];
        for _ in 0..2 {
            let mut sink = DiagnosticSink::new();
            let mut modules: Vec<_> = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                })
                .collect();
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let typed = crate::types::check(&modules, &resolved, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let functions = process_functions(&modules, &resolved, &typed);
            let parameters = std::collections::HashMap::from([("COUNT".into(), 123)]);
            let caller = modules
                .iter()
                .find(|module| module.path.segments[0].text == "caller")
                .unwrap();
            for item in &caller.items {
                let ast::Item::Const(constant) = item else {
                    continue;
                };
                let expected = match constant.name.text.as_str() {
                    "COUNT" | "LOCAL" => Some(99),
                    "SUM" | "WIDTH" => Some(8),
                    "SHADOW" => Some(7),
                    "REAL_COPY" | "NAT_COPY" | "NOMINAL_COPY" => None,
                    _ => panic!("uncovered fixture constant"),
                };
                assert_eq!(
                    crate::ir::eval_const_fns(&constant.value, &parameters, &functions, 0),
                    expected,
                    "{}",
                    constant.name.text
                );
            }
            sources.reverse();
        }
    }

    #[test]
    /// Aggregate values which exist only as constants, call arguments, or
    /// process-local initializers retain the recursive source layout required
    /// by native Process lowering. Function signatures provide the context for
    /// anonymous array and struct literals before the AST is discarded.
    fn aggregate_only_values_retain_recursive_layouts() {
        let sources = [
            "module tests; \
             struct Pair { pub a: integer, pub b: integer } \
             type Row = [[integer; 7..4]; -2..-1]; type Alias = Row; \
             fn first(values: [integer; 2]) -> integer { return values[0]; } \
             fn first_pair(value: Pair) -> integer { return value.a; } \
             #[test] entity Smoke {} \
             impl Smoke { \
               const VALUES: [integer; 2] = [7, 8]; \
               let seed: Pair = { .a = 0, .b = 0 }; \
               let result: integer = 0; \
               run: process { \
                 let local: [integer; 2] = [1, 2]; \
                 let labelled: [Alias; 5..4] = [[[1, 2, 3, 4], [5, 6, 7, 8]], [[9, 10, 11, 12], [13, 14, 15, 16]]]; \
                 result = first(local); \
                 result = first(VALUES); \
                 result = first_pair({ .a = 3, .b = 4 }); \
               } \
             }",
            "module std::logic; pub enum Bool { false, true } attr lang for Bool = \"bool\";",
            "module std::attrs; use std::logic::Bool; pub attr test: Bool for entity; attr lang for test = \"test\";",
            "module std::ops; use std::logic::Bool; \
             pub trait Boolean { fn as_bool() -> Bool; } attr lang for Boolean = \"boolean\"; \
             impl Boolean for Bool { fn as_bool() -> Bool { return self; } }",
        ];
        let mut sink = DiagnosticSink::new();
        let mut modules = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect::<Vec<_>>();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let typed = crate::types::check(&modules, &resolved, &mut sink);
        let (hierarchy, plan) = crate::testbench::elaborate(&modules, &resolved, &typed, &mut sink);
        let design = crate::ir::lower_in(
            &modules,
            &resolved,
            &typed,
            &hierarchy,
            Some(&plan),
            &mut sink,
            std::path::Path::new(""),
            false,
        );
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());

        assert_eq!(
            design.process_ir.value_layouts.len(),
            design.process_ir.values.len()
        );
        let local = design
            .process_ir
            .processes
            .iter()
            .flat_map(|process| &process.locals)
            .find(|local| local.name == "labelled")
            .unwrap();
        let mut layout = local.layout.as_ref().unwrap();
        for expected in [(5, 4), (-2, -1), (7, 4)] {
            let LayoutKind::Array { range, element } = &layout.kind else {
                panic!("expected a declaration-owned array dimension");
            };
            let range = range.unwrap();
            assert_eq!((range.left, range.right), expected);
            layout = element;
        }
        let has_layout = |predicate: fn(&ProcessValueKind) -> bool,
                          layout: fn(&LayoutKind) -> bool| {
            design
                .process_ir
                .values
                .iter()
                .zip(&design.process_ir.value_layouts)
                .any(|(value, retained)| {
                    predicate(&value.kind)
                        && retained
                            .as_ref()
                            .is_some_and(|retained| layout(&retained.kind))
                })
        };
        assert!(has_layout(
            |kind| matches!(kind, ProcessValueKind::Array(_)),
            |layout| matches!(layout, LayoutKind::Array { .. })
        ));
        assert!(has_layout(
            |kind| matches!(kind, ProcessValueKind::Construct { .. }),
            |layout| matches!(layout, LayoutKind::Struct { .. })
        ));
        assert!(design
            .process_ir
            .values
            .iter()
            .zip(&design.process_ir.value_layouts)
            .all(|(value, layout)| layout
                .as_ref()
                .and_then(SourceLayout::packed_width)
                .is_none_or(|width| value.bit_width == Some(width))));
        assert!(design
            .process_ir
            .values
            .iter()
            .all(|value| !matches!(value.kind, ProcessValueKind::Definition(_))));
        assert!(design
            .process_ir
            .validate(design.signals.len() as u32)
            .is_empty());
    }

    #[test]
    /// Checked nominal families and source implementation declarations use
    /// one canonical dispatch key, and a trait implementation inherits every
    /// default body it did not override.
    fn process_function_index_canonicalizes_families_and_defaults() {
        let sources = [
            "module std::bits; pub struct unsigned(integer);",
            "module tests; trait Meter { fn label() -> integer { return 7; } } \
             struct Plain(integer); impl Meter for Plain {}",
        ];
        let mut sink = DiagnosticSink::new();
        let mut modules = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect::<Vec<_>>();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());

        let typed = crate::types::check(&modules, &resolved, &mut sink);
        let functions = process_functions(&modules, &resolved, &typed);
        // The declaration each module's one struct introduces.
        let declared = |module: usize| {
            modules[module]
                .items
                .iter()
                .find_map(|item| match item {
                    ast::Item::Struct(declaration) => resolved.declared(declaration.name.span),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(
            functions.nominal_type_key(declared(0)).as_deref(),
            Some("unsigned")
        );
        assert_eq!(
            functions
                .get_associated_of(Some(functions.impl_owner_of(declared(1))), "label")
                .map(|function| function.name.text.as_str()),
            Some("label")
        );
    }

    #[test]
    fn process_function_index_retains_shared_enum_encodings() {
        let mut sink = DiagnosticSink::default();
        let mut modules = [crate::syntax::parse_module(
            FileId(0),
            "module model;
            enum Code { First = 9, Next }
            fn width() -> integer { return integer(Code::Next); }
            const RESULT: integer = width();",
            &mut sink,
        )];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let typed = crate::types::check(&modules, &resolved, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let functions = process_functions(&modules, &resolved, &typed);
        let ast::Item::Const(constant) = &modules[0].items[2] else {
            panic!("constant")
        };
        assert_eq!(
            crate::ir::eval_const_fns(
                &constant.value,
                &std::collections::HashMap::new(),
                &functions,
                0
            ),
            Some(10)
        );
    }

    fn whole_suffix(suffix: &ConstantSuffix<'_>, input: u64) -> Option<u64> {
        match suffix_number(&input.to_string(), suffix)? {
            ProcessNumber::Integer(words) => words.first().copied(),
            ProcessNumber::Real(_) => None,
        }
    }

    fn real_suffix(suffix: &ConstantSuffix<'_>, input: f64) -> Option<f64> {
        match suffix_number(&format!("{input:?}"), suffix)? {
            ProcessNumber::Real(bits) => Some(f64::from_bits(bits)),
            ProcessNumber::Integer(_) => None,
        }
    }

    #[test]
    fn suffix_contracts_borrow_source_and_preserve_alias_identity() {
        let sources = [
            "module left;
             pub struct Measure(integer);
             type Alias = Measure;
             type Amount = integer;
             impl Suffix<\"ticks\", integer> for Alias {
                 static fn helper(value: Amount) -> Alias { return Alias(value + 99); }
                 static fn suffix(value: Amount) -> Alias { return Alias(value * 37); }
             }
             impl Suffix<\"wrong\", integer> for Measure {
                 static fn suffix(value: integer) -> Measure { return right::Measure(value * 37); }
             }
             pub struct Rate(real);
             type RateAlias = Rate;
             type Scalar = real;
             impl Suffix<\"cycles\", real> for RateAlias {
                 static fn suffix(value: Scalar) -> RateAlias { return RateAlias(value * 1000.0); }
             }
             fn adjust(value: Amount) -> Amount { let local: Amount = value + 1; return local * 37; }
             impl Suffix<\"helper\", integer> for Alias {
                 static fn suffix(value: Amount) -> Alias {
                     let local: Amount = value;
                     return Alias(adjust(local));
                 }
             }",
            "module right; pub struct Measure(integer);",
        ];
        for reversed in [false, true] {
            let mut sink = DiagnosticSink::new();
            let mut modules: Vec<_> = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                })
                .collect();
            if reversed {
                modules.reverse();
            }
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());
            let mut functions = crate::ir::FunctionIndex::new(&resolved);
            for item in modules.iter().flat_map(|module| &module.items) {
                functions.insert_declaration(item);
            }
            let suffixes = constant_suffixes(&modules, &functions);
            assert_eq!(suffixes.len(), 4);
            let [ticks] = suffixes["ticks"].as_slice() else {
                panic!("only the suffix method is a literal implementation");
            };
            assert!(matches!(ticks.domain, SuffixDomain::Integer));
            assert_eq!(whole_suffix(ticks, 2), Some(74));
            for input in [0, 1, 2, 7, 19, 1000] {
                let value = crate::types::consteval::evaluate_function(
                    ticks.function,
                    vec![crate::types::consteval::Value::Integer(i128::from(input))],
                    &crate::types::consteval::Source::new(ticks.declarations),
                    0,
                )
                .unwrap();
                let crate::types::consteval::Value::Record { owner, fields } = value else {
                    panic!("the shared evaluator must retain the suffix target");
                };
                assert_eq!(owner, ticks.target);
                let [crate::types::consteval::Value::Integer(value)] = fields.as_ref() else {
                    panic!("integer-backed suffix");
                };
                assert_eq!(u64::try_from(*value).ok(), whole_suffix(ticks, input));
            }
            assert!(
                modules
                    .iter()
                    .flat_map(|module| &module.items)
                    .filter_map(|item| match item {
                        ast::Item::Impl(implementation) => Some(&implementation.items),
                        _ => None,
                    })
                    .flatten()
                    .any(|item| matches!(
                        item,
                        ast::ImplItem::Fn(function) if std::ptr::eq(function, ticks.function)
                    )),
                "the suffix function is borrowed from source"
            );
            let [wrong] = suffixes["wrong"].as_slice() else {
                panic!("one wrong-owner constructor probe");
            };
            assert_eq!(whole_suffix(wrong, 2), None);
            assert!(
                crate::types::consteval::evaluate_function(
                    wrong.function,
                    vec![crate::types::consteval::Value::Integer(2)],
                    &crate::types::consteval::Source::new(wrong.declarations),
                    0,
                )
                .is_err(),
                "matching storage cannot authorize the wrong nominal return type"
            );
            let [cycles] = suffixes["cycles"].as_slice() else {
                panic!("one real suffix implementation");
            };
            assert!(matches!(cycles.domain, SuffixDomain::Real));
            assert_eq!(real_suffix(cycles, 2.5), Some(2500.0));
            for input in [0.0, 2.5, 1.25] {
                let value = crate::types::consteval::evaluate_function(
                    cycles.function,
                    vec![crate::types::consteval::Value::Real(input)],
                    &crate::types::consteval::Source::new(cycles.declarations),
                    0,
                )
                .unwrap();
                let crate::types::consteval::Value::Record { owner, fields } = value else {
                    panic!("the shared evaluator must retain the suffix target");
                };
                assert_eq!(owner, cycles.target);
                let [crate::types::consteval::Value::Real(value)] = fields.as_ref() else {
                    panic!("real-backed suffix");
                };
                assert_eq!(
                    value.to_bits(),
                    real_suffix(cycles, input).unwrap().to_bits()
                );
            }
            let [helper] = suffixes["helper"].as_slice() else {
                panic!("one helper-backed suffix");
            };
            assert_eq!(whole_suffix(helper, 2), Some(111));
            let value = crate::types::consteval::evaluate_function(
                helper.function,
                vec![crate::types::consteval::Value::Integer(2)],
                &crate::types::consteval::Source::new(helper.declarations),
                0,
            )
            .unwrap();
            let crate::types::consteval::Value::Record { owner, fields } = value else {
                panic!("helper result retains its target");
            };
            assert_eq!(owner, helper.target);
            assert_eq!(
                fields.as_ref(),
                [crate::types::consteval::Value::Integer(111)]
            );
        }
    }

    #[test]
    fn shared_real_suffixes_keep_self_helpers_and_nominal_scope() {
        let mut sources = [
            "module left;
             pub struct Rate(real); type Scalar = real; type Target = Rate;
             fn adjust(value: Scalar) -> Scalar { return value + 1.0; }
             impl Suffix<\"linear\", real> for Target {
                 static fn suffix(value: Scalar) -> Self { return Self(value * 37.0); }
             }
             impl Suffix<\"helper_real\", real> for Target {
                 static fn suffix(value: Scalar) -> Self {
                     let local: Scalar = value;
                     return Self(adjust(local));
                 }
             }
             impl Suffix<\"wrong_real\", real> for Target {
                 static fn suffix(value: Scalar) -> Self { return right::Rate(value); }
             }",
            "module right;
             pub struct Rate(real);
             impl Suffix<\"other_real\", real> for Rate {
                 static fn suffix(value: real) -> Self { return Self(value * 3.0); }
             }",
        ];
        for _ in 0..2 {
            let mut sink = DiagnosticSink::default();
            let mut modules: Vec<_> = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                })
                .collect();
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let mut functions = crate::ir::FunctionIndex::new(&resolved);
            for item in modules.iter().flat_map(|module| &module.items) {
                functions.insert_declaration(item);
            }
            let suffixes = constant_suffixes(&modules, &functions);
            for input in [0.0, 2.5, 1.25] {
                for (symbol, expected) in [
                    ("linear", input * 37.0),
                    ("helper_real", input + 1.0),
                    ("other_real", input * 3.0),
                ] {
                    let [suffix] = suffixes[symbol].as_slice() else {
                        panic!("unique suffix")
                    };
                    assert_eq!(
                        real_suffix(suffix, input).map(f64::to_bits),
                        Some(expected.to_bits()),
                        "{symbol} for {input:?}"
                    );
                }
            }
            let [wrong] = suffixes["wrong_real"].as_slice() else {
                panic!("wrong owner")
            };
            assert!(real_suffix(wrong, 2.5).is_none());
            sources.reverse();
        }
    }

    #[test]
    /// A suffix implementation over `real` is folded from its std source body
    /// just like integer time units, retaining the exact IEEE-754 payload in
    /// canonical Process IR.
    fn real_suffix_body_folds_to_process_number() {
        let source = "module units; struct frequency(real); \
            impl Suffix<\"MHz\", real> for frequency { \
                static fn suffix(value: real) -> frequency { \
                    return frequency(value * 1000000.0); \
                } \
            }";
        let mut sink = DiagnosticSink::new();
        let mut modules = vec![crate::syntax::parse_module(FileId(0), source, &mut sink)];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());

        let mut functions = crate::ir::FunctionIndex::new(&resolved);
        for item in modules.iter().flat_map(|module| &module.items) {
            functions.insert_declaration(item);
        }
        let suffixes = constant_suffixes(&modules, &functions);
        let [suffix] = suffixes
            .get("MHz")
            .map(Vec::as_slice)
            .expect("MHz suffix implementation")
        else {
            panic!("expected exactly one MHz suffix implementation");
        };
        assert!(matches!(suffix.domain, SuffixDomain::Real));
        assert_eq!(real_suffix(suffix, 2.5), Some(2_500_000.0));
    }

    #[test]
    /// Validation must reject a process whose owner or entry block does not
    /// exist, since the native runtime could not execute one.
    fn design_validator_rejects_invalid_process_ownership_and_entry() {
        let span = crate::diag::Span::new(FileId(0), 0..1);
        let design = Design {
            process_ir: ProcessIr {
                functions: Vec::new(),
                calls: Vec::new(),
                storages: Vec::new(),
                processes: vec![ProcessCfg {
                    id: ProcessId(0),
                    root: crate::elab::InstanceId(1),
                    owner: crate::elab::InstanceId(1),
                    label: None,
                    span,
                    activation: ProcessActivation::TimeZero,
                    region: ProcessRegion::Procedural,
                    entry: ProcessBlockId(1),
                    inline_calls: Vec::new(),
                    locals: Vec::new(),
                    blocks: vec![ProcessBlock {
                        id: ProcessBlockId(0),
                        instructions: vec![ProcessInstruction::Runtime {
                            operation: ProcessRuntimeOp::Print,
                            arguments: vec![crate::ir::ProcessValueId(9)],
                            format: None,
                            span,
                        }],
                        terminator: ProcessTerminator::Return {
                            value: None,
                            span: None,
                        },
                    }],
                }],
                tests: vec![ProcessTest {
                    entity: crate::resolve::DefId(0),
                    root: crate::elab::InstanceId(0),
                    qualified_name: "tests::Broken".to_string(),
                    span,
                    directives: Default::default(),
                    processes: vec![ProcessId(0)],
                }],
                values: Vec::new(),
                value_layouts: vec![None],
            },
            ..Design::default()
        };
        let issues = design.validate();
        assert!(
            issues
                .iter()
                .any(|issue| issue.contains("invalid entry block")),
            "{issues:?}"
        );
        assert!(
            issues
                .iter()
                .any(|issue| issue.contains("assigned to another root")),
            "{issues:?}"
        );
        assert!(
            issues.iter().any(|issue| issue.contains("invalid value")),
            "{issues:?}"
        );
        assert!(
            issues
                .iter()
                .any(|issue| issue.contains("value layout arena")),
            "{issues:?}"
        );
    }
}

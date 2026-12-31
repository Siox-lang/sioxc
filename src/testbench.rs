//! Shared native-test discovery and hierarchy planning.
//!
//! This module is the boundary between the ordinary resolved/type-checked
//! frontend and Process IR. Attribute discovery happens once; elaboration and
//! the LLVM/runtime path consume the same [`TestPlan`].

use std::collections::{HashMap, HashSet};

use crate::diag::{DiagnosticSink, FileId, Span};
use crate::elab::{Hierarchy, InstanceId};
use crate::resolve::{DefId, Resolved, TestDirectives};
use crate::syntax::ast::Item;
use crate::syntax::ast::{Expr, ImplItem, Stmt, Type, UnOp};
use crate::syntax::Module;
use crate::types::Typed;

/// One test entity after discovery and hierarchy elaboration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestCase {
    /// Stable identity of the entity declaration.
    pub entity: DefId,
    /// Root of this test's independently elaborated hierarchy.
    pub root: InstanceId,
    /// Module-qualified name used by native filtering and reports.
    pub qualified_name: String,
    /// Entity declaration span for selection diagnostics and tooling.
    pub span: Span,
    /// `#[should_fail]` and `#[ignore]`.
    pub directives: TestDirectives,
}

/// The canonical native-test input shared by elaboration and Process lowering.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestPlan {
    /// The discovered tests, in declaration order.
    pub tests: Vec<TestCase>,
}

impl TestPlan {
    /// Whether the plan found no tests, in which case there is nothing to
    /// build.
    pub fn is_empty(&self) -> bool {
        self.tests.is_empty()
    }

    /// How many tests the plan holds.
    pub fn len(&self) -> usize {
        self.tests.len()
    }
}

/// One `#[test]` entity found during discovery, before its hierarchy
/// is elaborated.
#[derive(Clone, Debug)]
struct DiscoveredTest {
    /// The entity declaration carrying `#[test]`.
    entity: DefId,
    /// Module-qualified name the harness reports the test under.
    qualified_name: String,
    /// Declaration span, for diagnostics.
    span: Span,
    directives: TestDirectives,
    module_file: FileId,
}

/// Discover the canonical std tests, elaborate exactly their hierarchies, and
/// bind those roots into the backend-neutral plan.
pub fn elaborate(
    modules: &[Module],
    resolved: &Resolved,
    typed: &Typed,
    sink: &mut DiagnosticSink,
) -> (Hierarchy, TestPlan) {
    elaborate_selected(modules, resolved, typed, sink, None)
}

/// The same discovery/elaboration path with an explicit owning-source filter.
/// This keeps package policy out of the compiler and dependency tests out of
/// a package tool's selected native harness.
pub fn elaborate_selected(
    modules: &[Module],
    resolved: &Resolved,
    typed: &Typed,
    sink: &mut DiagnosticSink,
    sources: Option<&HashSet<FileId>>,
) -> (Hierarchy, TestPlan) {
    let mut discovered = discover(modules, resolved);
    discovered.retain(|test| sources.is_none_or(|files| files.contains(&test.module_file)));
    elaborate_discovered(modules, resolved, typed, sink, discovered)
}

/// The same for the test entity `name` alone.
pub(crate) fn elaborate_named(
    modules: &[Module],
    resolved: &Resolved,
    typed: &Typed,
    sink: &mut DiagnosticSink,
    name: &str,
) -> (Hierarchy, TestPlan) {
    let mut discovered = discover(modules, resolved);
    discovered.retain(|test| test.qualified_name.rsplit("::").next() == Some(name));
    elaborate_discovered(modules, resolved, typed, sink, discovered)
}

fn elaborate_discovered(
    modules: &[Module],
    resolved: &Resolved,
    typed: &Typed,
    sink: &mut DiagnosticSink,
    discovered: Vec<DiscoveredTest>,
) -> (Hierarchy, TestPlan) {
    let selected: HashSet<DefId> = discovered.iter().map(|test| test.entity).collect();
    let hierarchy = crate::elab::elaborate_entities(modules, resolved, typed, sink, &selected);

    let by_entity: HashMap<DefId, &DiscoveredTest> =
        discovered.iter().map(|test| (test.entity, test)).collect();
    let tests = hierarchy
        .roots
        .iter()
        .filter_map(|&root| {
            let entity = hierarchy.instance(root).entity_id;
            let test = by_entity.get(&entity)?;
            Some(TestCase {
                entity,
                root,
                qualified_name: test.qualified_name.clone(),
                span: test.span,
                directives: test.directives,
            })
        })
        .collect();

    (hierarchy, TestPlan { tests })
}

/// Whether one statement is the self-inverting delayed assignment that
/// makes a clock (`clk = not clk after P;`). Outside a process it runs
/// free, as VHDL's concurrent `clk <= not clk after P;` does: it is a
/// process sensitive to `clk`. Inside a process it is one delayed write
/// like any other, and the callers ask only about a statement outside
/// one. The `after` delay is required: without it the assignment is
/// combinational and would oscillate within a single delta cycle.
pub(crate) fn is_clock_statement(statement: &Stmt) -> bool {
    let Stmt::Assign {
        target,
        value: Expr::Unary {
            op: UnOp::Not, rhs, ..
        },
        after: Some(_),
        ..
    } = statement
    else {
        return false;
    };
    crate::syntax::pretty::expr_string(target) == crate::syntax::pretty::expr_string(rhs)
}

/// Collect entities carrying the canonical std `#[test]` directive.
fn discover(modules: &[Module], resolved: &Resolved) -> Vec<DiscoveredTest> {
    modules
        .iter()
        .flat_map(|module| {
            module
                .items
                .iter()
                .map(move |item| (module.span.file, item))
        })
        .filter_map(|(module_file, item)| {
            let Item::Entity(entity) = item else {
                return None;
            };
            if !entity
                .attrs
                .iter()
                .any(|attribute| crate::resolve::is_enabled_std_test_attribute(resolved, attribute))
            {
                return None;
            }
            let id = resolved.declared(entity.name.span)?;
            Some(DiscoveredTest {
                entity: id,
                qualified_name: resolved
                    .qualified_name(id)
                    .unwrap_or_else(|| entity.name.text.clone()),
                span: entity.span,
                directives: TestDirectives::of(resolved, &entity.attrs),
                module_file,
            })
        })
        .collect()
}

/// Inherent implementation items belonging to one resolved entity.
///
/// Test discovery and Process-IR lowering enter a test body through this
/// identity-based lookup. Keeping it beside [`TestPlan`] avoids a second
/// owner/name matching rule at the lowering boundary.
pub fn implementation_items<'a>(
    modules: &'a [Module],
    resolved: &Resolved,
    entity: DefId,
) -> Vec<&'a ImplItem> {
    modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| match item {
            Item::Impl(implementation)
                if implementation.trait_.is_none()
                    && type_def_id(&implementation.target, resolved) == Some(entity) =>
            {
                Some(implementation.items.iter())
            }
            _ => None,
        })
        .flatten()
        .collect()
}

/// [`implementation_items`] of every entity, for one who asks for most of them.
pub(crate) fn items_by_entity<'a>(
    modules: &'a [Module],
    resolved: &Resolved,
) -> HashMap<DefId, Vec<&'a ImplItem>> {
    let mut items = HashMap::<_, Vec<_>>::new();
    for item in modules.iter().flat_map(|module| &module.items) {
        if let Item::Impl(implementation) = item {
            if implementation.trait_.is_none() {
                if let Some(entity) = type_def_id(&implementation.target, resolved) {
                    items
                        .entry(entity)
                        .or_default()
                        .extend(&implementation.items);
                }
            }
        }
    }
    items
}

/// The definition a type expression ultimately names, looking through
/// generic application and indexing. `None` when it resolves to nothing.
fn type_def_id(ty: &Type, resolved: &Resolved) -> Option<DefId> {
    match ty {
        Type::Path(path) => resolved.resolved(path.span),
        Type::Generic { base, .. } | Type::Indexed { base, .. } => type_def_id(base, resolved),
        Type::View { view, .. } => resolved.resolved(view.span),
        Type::Tuple { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::{DiagnosticSink, FileId};

    /// Parse `source` together with the minimal `Bool` stub test discovery
    /// needs (`#[test]` itself is built in), returning the modules and their
    /// sink.
    fn modules(source: &str) -> (Vec<Module>, DiagnosticSink) {
        let primitive =
            "module core::primitive; pub enum Bool { false, true } attr lang for Bool = \"bool\";";
        let prelude = "module core::prelude; pub use core::primitive::Bool;";
        let mut sink = DiagnosticSink::new();
        let modules = [source, primitive, prelude]
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect();
        (modules, sink)
    }

    #[test]
    /// `#[test]` is a built-in directive: a module's own `attr test`, bound
    /// with `attr test for X = true;`, is metadata and never makes a test.
    fn discovery_uses_the_builtin_directive_not_a_namesake_attribute() {
        let source = "module tests;\n\
            pub attr test: Bool for entity = false;\n\
            #[test] entity Enabled {}\n\
            entity Custom {}\n\
            attr test for Custom = true;\n";
        let (mut modules, mut sink) = modules(source);
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let typed = crate::types::check(&modules, &resolved, &mut sink);
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());

        let (hierarchy, plan) = elaborate(&modules, &resolved, &typed, &mut sink);
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());
        assert_eq!(plan.len(), 1);
        assert_eq!(plan.tests[0].qualified_name, "tests::Enabled");
        assert_eq!(hierarchy.roots, vec![plan.tests[0].root]);
    }

    #[test]
    /// Concurrent foreground entries belong to the same selected test root;
    /// discovery must not impose a process-count limit on the fixed scheduler.
    fn native_tests_accept_multiple_foreground_processes_and_clocks() {
        let diagnostics = |source: &str| {
            let (mut modules, mut sink) = modules(source);
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            // These discovery fixtures intentionally omit operator/macro
            // implementations; native semantic coverage lives in the corpus.
            let (_, plan) = elaborate(&modules, &resolved, &Typed::default(), &mut sink);
            assert_eq!(plan.len(), 1);
            sink.error_count()
        };

        assert_eq!(
            diagnostics(
                "module tests;\n#[test] entity T {}\n\
                 impl T { first: process {} second: process {} }\n"
            ),
            0,
            "the native scheduler must not serialize concurrent stimulus"
        );
        assert_eq!(
            diagnostics(
                "module tests;\n#[test] entity T {}\n\
                 impl T {\n\
                   let clk: Bool = false;\n\
                   clk = not clk after 1;\n\
                   stimulus: process {}\n\
                 }\n"
            ),
            0,
            "a canonical background clock and one foreground process are supported"
        );
        assert_eq!(
            diagnostics(
                "module tests;\n#[test] entity T {}\n\
                 impl T { stimulus: process {} print!(\"legacy\"); }\n"
            ),
            0,
            "legacy impl-scope stimulus is an independent sequence too"
        );
    }
}

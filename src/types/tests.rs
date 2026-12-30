//! Tests for semantic analysis: type checking and its diagnostics.

use super::*;
use crate::diag::FileId;

mod applied_method_contexts;
mod applied_types;
mod attributes;
mod calls;
mod concat_identity;
mod declaration_index;
mod declarations;
mod generic_layouts;
mod instantiation_layers;
mod lang_items;
mod matches;
mod method_contracts;
mod operators;
mod statements;
mod trait_contracts;
mod tuples;
mod type_attribute_contracts;
mod visibility;
mod writes;

const CORE_OPS: &str = include_str!("../../core/ops.siox");
/// What `core::ops` takes from `core::option`.
const CORE_OPTION: &str = "module core::option; pub enum Option<T> { None, Some(T) } \
                           attr lang for Option = \"option\";";
/// `From` as `core::convert` declares it, without the fallible conversions
/// after it, which name other modules, and `Assign` of `core::ops`.
fn core_convert() -> String {
    let source = include_str!("../../core/convert.siox");
    let start = source.find("// Explicit conversion").unwrap();
    let end = source.find("// A conversion that can fail").unwrap();
    let ops = include_str!("../../core/ops.siox");
    let assign = &ops[ops.find("pub trait Assign").unwrap()..];
    let assign = &assign[..assign.find("// `and`").unwrap()];
    format!(
        "module core::convert;\n{}{assign}attr lang for Assign = \"assign\";\n",
        &source[start..end]
    )
}

const VEC: &str = "\n\
        enum Bit { '0', '1' }\n\
        enum Logic { '0', '1', 'Z', 'X', 'U', 'W', 'L', 'H', '-' }\n\
        use core::primitive::Bool;\n\
        enum Ordering { Less, Equal, Greater }\n\
        trait ClockLike { fn rising() -> Bool; }\n\
        impl Boolean for Bit { fn as_bool() -> Bool { return true; } }\n\
        impl Boolean for Bool { fn as_bool() -> Bool { return self; } }\n\
        impl ClockLike for Bit { fn rising() -> Bool { return false; } }\n\
        impl And<Bool, Bool> for Bool { fn and(rhs: Bool) -> Bool { return self; } }\n\
        impl Or<Bool, Bool> for Bool { fn or(rhs: Bool) -> Bool { return self; } }\n\
        impl Not<Bool> for Bool { fn not() -> Bool { return self; } }\n\
        impl And<Bit, Bit> for Bit { fn and(rhs: Bit) -> Bit { return self; } }\n\
        impl Or<Bit, Bit> for Bit { fn or(rhs: Bit) -> Bit { return self; } }\n\
        impl Not<Bit> for Bit { fn not() -> Bit { return self; } }\n\
        impl And<Logic, Logic> for Logic { fn and(rhs: Logic) -> Logic { return self; } }\n\
        impl Or<Logic, Logic> for Logic { fn or(rhs: Logic) -> Logic { return self; } }\n\
        impl Not<Logic> for Logic { fn not() -> Logic { return self; } }\n\
        impl<T: And<T, T>> And<T, T> for [T] { fn and(rhs: [T]) -> [T] { return self; } }\n\
        impl<T: Or<T, T>> Or<T, T> for [T] { fn or(rhs: [T]) -> [T] { return self; } }\n\
        impl<T: Not<T>> Not<T> for [T] { fn not() -> [T] { return self; } }\n\
        #[vector] struct unsigned([Logic]);\n\
        impl Prefix<\"x\", [Char]> for unsigned {}\n\
        impl Prefix<\"o\", [Char]> for unsigned {}\n\
        impl Add<unsigned, unsigned> for unsigned { fn add(rhs: unsigned) -> unsigned { return self; } }\n\
        impl Div<unsigned, unsigned> for unsigned { fn div(rhs: unsigned) -> unsigned { return self; } }\n\
        impl Eq<unsigned> for unsigned { fn eq(rhs: unsigned) -> Bool { return true; } }\n\
        impl Ord<unsigned> for unsigned { fn lt(rhs: unsigned) -> Bool { return false; } fn le(rhs: unsigned) -> Bool { return true; } }\n\
        #[vector] struct signed([Logic]);\n";

/// `module m` with [`VEC`] appended, whose integer words come from a
/// `std::bits` that registers their lang roles: a numeric domain or
/// promotion is the role's, never the spelling `unsigned`/`signed`'s.
fn numeric_modules(src: &str, sink: &mut DiagnosticSink) -> Vec<Module> {
    let vec = VEC
        .replace("enum Logic", "pub enum Logic")
        .replace(
            "#[vector] struct unsigned([Logic]);",
            "use std::bits::unsigned;",
        )
        .replace(
            "#[vector] struct signed([Logic]);",
            "use std::bits::signed;",
        );
    let words = "module std::bits; use m::Logic;
        #[vector] pub struct unsigned([Logic]); #[vector] pub struct signed([Logic]);
        attr lang for unsigned = \"packed_word\"; attr lang for signed = \"signed_word\";";
    with_core(
        vec![
            crate::syntax::parse_module(FileId(0), &format!("{src}{vec}"), sink),
            crate::syntax::parse_module(FileId(1), words, sink),
        ],
        sink,
    )
}

/// Type-check `src` with the vector prelude appended and return its error
/// count.
fn check_src(src: &str) -> usize {
    let src = format!("{src}{VEC}");
    let src = src.as_str();
    let mut sink = DiagnosticSink::new();
    let module = crate::syntax::parse_module(FileId(0), src, &mut sink);
    let modules = with_core(vec![module], &mut sink);
    check_parsed(modules, sink, src)
}

/// [`check_src`] over [`numeric_modules`].
fn check_numeric_src(src: &str) -> usize {
    let mut sink = DiagnosticSink::new();
    let modules = numeric_modules(src, &mut sink);
    check_parsed(modules, sink, src)
}

fn check_parsed(mut modules: Vec<Module>, mut sink: DiagnosticSink, src: &str) -> usize {
    assert_eq!(sink.error_count(), 0, "source failed to parse:\n{src}");
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    crate::resolve::attributes::attach(&mut modules, &resolved, &mut sink);
    crate::resolve::attributes::fold_reads(&mut modules, &resolved, &mut sink);
    let parse_resolve_errors = sink.error_count();
    check(&modules, &resolved, &mut sink);
    sink.error_count() - parse_resolve_errors
}

/// Type-check several sources as one program and return the sink.
fn check_modules(sources: &[(&str, FileId)]) -> DiagnosticSink {
    let mut sink = DiagnosticSink::new();
    let modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let mut modules = with_core(modules, &mut sink);
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    crate::resolve::attributes::attach(&mut modules, &resolved, &mut sink);
    crate::resolve::attributes::fold_reads(&mut modules, &resolved, &mut sink);
    check(&modules, &resolved, &mut sink);
    sink
}

/// Collect the diagnostic codes checking `src` produces.
fn diag_codes(src: &str) -> Vec<String> {
    let src = format!("{src}{VEC}");
    let mut sink = DiagnosticSink::new();
    let module = crate::syntax::parse_module(FileId(0), &src, &mut sink);
    let mut modules = with_core(vec![module], &mut sink);
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    crate::resolve::attributes::attach(&mut modules, &resolved, &mut sink);
    crate::resolve::attributes::fold_reads(&mut modules, &resolved, &mut sink);
    check(&modules, &resolved, &mut sink);
    sink.diagnostics()
        .iter()
        .map(|d| format!("{:?}", d.code))
        .collect()
}

/// The number of warnings with a given code emitted while checking `src`.
fn warnings(src: &str, code: &str) -> usize {
    let src = format!("{src}{VEC}");
    let src = src.as_str();
    let mut sink = DiagnosticSink::new();
    let module = crate::syntax::parse_module(FileId(0), src, &mut sink);
    let modules = with_core(vec![module], &mut sink);
    count_warnings(modules, sink, code)
}

/// [`warnings`] over [`numeric_modules`].
fn numeric_warnings(src: &str, code: &str) -> usize {
    let mut sink = DiagnosticSink::new();
    let modules = numeric_modules(src, &mut sink);
    count_warnings(modules, sink, code)
}

fn count_warnings(mut modules: Vec<Module>, mut sink: DiagnosticSink, code: &str) -> usize {
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    crate::resolve::attributes::attach(&mut modules, &resolved, &mut sink);
    crate::resolve::attributes::fold_reads(&mut modules, &resolved, &mut sink);
    check(&modules, &resolved, &mut sink);
    sink.diagnostics()
        .iter()
        .filter(|d| d.code == Some(code))
        .count()
}

/// Use the real Boolean declaration instead of a spelling-based test fallback,
/// and give the real `core::ops` the `Option` it names.
fn with_core(mut modules: Vec<Module>, sink: &mut DiagnosticSink) -> Vec<Module> {
    let has = |modules: &[Module], name: &str| {
        modules.iter().any(|module| {
            let path = module.path.segments.iter().map(|part| part.text.as_str());
            path.eq(["core", name])
        })
    };
    let mut add = |modules: &mut Vec<Module>, source| {
        let last = modules.iter().map(|module| module.span.file.0).max();
        let file = FileId(last.unwrap_or(0) + 1);
        modules.push(crate::syntax::parse_module(file, source, sink));
    };
    if !has(&modules, "primitive") {
        add(&mut modules, include_str!("../../core/primitive.siox"));
    }
    if has(&modules, "ops") && !has(&modules, "option") {
        add(&mut modules, CORE_OPTION);
        // As the compiler does before it resolves names; the generated text
        // is a file after the modules'.
        let mut files = crate::diag::SourceMap::new();
        for module in 0..modules.len() {
            files.add(module.to_string(), "");
        }
        crate::syntax::assoc::substitute(&mut modules, sink);
        crate::syntax::sum::lower(&mut modules, &mut files, sink);
    }
    modules
}

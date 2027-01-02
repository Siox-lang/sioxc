//! An item stands above what uses it, as a declaration does in VHDL: `y =
//! twice(2); ... fn twice(..)` ran, and so did a `use` below what it imports.
//! Functions that call each other have a forward declaration.
#![cfg(feature = "llvm")]

use siox::compiler::{
    Compilation, CompileRequest, Compiler, Emit, Extern, ModuleSource, SourceInput,
};
use siox::diag::{Applicability, Diagnostic, Severity};
use std::process::Command;

fn request(name: &str, source: &str, emit: Emit) -> CompileRequest {
    let dir = std::env::temp_dir().join(format!("siox_items_in_order_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = SourceInput::memory(dir.join("m.siox"), source.to_string());
    CompileRequest::new(input, emit).with_output(dir.join(name))
}

fn compile(request: CompileRequest) -> Compilation {
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(request)
}

/// What the tests of `request` print.
#[track_caller]
fn runs(name: &str, request: CompileRequest) -> Vec<String> {
    let binary = std::env::temp_dir()
        .join(format!("siox_items_in_order_{}", std::process::id()))
        .join(name);
    let compilation = compile(request);
    let said = compilation.render_diagnostics();
    assert!(compilation.succeeded(), "{name}: {said}");
    let output = Command::new(&binary).output().unwrap();
    let _ = std::fs::remove_file(binary);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    (text.lines())
        .filter_map(|line| line.strip_prefix("> "))
        .map(str::to_string)
        .collect()
}

#[track_caller]
fn run(name: &str, source: &str) -> Vec<String> {
    runs(name, request(name, source, Emit::TestExecutable))
}

fn errors(compilation: &Compilation) -> Vec<&Diagnostic> {
    (compilation.diagnostics.diagnostics().iter())
        .filter(|it| it.severity == Severity::Error)
        .collect()
}

/// The messages of the errors in `source`.
fn messages(source: &str) -> Vec<String> {
    let compilation = compile(request("messages", source, Emit::Metadata));
    let errors = errors(&compilation);
    errors.iter().map(|it| it.message.clone()).collect()
}

/// `source` after its fixes, one by one.
#[track_caller]
fn fixed(source: &str) -> String {
    let mut text = source.to_string();
    for _ in 0..8 {
        let compilation = compile(request("fixed", &text, Emit::Metadata));
        let Some(error) = errors(&compilation).first().copied() else {
            return text;
        };
        let [fix] = error.suggestions.as_slice() else {
            panic!("no fix: {}", compilation.render_diagnostics());
        };
        assert_eq!(fix.applicability, Applicability::MachineApplicable);
        let mut edits = fix.edits.clone();
        edits.sort_by_key(|edit| std::cmp::Reverse(edit.span.start));
        for edit in edits {
            let range = edit.span.start as usize..edit.span.end as usize;
            text.replace_range(range, &edit.replacement);
        }
    }
    panic!("never done: {text}");
}

/// A test entity `T` that prints `value`, with `body` in it.
fn test(body: &str, value: &str) -> String {
    format!("#[test] entity T {{}} impl T {{ {body} process {{ await 1ns; print!(\"> {{}}\", {value}); }} }}")
}

/// What is declared, what uses it and the message about the use when that is
/// first. Each prints 2.
fn cases() -> Vec<(&'static str, &'static str, String, &'static str)> {
    let y = "let y: integer; let d: D = { .y = y };";
    vec![
        (
            "constant",
            "const K: integer = 2;",
            test("", "K"),
            "value `K`",
        ),
        (
            "constant_of_constant",
            "const K: integer = 1;",
            "const L: integer = K + 1; ".to_string() + &test("", "L"),
            "value `K`",
        ),
        (
            "constant_in_a_type",
            "const K: integer = 2;",
            test("let a: unsigned<K>;", "a::length"),
            "value `K`",
        ),
        (
            "constant_in_a_port",
            "const K: integer = 2;",
            "entity D { a: unsigned<K> in, y: integer out } impl D { y = a::length; } ".to_string()
                + &test(
                    "let y: integer; let a: unsigned<2>; let d: D = { .a = a, .y = y };",
                    "y",
                ),
            "value `K`",
        ),
        (
            "function",
            "fn f() -> integer { return 2; }",
            test("", "f()"),
            "function `f`",
        ),
        (
            "function_in_hardware",
            "fn f() -> integer { return 2; }",
            "entity D { y: integer out } impl D { y = f(); } ".to_string() + &test(y, "y"),
            "function `f`",
        ),
        (
            "function_of_function",
            "fn f() -> integer { return 2; }",
            "fn g() -> integer { return f(); } ".to_string() + &test("", "g()"),
            "function `f`",
        ),
        (
            "generic_function",
            "fn f<T>(x: T) -> T { return x; }",
            test("", "f(2)"),
            "function `f`",
        ),
        (
            "foreign",
            "extern \"C\" { fn abs(x: integer) -> integer; }",
            test("", "abs(-2)"),
            "function `abs`",
        ),
        (
            "own_over_the_library",
            "fn max(a: integer, b: integer) -> integer { return 2; }",
            test("", "max(5, 6)"),
            "function `max`",
        ),
        (
            "structure",
            "struct S { pub v: integer }",
            test("let s: S = { .v = 2 };", "s.v"),
            "type `S`",
        ),
        (
            "structure_field",
            "struct S { pub v: integer }",
            "struct R { pub s: S } ".to_string()
                + &test("let r: R = { .s = { .v = 2 } };", "r.s.v"),
            "type `S`",
        ),
        (
            "structure_in_a_signature",
            "struct S { pub v: integer }",
            "fn f(s: S) -> integer { return s.v; } ".to_string() + &test("", "f({ .v = 2 })"),
            "type `S`",
        ),
        (
            "enumeration",
            "enum E { A, B }",
            test("", "if E::A == E::B { 1 } else { 2 }"),
            "type `E`",
        ),
        (
            "alias",
            "type B2 = unsigned<2>;",
            test("let b: B2;", "b::length"),
            "type `B2`",
        ),
        (
            "implementation",
            "struct S { pub v: integer }",
            "impl S { pub fn g() -> integer { return v; } } ".to_string()
                + &test("let s: S = { .v = 2 };", "s.g()"),
            "type `S`",
        ),
        (
            "trait",
            "trait Two { fn two() -> integer; }",
            "struct S { pub v: integer } impl Two for S { fn two() -> integer { return v; } } "
                .to_string()
                + &test("let s: S = { .v = 2 };", "s.two()"),
            "trait `Two`",
        ),
        (
            "bound",
            "trait Two { fn two() -> integer { return 2; } } impl Two for integer {}",
            "fn f<T: Two>(x: T) -> integer { return x.two(); } ".to_string() + &test("", "f(1)"),
            "trait `Two`",
        ),
        (
            "entity",
            "entity D { y: integer out } impl D { y = 2; }",
            test(y, "y"),
            "type `D`",
        ),
        (
            "attribute_binding",
            "attr k: integer for entity = 1;",
            "entity D {} attr k for D = 2; ".to_string() + &test("", "D::k"),
            "attribute `k`",
        ),
        (
            "attribute_read",
            "attr k: integer for entity = 2;",
            "entity D {} ".to_string() + &test("", "D::k"),
            "attribute `k`",
        ),
        (
            "attribute_target",
            "entity D {}",
            "attr k: integer for entity = 1; attr k for D = 2; ".to_string() + &test("", "D::k"),
            "type `D`",
        ),
        (
            "macro",
            "macro two() { 2 }",
            test("", "two!()"),
            "macro `two`",
        ),
        (
            "macro_in_a_macro",
            "macro two() { 2 }",
            "macro one() { two!() } ".to_string() + &test("", "one!()"),
            "macro `two`",
        ),
        (
            "constant_in_a_macro",
            "const K: integer = 2;",
            "macro two() { K } ".to_string() + &test("", "two!()"),
            "value `K`",
        ),
        (
            "import",
            "use std::math::fract;",
            test("", "fract(2.0) + 2.0"),
            "name `fract`",
        ),
        (
            "glob",
            "use std::math::*;",
            test("", "fract(2.0) + 2.0"),
            "name `fract`",
        ),
        (
            "module_import",
            "use std::math;",
            test("", "math::fract(2.0) + 2.0"),
            "name `math`",
        ),
        (
            "path_through_the_module",
            "const K: integer = 2;",
            test("", "m::K"),
            "value `K`",
        ),
    ]
}

#[test]
fn an_item_is_declared_above_its_use() {
    for (name, declared, user, message) in cases() {
        let legal = format!("module m;\n{declared}\n{user}\n");
        assert_eq!(run(name, &legal), ["2"], "{name}");
        let source = format!("module m;\n{user}\n{declared}\n");
        // The bound's trait has an implementation beside it, which needs it.
        assert_eq!(messages(&source), [format!("unknown {message}")], "{name}");
        assert_eq!(run(name, &fixed(&source)), ["2"], "{name}");
    }
}

#[test]
fn the_error_shows_the_declaration() {
    let source = "module m;\nconst L: integer = K;\n// What it is.\nconst K: integer = 2; // two\n\nconst M: integer = 1;\n";
    let compilation = compile(request("shown", source, Emit::Metadata));
    let said = compilation.render_diagnostics();
    for part in [
        "E-P001",
        "m.siox:2:20",
        "declared here, below its use (at 4:7)",
    ] {
        assert!(said.contains(part), "{said}");
    }
    assert_eq!(
        fixed(source),
        "module m;\n// What it is.\nconst K: integer = 2; // two\nconst L: integer = K;\n\nconst M: integer = 1;\n"
    );
}

/// What a declaration needs moves with it.
#[test]
fn the_fix_moves_what_the_declaration_needs() {
    let source = format!(
        "module m;\nfn f() -> integer {{ return g(); }}\n{}\n\nfn g() -> integer {{ return K; }}\n\n#[inline(always)]\nfn h() -> integer {{ return 1; }}\n\nconst K: integer = h() + 1;\n",
        test("", "f()")
    );
    assert_eq!(run("needs", &fixed(&source)), ["2"]);
}

/// Each `const` and function of a plain `impl` stands above its use, in
/// whatever way that names it; those of a trait may be anywhere.
#[test]
fn members_of_an_implementation_have_an_order() {
    let wrap = |members: &str| {
        format!(
            "module m; struct S {{ pub v: integer }} impl S {{ {members} }} {}",
            test("let s: S = { .v = 2 };", "s.g()")
        )
    };
    let below = [
        (
            "self.h()",
            "fn h() -> integer { return v; }",
            "function `h`",
        ),
        (
            "Self::h()",
            "static fn h() -> integer { return 2; }",
            "function `h`",
        ),
        (
            "S::h()",
            "static fn h() -> integer { return 2; }",
            "function `h`",
        ),
        (
            "h()",
            "static fn h() -> integer { return 2; }",
            "function `h`",
        ),
    ];
    for (at, (call, member, message)) in below.into_iter().enumerate() {
        let user = format!("pub fn g() -> integer {{ return {call}; }}");
        let name = format!("member{at}");
        assert_eq!(run(&name, &wrap(&format!("{member} {user}"))), ["2"]);
        let source = wrap(&format!("{user} {member}"));
        assert_eq!(messages(&source), [format!("unknown {message}")], "{call}");
        assert_eq!(run(&name, &fixed(&source)), ["2"], "{call}");
    }
    let of_entity = |members: &str| {
        format!(
            "module m; entity D {{ y: integer out }} impl D {{ {members} }} {}",
            test("let y: integer; let d: D = { .y = y };", "y")
        )
    };
    let (constant, user) = ("const K: integer = 2;", "y = K;");
    assert_eq!(run("own", &of_entity(&format!("{constant} {user}"))), ["2"]);
    let source = of_entity(&format!("{user} {constant}"));
    assert_eq!(messages(&source), ["unknown value `K`"]);
    assert_eq!(run("own", &fixed(&source)), ["2"]);
    let of_trait = "module m; trait Two { fn a() -> integer { return self.b(); } fn b() -> integer; fn c() -> integer; }
struct S { pub v: integer } impl Two for S { fn b() -> integer { return self.c(); } fn c() -> integer { return v; } } "
        .to_string()
        + &test("let s: S = { .v = 2 };", "s.a()");
    assert_eq!(run("of_trait", &of_trait), ["2"]);
}

/// What is no use of an item below: a local, a parameter, a field, a port, a
/// type parameter or a variant of its name, the item itself, and the body of
/// an entity above whose `impl` is further down.
#[test]
fn what_is_legal_above() {
    let all = [
        (
            "local",
            "",
            "let K: integer = 2;",
            "K",
            "const K: integer = 1;",
        ),
        (
            "parameter",
            "fn f(K: integer) -> integer { return K; }",
            "",
            "f(2)",
            "const K: integer = 1;",
        ),
        (
            "field",
            "struct S { pub K: integer } impl S { pub fn g() -> integer { return K; } }",
            "let s: S = { .K = 2 };",
            "s.g()",
            "const K: integer = 1;",
        ),
        (
            "port",
            "entity D { K: integer in, y: integer out } impl D { y = K; }",
            "let y: integer; let d: D = { .K = 2, .y = y };",
            "y",
            "const K: integer = 1;",
        ),
        (
            "type_parameter",
            "fn f<K>(x: K) -> K { return x; }",
            "",
            "f(2)",
            "struct K { pub v: integer }",
        ),
        (
            "variant",
            "enum E { K, L }",
            "",
            "if E::K == E::K { 2 } else { 1 }",
            "const K: integer = 1;",
        ),
        (
            "recursion",
            "fn f(n: integer) -> integer { return if n == 0 { 2 } else { f(n - 1) }; }",
            "",
            "f(5)",
            "",
        ),
        (
            "recursive_type",
            "struct N { pub v: integer, pub n: Vec<N> }",
            "let n: N = { .v = 2, .n = Vec() };",
            "n.v",
            "",
        ),
        (
            "entity_bodies",
            "entity A { y: integer out } entity B { y: integer out } impl A { let b: B; y = b.y; }",
            "let a: A;",
            "a.y",
            "impl B { y = 2; }",
        ),
        (
            "builtin_macro",
            "",
            "",
            "2",
            "fn print(n: integer) -> integer { return n; }",
        ),
    ];
    for (name, above, body, value, below) in all {
        let source = format!("module m; {above}\n{}\n{below}", test(body, value));
        assert_eq!(run(name, &source), ["2"], "{name}");
    }
}

/// Functions that call each other: the one below is declared above.
#[test]
fn a_forward_declaration_lets_functions_call_each_other() {
    let call = test("", "even(4)");
    let program = |forward: &str| {
        format!(
            "module m;
{forward}fn even(n: integer) -> integer {{ return if n == 0 {{ 2 }} else {{ odd(n - 1) }}; }}
#[track_caller]
fn odd(n: integer) -> integer {{ return if n == 0 {{ 1 }} else {{ even(n - 1) }}; }}
{call}"
        )
    };
    let forward = "fn odd(n: integer) -> integer;\n";
    assert_eq!(run("forward", &program(forward)), ["2"]);
    assert_eq!(
        run("directive", &program(&format!("#[track_caller] {forward}"))),
        ["2"]
    );
    assert_eq!(messages(&program("")), ["unknown function `odd`"]);
    assert_eq!(fixed(&program("")), program(forward));
    let of_impl = "module m; struct S { pub v: integer }
impl S {
    pub fn even(n: integer) -> integer { return if n == 0 { v } else { self.odd(n - 1) }; }
    pub fn odd(n: integer) -> integer { return if n == 0 { 1 } else { self.even(n - 1) }; }
}
"
    .to_string()
        + &test("let s: S = { .v = 2 };", "s.even(4)");
    assert_eq!(messages(&of_impl), ["unknown function `odd`"]);
    let fixed = fixed(&of_impl);
    assert!(
        fixed.contains("pub fn odd(n: integer) -> integer;\n    pub fn even"),
        "{fixed}"
    );
    assert_eq!(run("members", &fixed), ["2"]);
}

/// One forward declaration, one body below it, and the same signature.
#[test]
fn a_forward_declaration_has_rules() {
    let body = "fn f(x: integer) -> integer { return x; }";
    let differs = |what: &str| vec![format!("the body of `f` has {what} than its declaration")];
    for (forward, body, expected) in [
        (
            "fn f(x: integer) -> integer; fn f(x: integer) -> integer;",
            body,
            vec!["`f` is declared above already".to_string()],
        ),
        (
            body,
            "fn f(x: integer) -> integer;",
            vec!["`f` is declared above already".to_string()],
        ),
        (
            "fn f(y: integer) -> integer;",
            body,
            differs("other parameter names"),
        ),
        (
            "fn f(x: natural) -> integer;",
            body,
            differs("other parameters"),
        ),
        (
            "fn f(x: integer, y: integer) -> integer;",
            body,
            differs("other parameters"),
        ),
        (
            "fn f(x: integer) -> natural;",
            body,
            differs("another result"),
        ),
        ("fn f(x: integer);", body, differs("another result")),
        (
            "pub fn f(x: integer) -> integer;",
            body,
            differs("another visibility"),
        ),
        (
            "fn f<T>(x: integer) -> integer;",
            body,
            differs("other type parameters"),
        ),
        (
            "#[inline(never)] fn f(x: integer) -> integer;",
            body,
            differs("other directives"),
        ),
        ("fn f(x: integer) -> integer;", body, vec![]),
    ] {
        let source = format!("module m; {forward} {body} {}", test("", "1"));
        assert_eq!(messages(&source), expected, "{forward} {body}");
        // The same in an `impl`.
        let source = format!(
            "module m; struct S {{ pub v: integer }} impl S {{ {forward} {body} }} {}",
            test("", "1")
        );
        assert_eq!(messages(&source), expected, "impl: {forward} {body}");
    }
    let receiver = "module m; struct S { pub v: integer } impl S { fn f() -> integer; static fn f() -> integer { return 1; } }";
    assert_eq!(messages(receiver), differs("another receiver"));
    let alone = "module m; fn f(x: integer) -> integer;";
    assert_eq!(messages(alone), ["function `f` has no body"]);
}

/// The order is that of one module. Modules that import each other see all of
/// each other.
#[test]
fn a_module_is_visible_as_a_whole() {
    let one = "module m; use other::*;
pub fn first(n: integer) -> integer { return if n == 0 { 2 } else { second(n - 1) }; }
pub const LAST: integer = 2;
"
    .to_string()
        + &test("", "first(3)");
    let other = "module other; use m::{first, LAST};
pub fn second(n: integer) -> integer { return if n == 0 { LAST } else { first(n - 1) }; }";
    let source = ModuleSource::new(
        "other",
        SourceInput::memory("other.siox", other.to_string()),
    );
    let request = request("modules", &one, Emit::TestExecutable).with_module_sources([source]);
    assert_eq!(runs("modules", request), ["2"]);
}

/// The passes add types of their own at the end of a module and take forward
/// declarations out; the source they print is in order.
#[test]
fn the_expanded_source_is_in_order() {
    let source = "module m;
struct P { pub v: integer }
fn odd(n: integer) -> integer;
fn even(n: integer) -> integer { return if n == 0 { 2 } else { odd(n - 1) }; }
fn odd(n: integer) -> integer { return if n == 0 { 1 } else { even(n - 1) }; }
enum Msg { A, B(P) }
fn route(m: Msg) -> integer { return match m { Msg::A => even(4), Msg::B(p) => p.v }; }
"
    .to_string()
        + &test("", "route(Msg::A)");
    let compilation = compile(request("expanded", &source, Emit::Expanded));
    let Some(siox::compiler::Artifact::Text(text)) = &compilation.artifact else {
        panic!("{}", compilation.render_diagnostics());
    };
    assert_eq!(run("expanded", text), ["2"]);
}

/// A method without one was accepted, and only a call of it failed.
#[test]
fn a_method_has_a_body() {
    let of_impl = "module m; struct S { pub v: integer } impl S { fn b() -> integer; }";
    let of_trait = "module m; trait Two { fn b() -> integer; } struct S { pub v: integer } impl Two for S { fn b() -> integer; }";
    for source in [of_impl, of_trait] {
        assert_eq!(messages(source), ["method `b` has no body"]);
    }
}

/// Types defined in terms of each other have no right order: no fix moves one.
#[test]
fn a_cycle_of_types_has_no_fix() {
    let source = "module m; struct A { pub b: B } struct B { pub a: A }";
    let compilation = compile(request("types", source, Emit::Metadata));
    let errors = errors(&compilation);
    assert_eq!(errors[0].message, "unknown type `B`");
    assert!(errors[0].suggestions.is_empty());
    let said = compilation.render_diagnostics();
    assert!(said.contains("`m::A` contains itself"), "{said}");
}

/// Whatever is made of a program, in every way of compiling it: only what
/// stops at the parsed text, for formatting and the like, does not check.
#[test]
fn every_way_of_compiling_has_the_rule() {
    let items = "pub const A: integer = B; pub const B: integer = 2;";
    let entity = "pub entity E { y: integer out } impl E { y = A; }";
    let whole = format!("module m; {items} {entity} {}", test("", "A"));
    let top = || Some("E".to_string());
    let said = |name: &str, request: CompileRequest| {
        let compilation = compile(request);
        assert!(!compilation.succeeded(), "{name}");
        let errors = errors(&compilation);
        let messages: Vec<_> = errors.iter().map(|it| it.message.as_str()).collect();
        assert_eq!(messages, ["unknown value `B`"], "{name}");
    };
    for emit in [
        Emit::Metadata,
        Emit::TestPlan,
        Emit::Expanded,
        Emit::Tree,
        Emit::Ir,
        Emit::Groups,
        Emit::LlvmIr,
        Emit::object(),
        Emit::TestExecutable,
        Emit::Outside { top: top() },
        Emit::Simulator { top: top() },
    ] {
        let name = format!("{emit:?}");
        said(&name, request("way", &whole, emit));
    }
    for emit in [Emit::Source, Emit::Ast, Emit::Tokens] {
        assert!(compile(request("parsed", &whole, emit)).succeeded());
    }
    let ir = |source: &str| request("way", source, Emit::Ir);
    said(
        "library",
        request("way", &whole, Emit::object()).with_library(true),
    );
    said("tests", ir(&whole).with_tests(true));
    said("debug", ir(&whole).with_debug(true));
    said("units", ir(&whole).with_separate_units(true));
    let module = format!("module dep; {items}");
    let source = ModuleSource::new("dep", SourceInput::memory("dep.siox", module));
    let importer = ir("module m; use dep::A; const C: integer = A;");
    said("module", importer.with_module_sources([source]));
}

/// A compiled library is checked when it is made. One with forward
/// declarations works for the program that uses it.
#[test]
fn a_compiled_library_has_forward_declarations() {
    let source = "module dep;
fn odd(n: integer) -> integer;
pub fn even(n: integer) -> integer { return if n == 0 { 2 } else { odd(n - 1) }; }
fn odd(n: integer) -> integer { return if n == 0 { 1 } else { even(n - 1) }; }
pub struct S<T> { pub v: T }
impl<T> S<T> {
    fn o(n: integer) -> T;
    pub fn e(n: integer) -> T { return if n == 0 { v } else { self.o(n - 1) }; }
    fn o(n: integer) -> T { return self.e(n - 1); }
}";
    let library = compile(request("dep.sioxlib", source, Emit::Metadata));
    assert!(library.succeeded(), "{}", library.render_diagnostics());
    let path = std::env::temp_dir()
        .join(format!("siox_items_in_order_{}", std::process::id()))
        .join("dep.sioxlib");
    let name = "dep".to_string();
    let user = "module m; use dep::{even, S}; ".to_string()
        + &test("let s: S<integer> = { .v = 0 };", "even(4) + s.e(4)");
    let request = request("user", &user, Emit::TestExecutable);
    let request = request.with_libraries([Extern { name, path }], []);
    assert_eq!(runs("user", request), ["2"]);
}

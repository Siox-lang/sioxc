//! User macros: declaration, the four invocation positions, forms, fragment
//! kinds, hygiene, definition-site names, imports, and the errors.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

/// A module the tests import macros from.
const DEBUG: &str = "module debug;\n\
    pub fn helper(x: integer) -> integer { return x + 100; }\n\
    pub macro bump($x: expr) { helper($x) }\n\
    macro private_one() { 1 }\n\
    pub macro via_private() { private_one!() }\n\
    pub macro plus_one($x: expr) { $x + 1 }\n";

/// Compile `main` beside `debug`; the rendered diagnostics, whether it
/// succeeded, and with `Emit::Expanded` the expanded entry module.
fn compile(name: &str, main: &str, emit: Emit) -> (String, bool, String) {
    let dir = std::env::temp_dir().join(format!("siox_macros_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("debug.siox"), DEBUG).unwrap();
    let entry = dir.join("main.siox");
    std::fs::write(&entry, main).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(SourceInput::path(&entry), emit));
    let _ = std::fs::remove_dir_all(dir);
    let text = match &compilation.artifact {
        Some(siox::compiler::Artifact::Text(text)) => text.clone(),
        _ => String::new(),
    };
    (
        compilation.render_diagnostics(),
        compilation.succeeded(),
        text,
    )
}

fn check(name: &str, main: &str) -> (String, bool) {
    let (rendered, ok, _) = compile(name, main, Emit::Metadata);
    (rendered, ok)
}

fn expanded(name: &str, main: &str) -> String {
    let (rendered, _, text) = compile(name, main, Emit::Expanded);
    assert!(!text.is_empty(), "no expansion:\n{rendered}");
    text
}

#[test]
fn every_position_expands() {
    let text = expanded(
        "positions",
        "module main;\n\
         macro twice($x: expr) { $x + $x }\n\
         macro probe($name: ident, $ty: type) { let $name: $ty; }\n\
         macro make_fn($name: ident) { fn $name() -> integer { return 42; } }\n\
         macro inc($x: ident) { $x = $x + 1; }\n\
         make_fn!(answer);\n\
         entity E { a: unsigned<8> in, y: unsigned<8> out }\n\
         impl E { probe!(mid, unsigned<8>); mid = a; y = mid; }\n\
         fn f() -> integer { let n: integer = twice!(2) * 3; inc!(n); return n; }\n",
    );
    assert!(text.contains("fn answer() -> integer"), "{text}");
    assert!(text.contains("let mid: unsigned<8>;"), "{text}");
    assert!(
        text.contains("(2 + 2) * 3"),
        "an expr argument and result keep their grouping:\n{text}"
    );
    assert!(text.contains("n = n + 1;"), "{text}");
    assert!(
        !text.contains("macro "),
        "declarations are removed:\n{text}"
    );
}

#[test]
fn every_position_type_checks() {
    let (rendered, ok) = check(
        "checks",
        "module main;\n\
         use debug::{bump, via_private};\n\
         macro twice($x: expr) { $x + $x }\n\
         macro make_fn($name: ident) { fn $name() -> integer { return twice!(21); } }\n\
         make_fn!(answer);\n\
         fn f() -> integer { return answer() + bump!(1) + via_private!(); }\n",
    );
    assert!(ok, "{rendered}");
    assert!(!rendered.contains("unused"), "{rendered}");
}

#[test]
fn an_imported_arithmetic_macro_combines_call_and_definition_spans() {
    let (rendered, ok) = check(
        "mixed_origin_expression",
        "module main; use debug::plus_one; fn f(x: integer) -> integer { return plus_one!(x); }",
    );
    assert!(ok, "{rendered}");
}

#[cfg(feature = "llvm")]
#[test]
fn imported_arithmetic_macro_runs_in_a_native_process() {
    use siox::compiler::ModuleSource;
    let binary = std::env::temp_dir().join(format!("siox_imported_macro_{}", std::process::id()));
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory("/project/app.siox", "module app; use debug::plus_one; #[test] entity Smoke {} impl Smoke { process { assert!(plus_one!(41) == 42, \"imported arithmetic macro\"); } }"),
            Emit::TestExecutable,
        ).with_module_sources([
            ModuleSource::new("debug", SourceInput::memory("/dependency/debug.siox", DEBUG)),
        ]).with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_file(binary).unwrap();
}

/// The form is chosen by argument count, then by fragment kind.
#[test]
fn forms_are_chosen_by_their_parameters() {
    let source = "module main;\n\
        macro pick($x: ident) { 1 }\n\
        macro pick($x: expr) { 2 }\n\
        macro pick($x: expr, $y: expr) { 3 }\n\
        fn f() -> integer { let a: integer = 0; return pick!(a) + pick!(a + 1) + pick!(a, a); }\n";
    let text = expanded("forms", source);
    assert!(text.contains("return 1 + 2 + 3;"), "{text}");

    let (rendered, ok) = check(
        "no_form",
        "module main;\nmacro one($x: type) { 1 }\nfn f() -> integer { return one!(1 +); }\n",
    );
    assert!(!ok);
    assert!(
        rendered.contains("no form of `one!` accepts these arguments"),
        "{rendered}"
    );
    assert!(
        rendered.contains("`one!($x: type)`"),
        "the forms are listed:\n{rendered}"
    );
}

/// A name the body declares is the macro's own; a name the caller passes is
/// the caller's.
#[test]
fn hygiene_separates_the_body_from_the_caller() {
    let text = expanded(
        "hygiene",
        "module main;\n\
         macro swap($a: ident, $b: ident) { let tmp: integer = $a; $a = $b; $b = tmp; }\n\
         fn f() -> integer { let tmp: integer = 1; let x: integer = 2; swap!(tmp, x); return tmp; }\n",
    );
    assert!(text.contains("let tmp#1: integer = tmp;"), "{text}");
    assert!(text.contains("x = tmp#1;"), "{text}");
    assert!(text.contains("return tmp;"), "{text}");
}

/// A free name in the body means what it means where the macro is declared.
#[test]
fn free_names_resolve_at_the_definition() {
    let text = expanded(
        "def_site",
        "module main;\nuse debug::bump;\n\
         fn helper(x: integer) -> integer { return x; }\n\
         fn f() -> integer { return bump!(1); }\n",
    );
    assert!(text.contains("debug::helper(1)"), "{text}");
}

#[test]
fn imported_macros_are_linted_and_checked() {
    let (rendered, ok) = check("unused", "module main;\nuse debug::bump;\n");
    assert!(ok, "{rendered}");
    assert!(rendered.contains("unused import: `bump`"), "{rendered}");

    let (rendered, ok) = check(
        "private",
        "module main;\nfn f() -> integer { return debug::private_one!(); }\nuse debug::helper;\n\
         fn g() -> integer { return helper(1); }\n",
    );
    assert!(!ok);
    assert!(
        rendered.contains("macro `private_one` is private"),
        "{rendered}"
    );

    let (rendered, ok) = check(
        "qualified",
        "module main;\nuse debug::helper;\n\
         fn f() -> integer { return debug::bump!(1) + helper(0); }\n",
    );
    assert!(ok, "a qualified path needs no import:\n{rendered}");
}

#[test]
fn unknown_macros_and_parameters_are_errors() {
    let (rendered, ok) = check("unknown", "module main;\nnothing!(1);\n");
    assert!(!ok);
    assert!(
        rendered.contains("cannot find macro `nothing!`"),
        "{rendered}"
    );

    let (rendered, ok) = check(
        "unknown_expr",
        "module main;\nfn f() -> integer { return nothing!(1); }\n",
    );
    assert!(!ok);
    assert!(
        rendered.contains("cannot find macro `nothing!`"),
        "{rendered}"
    );

    let (rendered, ok) = check(
        "bad_param",
        "module main;\nmacro m($x: expr) { $y }\nfn f() -> integer { return m!(1); }\n",
    );
    assert!(!ok);
    assert!(
        rendered.contains("`$y` is not a parameter of `m!`"),
        "{rendered}"
    );

    let (rendered, ok) = check("bad_kind", "module main;\nmacro m($x: number) { $x }\n");
    assert!(!ok);
    assert!(
        rendered.contains("`number` is not a fragment kind"),
        "{rendered}"
    );
}

#[test]
fn expansion_is_bounded_and_declares_no_macros() {
    let (rendered, ok) = check(
        "recursion",
        "module main;\nmacro forever($x: expr) { forever!($x) }\n\
         fn f() -> integer { return forever!(1); }\n",
    );
    assert!(!ok);
    assert!(
        rendered.contains("macro expansion limit exceeded"),
        "{rendered}"
    );

    let (rendered, ok) = check(
        "generated",
        "module main;\nmacro outer() { macro inner() { 1 } }\nouter!();\n",
    );
    assert!(!ok);
    assert!(rendered.contains("cannot declare a macro"), "{rendered}");
}

/// A mistake in the expanded body says which macro it came from.
#[test]
fn body_errors_name_the_macro() {
    let (rendered, ok) = check(
        "body_error",
        "module main;\nmacro broken($x: expr) { $x + }\nfn f() -> integer { return broken!(1); }\n",
    );
    assert!(!ok);
    assert!(
        rendered.contains("in an expansion of `broken!`"),
        "{rendered}"
    );
}

/// The built-in macros are untouched, and a user macro can wrap them.
#[test]
fn builtin_macros_still_work() {
    let (rendered, ok) = check(
        "builtin",
        "module main;\nmacro check($c: expr) { assert!($c, \"check\"); }\n\
         #[test]\nentity T {}\nimpl T { process { check!(1 == 1); assert!(true); print!(\"{}\", 1); } }\n",
    );
    assert!(ok, "{rendered}");
}

/// `...` takes the remaining arguments; `for macro` repeats over them,
/// `join` separates the repetitions, `$xs` forwards them, and `$xs::length`
/// counts them.
#[test]
fn repetition_unrolls_at_expansion_time() {
    let text = expanded(
        "repetition",
        "module main;\n\
         macro all($cs: expr...) { for macro $c in $cs { assert!($c); } }\n\
         macro both($cs: expr...) { for macro $c in $cs join and { $c } }\n\
         macro count($xs: tokens...) { $xs::length }\n\
         macro sum($xs: expr...) { 0 for macro $x in $xs { + $x } }\n\
         macro trace($fmt: expr, $args: expr...) { print!($fmt, $args); }\n\
         #[test]\nentity T {}\n\
         impl T { process {\n\
             all!(1 == 1, 2 == 2);\n\
             assert!(both!(true, false) or count!(a, b c, (d, e)) == 3);\n\
             assert!(sum!(1, 2) == count!());\n\
             trace!(\"{} {}\", 1, 2);\n\
         } }\n",
    );
    assert!(
        text.contains("assert!(1 == 1);\n") && text.contains("assert!(2 == 2);\n"),
        "{text}"
    );
    assert!(text.contains("true and false or 3 == 3"), "{text}");
    assert!(text.contains("0 + 1 + 2 == 0"), "{text}");
    assert!(text.contains("print!(\"{} {}\", 1, 2);"), "{text}");
}

#[test]
fn repetition_errors() {
    let (rendered, ok) = check(
        "early_variadic",
        "module main;\nmacro m($xs: expr..., $y: expr) { 1 }\n",
    );
    assert!(!ok);
    assert!(
        rendered.contains("only the last macro parameter"),
        "{rendered}"
    );

    let (rendered, ok) = check(
        "malformed_for",
        "module main;\nmacro m($xs: expr...) { for macro $x $xs { $x } }\n\
         fn f() -> integer { return m!(1); }\n",
    );
    assert!(!ok);
    assert!(
        rendered.contains("expected `for macro $x in $xs { … }`"),
        "{rendered}"
    );

    // A variadic form needs only its fixed arguments.
    let (rendered, ok) = check(
        "variadic_count",
        "module main;\nmacro m($a: expr, $xs: expr...) { $a }\n\
         fn f() -> integer { return m!(1) + m!(1, 2, 3); }\nfn g() -> integer { return m!(); }\n",
    );
    assert!(!ok);
    assert!(rendered.contains("no form of `m!`"), "{rendered}");
    assert!(
        rendered.contains("`m!($a: expr, $xs: expr...)`"),
        "{rendered}"
    );
}

/// A type error in expanded body code says which macro it came from.
#[test]
fn later_stage_errors_in_a_body_name_the_macro() {
    let (rendered, ok) = check(
        "type_error",
        "module main;\nmacro bad($x: expr) { $x + undefined_name }\n\
         fn f() -> integer { return bad!(1); }\n",
    );
    assert!(!ok);
    assert!(rendered.contains("in an expansion of `bad!`"), "{rendered}");
}

/// The built-in macros are `core` declarations over `builtin #`: importable
/// by path, shadowed by a user macro, and the primitive is `core`'s alone.
#[test]
fn builtin_macros_are_core_declarations() {
    let (rendered, ok) = check(
        "core_path",
        "module main;\n#[test]\nentity T {}\n\
         impl T { process { core::macros::assert!(true); core::macros::print!(\"x\"); } }\n",
    );
    assert!(ok, "{rendered}");

    // A user `assert` shadows core's in its module.
    let text = expanded(
        "shadow",
        "module main;\nmacro assert($c: expr) { print!(\"mine\"); }\n\
         #[test]\nentity T {}\nimpl T { process { assert!(false); } }\n",
    );
    assert!(text.contains("print!(\"mine\");"), "{text}");

    let (rendered, ok) = check(
        "reserved",
        "module main;\n#[test]\nentity T {}\nimpl T { process { builtin # assert(true); } }\n",
    );
    assert!(!ok);
    assert!(
        rendered.contains("`builtin #` is reserved to `core`'s macros"),
        "{rendered}"
    );

    let (rendered, ok) = check(
        "reserved_in_user_macro",
        "module main;\nmacro m() { builtin # print(\"x\") }\n\
         #[test]\nentity T {}\nimpl T { process { m!(); } }\n",
    );
    assert!(!ok);
    assert!(rendered.contains("`builtin #` is reserved"), "{rendered}");
}

/// `error!` fails unconditionally; `assert!()` with no condition has no form.
#[test]
fn error_and_assertion_forms() {
    let text = expanded(
        "error_macro",
        "module main;\n#[test]\nentity T {}\nimpl T { process { error!(\"bad {}\", 1); } }\n",
    );
    assert!(text.contains("assert!(false, \"bad {}\", 1);"), "{text}");

    let (rendered, ok) = check(
        "no_condition",
        "module main;\n#[test]\nentity T {}\nimpl T { process { assert!(); } }\n",
    );
    assert!(!ok);
    assert!(rendered.contains("no form of `assert!`"), "{rendered}");
}

/// A user operator (`xor`, with its precedence from an impl) reads the same
/// inside a macro argument and a macro body as anywhere else.
#[test]
fn custom_operators_work_in_arguments_and_bodies() {
    let text = expanded(
        "custom_op",
        "module main;\nmacro same($x: expr) { $x xor $x }\n\
         fn f(a: Bit, b: Bit) -> Bit { assert!((a xor b) == '1'); return same!(a xor b); }\n",
    );
    assert!(text.contains("assert!((a xor b) == '1');"), "{text}");
    // Left-associative: the printer drops the redundant left parentheses.
    assert!(text.contains("return a xor b xor (a xor b);"), "{text}");
}

#[test]
/// A generic list in call position keeps its commas: `float<32, 23>(1.5)` is
/// one macro argument, while a `<` with no such `>` is still a comparison.
fn a_generic_call_argument_keeps_its_commas() {
    let (rendered, ok) = check(
        "generic_call_argument",
        "module main;\nuse std::float::float;\n\
         #[test] entity T {}\n\
         impl T {\n  check: process {\n    let a: integer = 1;\n    let b: integer = 2;\n\
             assert!(float<32, 23>(1.5) == float<32, 23>(1.5), \"one argument\");\n\
             print!(\"{} {}\", a < b, b > a);\n  }\n}\n",
    );
    assert!(ok, "{rendered}");
}

/// A failed macro call was reported twice: its own error, then "unknown
/// function `name`" for the unexpanded call left behind.
#[test]
fn a_failed_macro_call_is_reported_once() {
    for (name, call, expected) in [
        ("no_form", "two!(1)", "no form of `two!`"),
        ("no_macro", "nope!(1)", "cannot find macro `nope!`"),
    ] {
        let (rendered, ok) = check(
            name,
            &format!(
                "module m;\nmacro two($a: expr, $b: expr) {{ $a + $b }}\n\
                 entity E {{ y: integer out }}\nimpl E {{ y = {call}; }}\n"
            ),
        );
        assert!(!ok && rendered.contains(expected), "{name}: {rendered}");
        assert!(!rendered.contains("unknown function"), "{name}: {rendered}");
    }
}

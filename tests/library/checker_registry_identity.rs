#![cfg(feature = "llvm")]
//! The checker selects methods by resolved owner identity: namesake types in
//! two modules, renamed imports and module order never cross their methods.

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use siox::diag::codes;

/// Two `providers::*::Foo` namesakes whose same-named members disagree on
/// arity, argument and result types, value and visibility.
fn write_providers(dir: &std::path::Path) {
    std::fs::create_dir_all(dir.join("providers")).unwrap();
    std::fs::write(
        dir.join("providers/left.siox"),
        "module providers::left;
         pub struct Foo { pub value: integer }
         impl Foo {
             pub fn scaled() -> integer { return self.value * 3; }
             pub static fn make(value: integer) -> Foo { return Foo { .value = value }; }
             pub fn only_left() -> integer { return 1; }
             pub fn offset(by: integer) -> integer { return self.value + by; }
             fn hidden() -> integer { return 5; }
         }",
    )
    .unwrap();
    std::fs::write(
        dir.join("providers/right.siox"),
        "module providers::right;
         pub struct Foo { pub value: real }
         impl Foo {
             pub fn scaled() -> real { return self.value * 0.5; }
             pub static fn make(value: real) -> Foo { return Foo { .value = value }; }
             pub fn offset(by: real, twice: real) -> real { return self.value + by + twice; }
             pub fn hidden() -> real { return 6.0; }
         }",
    )
    .unwrap();
}

/// The two import spellings, in either module order.
fn imports(reversed: bool) -> &'static str {
    if reversed {
        "use R = providers::right::Foo; use L = providers::left::Foo;"
    } else {
        "use L = providers::left::Foo; use R = providers::right::Foo;"
    }
}

fn compile(
    name: &str,
    reversed: bool,
    body: &str,
    emit: Emit,
) -> (Compilation, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "siox_checker_registry_{name}_{reversed}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    write_providers(&dir);
    let source = format!(
        "module registry_identity;
         {}
         #[test] entity Probe {{}}
         impl Probe {{ process {{ {body} }} }}",
        imports(reversed)
    );
    let binary = dir.join("test");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory(dir.join("input.siox"), source), emit)
            .with_output(&binary),
    );
    (compilation, dir)
}

#[test]
fn namesake_methods_resolve_their_own_owner_and_execute() {
    let body = "
        let l: L = L::make(4);
        let r: R = R::make(3.0);
        let ls: integer = l.scaled();
        let rs: real = r.scaled();
        assert!(ls == 12, \"left scaled\");
        assert!(rs == 1.5, \"right scaled\");
        assert!(l.offset(1) == 5, \"left offset\");
        assert!(r.offset(1.0, 2.0) == 6.0, \"right offset\");
        assert!(l.only_left() == 1, \"left only\");
        assert!(r.hidden() == 6.0, \"right public namesake\");
        await 1ns;";
    for reversed in [false, true] {
        let (compilation, dir) = compile("run", reversed, body, Emit::TestExecutable);
        assert!(
            compilation.succeeded(),
            "reversed={reversed}\n{}\n{:?}",
            compilation.render_diagnostics(),
            compilation.failure
        );
        let output = std::process::Command::new(dir.join("test"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "reversed={reversed}\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// Every misuse names the namesake it really reached, whatever the import
/// order, and never borrows the other module's contract.
#[test]
fn namesake_method_misuse_reports_the_selected_owner() {
    let cases: &[(&str, &str, &str)] = &[
        // Arity and argument types come from the receiver's own impl.
        (
            "let r: R = R::make(1.0); let x: real = r.offset(1.0);",
            codes::TYPE_MISMATCH,
            "`providers::right::Foo::offset` takes 2 argument(s) but 1 were given",
        ),
        (
            "let l: L = L::make(1); let x: integer = l.offset(1, 2);",
            codes::TYPE_MISMATCH,
            "`providers::left::Foo::offset` takes 1 argument(s) but 2 were given",
        ),
        (
            "let l: L = L::make(1.5);",
            codes::TYPE_MISMATCH,
            "`providers::left::Foo::make`",
        ),
        // A member only the other namesake declares does not exist here.
        (
            "let r: R = R::make(1.0); let x: integer = r.only_left();",
            codes::INVALID_METHOD_CALL,
            "`Foo` has no method `only_left`",
        ),
        // Privacy belongs to the declaring owner, not to the member name.
        (
            "let l: L = L::make(1); let x: integer = l.hidden();",
            codes::PRIVATE_MEMBER,
            "method `providers::left::Foo::hidden` is private",
        ),
        // A static function is not a method of the other namesake either.
        (
            "let r: R = R::make(1.0); let x: real = r.make(1.0);",
            codes::INVALID_METHOD_CALL,
            "associated function `providers::right::Foo::make` has no `self` receiver",
        ),
    ];
    for reversed in [false, true] {
        for (index, (body, code, message)) in cases.iter().enumerate() {
            let (compilation, dir) =
                compile(&format!("bad{index}"), reversed, body, Emit::Metadata);
            let found = compilation
                .diagnostics
                .diagnostics()
                .iter()
                .any(|d| d.code == Some(*code) && d.message.contains(message));
            assert!(
                found,
                "reversed={reversed}, `{body}`: expected {code} containing {message:?}\n{}",
                compilation.render_diagnostics()
            );
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}

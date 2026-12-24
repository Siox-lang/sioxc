//! Macro expansion identity: every expansion of a macro reuses the body's
//! byte ranges, so each generated node's span also names its expansion
//! (`Span::expansion`, an index into the expansion log). Two invocations
//! must neither share declarations, resolved names nor checked types, and a
//! diagnostic inside a body names the invocations that produced it.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn compiler() -> Compiler {
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
}

/// Build `source` as a native test executable, run it, and return its output.
#[cfg(feature = "cli")]
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_mexp_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let binary = dir.join("native");
    let compiled = compiler().compile(
        CompileRequest::new(SourceInput::path(&file), Emit::TestExecutable).with_output(&binary),
    );
    assert!(
        compiled.succeeded(),
        "{}{:?}",
        compiled.render_diagnostics(),
        compiled.failure
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{text}");
    text
}

/// A body-declared alias, a field typed by it, an operator implementation
/// and an attribute read, generated twice: each expansion's `W` and `+` are
/// its own, though their tokens share the body's spans.
#[cfg(feature = "cli")]
#[test]
fn generated_aliases_operators_and_attribute_reads_keep_their_expansion() {
    let output = run(
        "aliases",
        r#"module aliases;
macro wrapper($name: ident, $w: expr, $width: ident) {
    type W = unsigned<$w>;
    struct $name { pub v: W }
    impl Add<$name, $name> for $name {
        fn add(rhs: $name) -> $name { return $name { .v = self.v + rhs.v }; }
    }
    impl $name {
        pub fn $width() -> integer { return self.v::length; }
    }
}
wrapper!(A, 8, width_a);
wrapper!(B, 16, width_b);

#[test] entity AliasesTest {}
impl AliasesTest {
    process {
        let a: A = A { .v = 200 };
        let b: B = B { .v = 200 };
        let sa: A = a + a;
        let sb: B = b + b;
        print!("{} {} {} {}", sa.v, sb.v, a.width_a(), b.width_b());
        assert!(sa.v == 144, "A wraps at 8 bits");
        assert!(sb.v == 400, "B keeps 16 bits");
        assert!(a.width_a() == 8, "A is 8 bits wide");
        assert!(b.width_b() == 16, "B is 16 bits wide");
    }
}
"#,
    );
    assert!(output.contains("144 400 8 16"), "{output}");
}

/// A path written in the body resolves to its own expansion's declaration.
#[cfg(feature = "cli")]
#[test]
fn generated_paths_resolve_to_their_own_expansions_declaration() {
    let output = run(
        "paths",
        r#"module paths;
macro konst($name: ident, $v: expr) {
    const K: integer = $v;
    fn $name() -> integer { return K; }
}
konst!(one, 1);
konst!(two, 2);

#[test] entity PathsTest {}
impl PathsTest {
    process {
        print!("{} {}", one(), two());
        assert!(one() == 1, "one");
        assert!(two() == 2, "two");
    }
}
"#,
    );
    assert!(output.contains("1 2"), "{output}");
}

/// A trait implementation's members name the trait's members: hygiene
/// leaves them as written, so a generated operator is found.
#[cfg(feature = "cli")]
#[test]
fn a_generated_trait_implementation_keeps_its_member_names() {
    let output = run(
        "members",
        r#"module members;
macro adder($name: ident) {
    struct $name { pub v: unsigned<8> }
    impl Add<$name, $name> for $name {
        fn add(rhs: $name) -> $name { return $name { .v = self.v + rhs.v }; }
    }
}
adder!(A);

#[test] entity MembersTest {}
impl MembersTest {
    process {
        let a: A = A { .v = 200 };
        let sum: A = a + a;
        print!("{}", sum.v);
        assert!(sum.v == 144, "the generated `add` implements `+`");
    }
}
"#,
    );
    assert!(output.contains("144"), "{output}");
}

const NESTED: &str = "module demo;
macro bad($a: expr) { $a + undefined_name }
macro outer($a: expr) { bad!($a) }
fn f() -> integer { return outer!(1); }
fn g() -> integer { return outer!(2); }
";

/// An error in a nested body names each invocation that produced it,
/// innermost first, and the two expansions stay two diagnostics.
#[test]
fn a_diagnostic_in_a_nested_body_names_its_invocations() {
    let compilation = compiler().compile(CompileRequest::new(
        SourceInput::memory("demo.siox", NESTED),
        Emit::Metadata,
    ));
    assert!(!compilation.succeeded());
    let rendered = compilation.render_diagnostics();
    for call in ["4:28", "5:28"] {
        let expected = format!(
            "   = in this invocation of `bad!` (at 3:25)\n   = in this invocation of `outer!` (at {call})\n"
        );
        assert!(rendered.contains(&expected), "{rendered}");
    }

    // The labels walk the expansion log back to the handwritten call.
    let unknown: Vec<_> = compilation
        .diagnostics
        .diagnostics()
        .iter()
        .filter(|d| d.message.contains("undefined_name"))
        .collect();
    assert_eq!(unknown.len(), 2, "{rendered}");
    let log = &compilation.macro_expansions;
    let text_at = |span: siox::diag::Span| &NESTED[span.start as usize..span.end as usize];
    let mut outer_calls = Vec::new();
    for diagnostic in &unknown {
        let primary = diagnostic.primary.unwrap();
        assert_eq!(text_at(primary), "undefined_name");
        let bad = &log[primary.expansion as usize - 1];
        assert_eq!(bad.name, "demo::bad");
        let outer = &log[bad.call.expansion as usize - 1];
        assert_eq!(outer.name, "demo::outer");
        assert_eq!(outer.call.expansion, 0);
        assert_eq!(bad.parent, Some(bad.call.expansion as usize - 1));
        outer_calls.push(text_at(outer.call));
    }
    assert_eq!(outer_calls, ["outer!(1)", "outer!(2)"]);
    // Same bytes, different expansions: two distinct spans.
    assert_ne!(unknown[0].primary, unknown[1].primary);
}

//! A derived impl reads its own type's private fields, whoever compares the
//! values, as in Rust. Nothing else gains access to them.

use std::process::Command;

use siox::compiler::{CompileRequest, Compiler, Emit, ModuleSource, SourceInput};

/// Types with private fields, each derived, with a constructor for others.
const LIB: &str = "module lib;
    #[derive(Eq, Ord)] pub struct Plain { major: integer, minor: integer }
    impl Plain {
        pub static fn of(major: integer, minor: integer) -> Plain {
            return Plain { .major = major, .minor = minor };
        }
    }
    #[derive(Eq, Ord)] pub struct Pair<A, B> { first: A, second: B }
    pub fn pair(a: integer, b: unsigned<8>) -> Pair<integer, unsigned<8>> {
        return Pair<integer, unsigned<8>>::of(a, b);
    }
    impl<A, B> Pair<A, B> {
        pub static fn of(a: A, b: B) -> Pair<A, B> {
            return Pair<A, B> { .first = a, .second = b };
        }
    }
    #[derive(Eq, Ord)] pub struct Point((integer, integer));
    #[derive(Eq, Ord)] pub struct Count(integer);
    #[derive(Eq, Ord)] struct Inner { value: unsigned<4> }
    impl Inner {
        pub static fn of(value: unsigned<4>) -> Inner { return Inner { .value = value }; }
    }
    #[derive(Eq, Ord)] pub struct Outer { inner: Inner, tag: integer }
    impl Outer {
        static fn of(inner: Inner, tag: integer) -> Outer {
            return Outer { .inner = inner, .tag = tag };
        }
        pub static fn numbered(value: unsigned<4>, tag: integer) -> Outer {
            return Outer::of(Inner::of(value), tag);
        }
    }
    #[derive(Eq)] pub struct Row { cells: [unsigned<4>; 3] }
    impl Row {
        pub static fn of(last: unsigned<4>) -> Row { return Row { .cells = [1, 2, last] }; }
    }
";

#[test]
fn a_derived_comparison_reads_private_fields() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let directory =
        std::env::temp_dir().join(format!("siox_derive_private_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("lib.siox"), LIB).unwrap();
    let body = r#"
        #[derive(Eq, Ord)] struct Own { key: unsigned<8> }
        impl Own { pub static fn of(key: unsigned<8>) -> Own { return Own { .key = key }; } }
        entity Compare { a: unsigned<8> in, b: unsigned<8> in, same: Bit out, less: Bit out }
        impl Compare {
            let left: Own;
            let right: Own;
            let far: Plain;
            left = Own::of(a);
            right = Own::of(b);
            far = Plain::of(1, 1);
            same = if left == right and far == Plain::of(1, 1) { '1' } else { '0' };
            less = if left < right and far < Plain::of(1, 2) { '1' } else { '0' };
        }
        #[test] entity T {}
        impl T {
            let a: unsigned<8>;
            let b: unsigned<8>;
            let same: Bit;
            let less: Bit;
            let compare: Compare = Compare { .a = a, .b = b, .same = same, .less = less };
            process {
                assert!(Plain::of(1, 2) == Plain::of(1, 2), "plain equal");
                assert!(Plain::of(1, 2) != Plain::of(1, 3), "plain differs");
                assert!(Plain::of(1, 9) < Plain::of(2, 0), "plain major");
                assert!(Plain::of(1, 2) < Plain::of(1, 3), "plain minor");
                assert!(not (Plain::of(1, 3) <= Plain::of(1, 2)), "plain not less");
                assert!(pair(1, 2) == pair(1, 2), "generic equal");
                assert!(pair(1, 2) != pair(1, 3), "generic differs");
                assert!(pair(1, 2) < pair(1, 3), "generic less");
                assert!(Point((1, 2)) == Point((1, 2)), "tuple equal");
                assert!(Point((1, 2)) < Point((1, 3)), "tuple less");
                assert!(Count(4) == Count(4), "newtype equal");
                assert!(Count(4) < Count(5), "newtype less");
                assert!(Row::of(3) == Row::of(3), "array equal");
                assert!(Row::of(3) != Row::of(4), "array differs");
                assert!(Outer::numbered(1, 2) == Outer::numbered(1, 2), "nested equal");
                assert!(Outer::numbered(1, 2) < Outer::numbered(2, 0), "nested less");
                a = 3; b = 3;
                await 1ns;
                assert!(same == '1' and less == '0', "hardware equal");
                b = 4;
                await 1ns;
                assert!(same == '0' and less == '1', "hardware less");
            }
        }"#;
    // In the types' own module, and from another one.
    let far = "use lib::{Plain, pair, Point, Count, Row, Outer};";
    for (name, header) in [
        ("inside", LIB.replace("module lib;", "module inside;")),
        ("outside", format!("module outside;\n{far}\n")),
    ] {
        let source = directory.join(format!("{name}.siox"));
        let binary = directory.join(name);
        std::fs::write(&source, format!("{header}{body}\n")).unwrap();
        let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args([
                "--std",
                concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
                "--test",
            ])
            .arg(&source)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&build.stderr);
        assert!(build.status.success(), "{name}: {text}");
        let run = Command::new(&binary).output().unwrap();
        let text = String::from_utf8_lossy(&run.stderr);
        let out = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "{name}: {out}{text}");
    }
    let _ = std::fs::remove_dir_all(&directory);
}

/// The private-access errors of a program over a library.
fn private_errors(library: &str, program: &str) -> Vec<String> {
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory("app.siox", program), Emit::Metadata)
            .with_module_sources([ModuleSource::new(
                "lib",
                SourceInput::memory("lib.siox", library),
            )]),
    );
    compilation
        .diagnostics
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.code == Some("E-P024"))
        .map(|diagnostic| diagnostic.message.clone())
        .collect()
}

/// Neither a reader outside the type, in its module or another, nor a
/// hand-written impl for another type or from another module gains access.
#[test]
fn only_the_types_own_impls_read_its_private_fields() {
    let library = "module lib;
        #[derive(Eq, Ord)] pub struct K { key: integer }
        impl K { pub static fn of(key: integer) -> K { return K { .key = key }; } }
        pub trait Peek { fn peek(k: K) -> integer; }
        pub trait Show { fn show() -> integer; }
        #[derive(Eq)] pub struct Other { mine: integer }
        impl Show for K { fn show() -> integer { return self.key; } }\n";
    let clean = "module app; use lib::K; fn same() -> Bool { return K::of(1) == K::of(1); }";
    assert_eq!(private_errors(library, clean), [""; 0]);

    let neighbours = format!(
        "{library}
        fn read(k: K) -> integer {{ return k.key; }}
        impl Peek for Other {{ fn peek(k: K) -> integer {{ return k.key; }} }}\n"
    );
    let errors = private_errors(&neighbours, clean);
    assert_eq!(errors.len(), 2, "{errors:?}");

    let outside = "module app;
        use lib::{K, Show};
        #[derive(Eq)] struct Mine { value: integer }
        trait Look { fn look() -> integer; }
        fn read(k: K) -> integer { return k.key; }
        impl Look for K { fn look() -> integer { return self.key; } }
        impl Mine { fn peek(k: K) -> integer { return k.key; } }";
    let errors = private_errors(library, outside);
    assert_eq!(errors.len(), 3, "{errors:?}");
    assert!(
        errors
            .iter()
            .all(|message| message.contains("`lib::K.key` is private")),
        "{errors:?}"
    );
}

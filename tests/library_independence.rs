//! What a library means does not depend on the program that uses it. Each
//! case compiles one library for two programs: one that uses it alone, and
//! one that also declares, or imports from a third module, a name the library
//! uses for something else.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Project(PathBuf);

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let directory =
            std::env::temp_dir().join(format!("siox_library_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        for (path, text) in files {
            let path = directory.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Project(directory)
    }

    /// Build and run the tests of `entry`, or the compiler's diagnostics.
    fn run(&self, file: &str, entry: &str) -> Result<(), String> {
        let source = self.0.join(file);
        std::fs::write(&source, entry).unwrap();
        let binary = source.with_extension("bin");
        output(
            Command::new(env!("CARGO_BIN_EXE_sioxc"))
                .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
                .arg("--test")
                .arg(&source)
                .arg("-o")
                .arg(&binary),
        )?;
        output(&mut Command::new(Path::new(&binary)))
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn output(command: &mut Command) -> Result<(), String> {
    let out = command.output().unwrap();
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

/// The test `body` passes for a program importing `library` alone and for
/// one that also has the items `other`.
fn independent(name: &str, files: &[(&str, &str)], library: &str, other: &str, body: &str) {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let project = Project::new(name, files);
    let test = format!("#[test] entity T {{}}\nimpl T {{ {body} }}\n");
    for (consumer, items) in [("alone", ""), ("beside", other)] {
        let entry = format!("module {consumer};\nuse {library};\n{items}\n{test}");
        if let Err(message) = project.run(&format!("{consumer}.siox"), &entry) {
            panic!("the {consumer} consumer of {name}:\n{message}");
        }
    }
}

const NXOR: &str = r#"use std::ops::{BinaryOperator, UnaryOperator};
    impl BinaryOperator<"nxor", unsigned, unsigned> for unsigned {
        attr precedence = 20;
        fn apply(rhs: unsigned) -> unsigned { return not (self xor rhs); }
    }
    impl UnaryOperator<"nxor", unsigned> for unsigned {
        attr precedence = 100;
        fn apply() -> unsigned { return not self; }
    }"#;

/// The owner's ruling (2026-11-27): an operator word is reserved only where
/// it is visible, and a library does not see its user's.
#[test]
fn a_consumers_operator_word_stays_a_name_in_the_library() {
    independent(
        "operator_word",
        &[(
            "lib.siox",
            "module lib;\npub fn f(nxor: integer) -> integer { return nxor + 1; }\n",
        )],
        "lib::f",
        NXOR,
        r#"process { assert!(f(1) == 2, "f"); }"#,
    );
}

/// Nor does a macro of the library, wherever it expands.
#[test]
fn a_consumers_operator_word_stays_a_name_in_the_librarys_macros() {
    independent(
        "operator_macro",
        &[(
            "lib.siox",
            "module lib;
             pub macro set($t: expr, $o: expr) {
                 match $o {
                     Option::Some(nxor) => { $t = nxor + 1; }
                     Option::None => { $t = 0; }
                 }
             }\n",
        )],
        "lib::set",
        NXOR,
        r#"process {
               let seen: integer;
               let some: Option<integer> = Option::Some(4);
               set!(seen, some);
               assert!(seen == 5, "set");
           }"#,
    );
    let project = Project::new(
        "operator_macro_item",
        &[(
            "lib.siox",
            "module lib;
             pub macro adder($n: ident) { fn $n(nxor: integer) -> integer { return nxor + 1; } }\n",
        )],
    );
    let entry = format!(
        "module app;\nuse lib::adder;\n{NXOR}\nadder!(inc);\n#[test] entity T {{}}\n\
         impl T {{ process {{ assert!(inc(3) == 4, \"inc\"); \
         assert!((nxor unsigned<4>(3)) == unsigned<4>(12), \"prefix\"); }} }}\n"
    );
    project.run("app.siox", &entry).unwrap();
}

/// A library's macro keeps the library's operators in a program that never
/// names them, and a call's arguments keep the caller's.
#[test]
fn an_operator_works_where_it_is_imported() {
    let project = Project::new(
        "operator_import",
        &[
            ("ops.siox", &format!("module ops;\npub enum Mark {{ A }}\n{NXOR}\n")),
            (
                "facade.siox",
                "module facade;\npub use ops::Mark;\npub macro same($a: expr, $b: expr) { $a nxor $b }\n",
            ),
        ],
    );
    let body = r#"#[test] entity T {}
        impl T { process {
            let a: unsigned<4> = 3;
            let b: unsigned<4> = 5;
            // 20 is looser than `+` (80) and `xor`.
            assert!((a nxor b + 1) == (a nxor (b + 1)), "precedence");
            assert!("nxor"(a, b) == unsigned<4>(9), "by name");
            assert!((nxor a) == unsigned<4>(12), "prefix");
        } }"#;
    for (file, imports) in [
        ("direct", "use ops::Mark;"),
        ("transitive", "use facade::Mark;"),
    ] {
        let entry = format!("module {file};\n{imports}\n{body}\n");
        if let Err(message) = project.run(&format!("{file}.siox"), &entry) {
            panic!("{file}: {message}");
        }
    }
    let entry = r#"module by_macro; use facade::same;
        #[test] entity T {}
        impl T { process {
            assert!(same!(unsigned<4>(3), unsigned<4>(5)) == unsigned<4>(9), "macro");
        } }"#;
    project.run("by_macro.siox", entry).unwrap();
}

/// The word is still reserved where the operator is visible: in its own
/// module, and in one that reaches it through an import.
#[test]
fn an_operator_word_is_reserved_where_the_operator_is_visible() {
    let project = Project::new(
        "operator_reserved",
        &[
            (
                "ops.siox",
                &format!("module ops;\npub enum Mark {{ A }}\n{NXOR}\n"),
            ),
            ("facade.siox", "module facade;\npub use ops::Mark;\n"),
        ],
    );
    let name = "fn f(nxor: integer) -> integer { return 1; }\nentity E {}\nimpl E {}\n";
    for (file, items) in [
        ("own", NXOR),
        ("direct", "use ops::Mark;"),
        ("transitive", "use facade::Mark;"),
    ] {
        let entry = format!("module {file};\n{items}\n{name}");
        let message = project
            .run(&format!("{file}.siox"), &entry)
            .expect_err("the word is reserved");
        assert!(
            message.contains("`nxor` is a custom operator here"),
            "{file}: {message}"
        );
    }
}

/// A derive read an array's bound from any module's constant of the name:
/// `==` compared two of the four elements.
#[test]
fn a_derive_reads_its_own_modules_constants_and_aliases() {
    independent(
        "derive",
        &[
            (
                "lib.siox",
                "module lib;
                 const N: integer = 4;
                 #[vector] #[derive(Eq)] pub struct Nibble([Bit; N]);
                 type Key = unsigned<8>;
                 #[derive(Eq, Ord)] struct Keyed { pub key: Key }
                 pub fn differ() -> Bool {
                     let a: Nibble;
                     let b: Nibble;
                     b[3] = '1';
                     return a == b;
                 }
                 pub fn less() -> Bool { let a: Keyed = Keyed { .key = 1 }; let b: Keyed = Keyed { .key = 2 }; return a < b; }\n",
            ),
            (
                "third.siox",
                "module third;
                 const N: integer = 2;
                 pub type Key = Logic;
                 pub fn two(x: Key) -> integer { return N; }\n",
            ),
        ],
        "lib::{differ, less}",
        "use third::two;",
        r#"process { assert!(differ() == false, "differ"); assert!(less(), "less"); }"#,
    );
}

/// `show(c)` was read as another module's `show`, which writes its parameter.
#[test]
fn a_static_is_written_only_by_the_function_its_module_calls() {
    independent(
        "static",
        &[
            (
                "lib.siox",
                "module lib;
                 fn show(x: integer) -> integer { return x; }
                 pub entity Count { clk: Bit in, q: integer out }
                 impl Count { process {
                     static let c: integer = 0;
                     show(c);
                     if clk.rising() { c = c + 1; }
                     q = c;
                 } }\n",
            ),
            (
                "third.siox",
                "module third;\npub fn show(x: integer) { x = 0; }\n",
            ),
        ],
        "lib::Count",
        "use third::show;\nfn zero(x: integer) -> integer { let y: integer = x; show(y); return y; }",
        r#"let clk: Bit; let q: integer;
           let count: Count = Count { .clk = clk, .q = q };
           process { clk = '1'; await 1ns; assert!(q == 1, "q"); }"#,
    );
}

/// The check still sees a function of the module's own, or an imported one,
/// that writes its parameter (#694).
#[test]
fn a_static_written_through_an_imported_function_is_still_an_error() {
    let project = Project::new(
        "static_writer",
        &[(
            "third.siox",
            "module third;\npub fn clear(x: integer) { x = 0; }\n",
        )],
    );
    let entry = "module app;\nuse third::clear;\nentity C { clk: Bit in, q: integer out }\n\
        impl C { process { static let c: integer = 0; clear(c); \
        if clk.rising() { c = c + 1; } q = c; } }\n";
    let message = project.run("app.siox", entry).expect_err("a feedback loop");
    assert!(
        message.contains("`clear(..)` may write `c` here"),
        "{message}"
    );
}

/// `bits::resize` in a library that imports `std::bits` is std's, whatever
/// modules the program has; one that imports its own `fs` calls that (#620).
#[test]
fn a_builtin_path_follows_the_modules_own_imports() {
    independent(
        "builtin",
        &[
            (
                "lib.siox",
                "module lib;
                 use std::bits;
                 use inner::fs;
                 pub fn wide(x: unsigned<4>) -> unsigned<8> { return bits::resize(x, 8); }
                 pub fn own() -> integer { return fs::read(1); }
                 pub fn block() -> integer { use inner::rand; return rand::seed(1); }\n",
            ),
            (
                "inner/fs.siox",
                "module inner::fs;\npub fn read(x: integer) -> integer { return x + 1; }\n",
            ),
            (
                "inner/rand.siox",
                "module inner::rand;\npub fn seed(x: integer) -> integer { return x + 2; }\n",
            ),
            (
                "vendor/bits.siox",
                "module vendor::bits;\npub fn one() -> integer { return 1; }\n",
            ),
        ],
        "lib::{wide, own, block}",
        "use vendor::bits::one;",
        r#"process {
               assert!(wide(unsigned<4>(9)) == unsigned<8>(9), "wide");
               assert!(own() == 2, "own");
               assert!(block() == 3, "block");
           }"#,
    );
}

/// A sum type or a struct with a default, reached through `super::` or a
/// module's name, was looked up by its last name alone.
#[test]
fn a_type_named_through_an_import_is_the_one_imported() {
    let types = "module lib::types;
        pub struct Pt { pub x: integer }
        impl Default for Pt { static fn default() -> Pt { return Pt { .x = 7 }; } }
        pub enum Msg { None, Data(integer) }\n";
    let third = "module third;
        pub struct Pt { pub x: integer }
        pub enum Msg { None, Data(integer) }
        pub fn zero() -> integer { let p: Pt; return p.x; }\n";
    for (name, import, prefix) in [
        ("type_super", "use super::types::{Pt, Msg};", ""),
        ("type_module", "use lib::types;", "types::"),
        ("type_group", "use lib::types::{self};", "types::"),
        ("type_block", "", ""),
    ] {
        let block = if import.is_empty() {
            "use lib::types::{Pt, Msg};"
        } else {
            ""
        };
        let api = format!(
            "module lib::api;
             {import}
             pub fn f() -> integer {{
                 {block}
                 let p: {prefix}Pt;
                 let m: {prefix}Msg = {prefix}Msg::Data(3);
                 return match m {{ {prefix}Msg::Data(v) => p.x + v, {prefix}Msg::None => 0 }};
             }}\n"
        );
        independent(
            name,
            &[
                ("lib/types.siox", types),
                ("lib/api.siox", &api),
                ("third.siox", third),
            ],
            "lib::api::f",
            "use third::zero;",
            r#"process { assert!(f() == 10, "f"); }"#,
        );
    }
}

/// An instance whose type is written through a module's name kept its method
/// calls as written once another module had an entity of the name.
#[test]
fn a_method_call_follows_its_instances_module() {
    independent(
        "entity_method",
        &[
            (
                "lib/cells.siox",
                "module lib::cells;
                 pub entity Acc { clk: Bit in, q: integer out }
                 impl Acc {
                     let r: integer; let go: Bit;
                     pub fn push() { go = '1'; }
                     process { if clk.rising() { if go == '1' { r = r + 1; } } }
                     q = r;
                 }\n",
            ),
            (
                "lib/top.siox",
                "module lib::top;
                 use lib::cells;
                 pub entity Top { clk: Bit in, en: Bit in, q: integer out }
                 impl Top {
                     let a: cells::Acc = cells::Acc { .clk = clk, .q = q };
                     process { if en == '1' { a.push(); } }
                 }\n",
            ),
            (
                "third.siox",
                "module third;
                 pub entity Acc { x: integer in, y: integer out }
                 impl Acc { let z: integer; pub fn pull() { z = 1; } y = x + z; }\n",
            ),
        ],
        "lib::top::Top",
        "use third::Acc;",
        r#"let clk: Bit; let en: Bit; let q: integer;
           let top: Top = Top { .clk = clk, .en = en, .q = q };
           process {
               en = '1'; await 1ns;
               clk = '1'; await 1ns;
               assert!(q == 1, "q");
           }"#,
    );
}

/// `?` found no `Option` behind an imported alias once another module had an
/// alias of the same name.
#[test]
fn a_question_mark_reads_the_alias_its_module_imports() {
    independent(
        "question",
        &[
            (
                "types.siox",
                "module types;\npub type Out = Option<integer>;\n",
            ),
            (
                "lib.siox",
                "module lib;
                 use types::Out;
                 fn half(x: integer) -> Out { return Option::Some(x + 1); }
                 pub fn f(x: integer) -> Out {
                     let y: integer = half(x)?;
                     return Option::Some(y + 1);
                 }\n",
            ),
        ],
        "lib::f",
        "type Out = integer;\nfn g(x: Out) -> Out { return x; }",
        r#"process { assert!(f(1).unwrap_or(0) == 3, "f"); }"#,
    );
}

/// A generate's `let t: Cell` was left alone as an instance once some module
/// had an entity `Cell`, and its process then wrote nothing.
#[test]
fn a_generates_signal_is_not_another_modules_entity() {
    independent(
        "generate",
        &[
            (
                "lib.siox",
                "module lib;
                 pub struct Cell { pub v: integer }
                 pub entity G { x: integer in, q: integer out }
                 impl G {
                     let s: [integer; 2];
                     g: for k in 0..1 { let t: Cell; process { t.v = x + k; } s[k] = t.v; }
                     q = s[0] + s[1];
                 }\n",
            ),
            (
                "third.siox",
                "module third;\npub entity Cell { x: integer in, y: integer out }\nimpl Cell { y = x; }\n",
            ),
        ],
        "lib::G",
        "use third::Cell;",
        r#"let x: integer = 5; let q: integer;
           let g: G = G { .x = x, .q = q };
           process { await 1ns; assert!(q == 11, "q"); }"#,
    );
}

/// The unknown variant is reported as one, whatever functions another
/// module's enum of the name has.
#[test]
fn an_unknown_variant_is_reported_the_same_beside_another_enum() {
    let project = Project::new(
        "variant",
        &[
            (
                "lib.siox",
                "module lib;\npub enum State { Idle }\npub fn f() -> State { return State::Gone; }\n",
            ),
            (
                "third.siox",
                "module third;\npub enum State { A }\nimpl State { pub static fn Gone() -> State { return State::A; } }\n",
            ),
        ],
    );
    for (file, imports) in [("alone", ""), ("beside", "use third::State;")] {
        let entry = format!("module {file};\nuse lib::f;\n{imports}\n#[test] entity T {{}} impl T {{ process {{ f(); }} }}\n");
        let message = project
            .run(&format!("{file}.siox"), &entry)
            .expect_err("no such variant");
        assert!(
            message.contains("`Gone` is not a variant of enum `State`"),
            "{file}: {message}"
        );
    }
}

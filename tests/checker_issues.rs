//! Programs the checker passed that then failed late — in code generation,
//! or as a test binary reporting "direct Process IR lowering is incomplete" —
//! or that it diagnosed wrongly. Each is named after its GitHub issue.

use std::process::Command;

/// Compile `source` (`--emit` as given, or `--test` and run it when `run`)
/// and return everything the compiler and the binary printed.
fn compile(name: &str, source: &str, args: &[&str], run: bool) -> String {
    let dir = std::env::temp_dir().join(format!("siox_checker_issues_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let binary = dir.join(name);
    let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
    command.args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")]);
    command.args(args);
    if run {
        command.arg("--test").arg("-o").arg(&binary);
    }
    let output = command.arg(&file).output().unwrap();
    let mut text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    if run && output.status.success() {
        let ran = Command::new(&binary).output().unwrap();
        text += &String::from_utf8_lossy(&ran.stdout);
        text += &String::from_utf8_lossy(&ran.stderr);
    }
    text
}

fn metadata(name: &str, source: &str) -> String {
    compile(name, source, &["--emit", "metadata"], false)
}

#[test]
fn issue_145_an_empty_match_statement_runs() {
    let out = compile(
        "empty_match",
        "module m;\n#[test] entity T {}\nimpl T { process { let x: integer = 5; match x {} await 1ns; } }\n",
        &[],
        true,
    );
    assert!(out.contains("1 passed"), "{out}");
}

#[test]
fn issues_146_149_157_type_widths_are_checked_everywhere() {
    for (name, ty, message) in [
        ("zero", "unsigned<0>", "a type width must be at least 1"),
        (
            "huge",
            "unsigned<18446744073709551615>",
            "exceeds the compiler layout maximum",
        ),
    ] {
        let out = metadata(
            name,
            &format!("module m;\nuse std::bits::unsigned;\nentity E {{ x: {ty} in, y: {ty} out }}\nimpl E {{ y = x; }}\n"),
        );
        assert!(out.contains(message), "{ty}: {out}");
    }
    let out = metadata(
        "negative_local",
        "module m;\n#[test] entity T {}\nimpl T { process { let x: [integer; -5]; await 1ns; } }\n",
    );
    assert!(out.contains("a type width cannot be negative"), "{out}");
}

#[test]
fn issue_147_llvm_ir_rejects_unresolved_widths() {
    let out = compile(
        "generic_root",
        "module m;\nuse std::bits::unsigned;\nentity C<W: integer> { q: unsigned<W> out }\nimpl<W: integer> C<W> { q = 0; }\n",
        &["--emit", "llvm-ir"],
        false,
    );
    // A generic entity is no root (#898): nothing is elaborated for it, as
    // rustc emits no code for an uninstantiated generic.
    assert!(out.contains("ModuleID = 'design'"), "{out}");
    assert!(
        !out.contains("unresolved width") && !out.contains("ProcessValueId"),
        "{out}"
    );
}

#[test]
fn issue_151_generic_arity_is_checked() {
    for (name, use_, message) in [
        (
            "too_few",
            "G2<integer>",
            "`G2` takes 2 generic argument(s), but 1 were given",
        ),
        (
            "too_many",
            "G1<integer, integer>",
            "`G1` takes 1 generic argument(s), but 2 were given",
        ),
    ] {
        let out = metadata(
            name,
            &format!(
                "module m;\nstruct G1<A> {{ pub a: A }}\nstruct G2<A, B> {{ pub a: A, pub b: B }}\n\
                 entity E {{ x: {use_} in }}\nimpl E {{}}\n"
            ),
        );
        assert!(out.contains(message), "{use_}: {out}");
    }
}

#[test]
fn issue_152_trait_impls_match_the_trait() {
    let out = metadata(
        "trait_impl",
        "module m;\ntrait Tr { fn f(x: integer) -> integer; fn g() -> integer; }\n\
         struct S { pub v: integer }\n\
         impl Tr for S { fn f() -> integer { return 0; } fn h() -> integer { return 1; } }\n",
    );
    assert!(
        out.contains("`Tr::f` takes 1 parameter(s), but this impl's takes 0"),
        "{out}"
    );
    assert!(out.contains("`h` is not a method of trait `Tr`"), "{out}");
    assert!(
        out.contains("missing `g`, which trait `Tr` requires"),
        "{out}"
    );
}

#[test]
fn issue_153_a_match_expression_must_be_exhaustive() {
    let enum_match = "module m;\nenum E { A, B, C }\n";
    let out = metadata(
        "expression",
        &format!("{enum_match}fn f(x: E) -> integer {{ return match x {{ E::A => 10, E::B => 20 }}; }}\n"),
    );
    assert!(
        out.contains("error[E-P039]") && out.contains("missing `C`"),
        "{out}"
    );
    // A statement may take no arm: it stays the W-P007 lint.
    let out = metadata(
        "statement",
        &format!(
            "{enum_match}entity X {{ e: E in, y: integer out }}\n\
             impl X {{ p: process {{ y = 0; match e {{ E::A => {{ y = 1; }} }} }} }}\n"
        ),
    );
    assert!(
        out.contains("warning[W-P007]") && !out.contains("E-P039"),
        "{out}"
    );
}

#[test]
fn issue_154_a_conflict_names_a_kernel_type() {
    let out = compile(
        "conflict",
        "module m;\nentity D { a: integer in, y: integer out }\nimpl D { y = a; }\n\
         #[test] entity T {}\nimpl T { let a: integer = 1; let b: integer = 0; let y: integer;\n\
         let x: D = { .a = a, .y = y }; let z: D = { .a = b, .y = y }; }\n",
        &[],
        true,
    );
    assert!(out.contains("`integer` needs an `impl Resolve`"), "{out}");
}

#[test]
fn issue_156_constant_cycles_are_reported() {
    for (name, constants) in [
        (
            "mutual",
            "const A: integer = B + 1;\nconst B: integer = A + 1;\n",
        ),
        ("self", "const A: integer = A + 1;\n"),
    ] {
        let out = metadata(
            name,
            &format!("module m;\n{constants}entity E {{ v: integer out }}\nimpl E {{ v = A; }}\n"),
        );
        assert!(
            out.contains("constant `A` is defined in terms of itself"),
            "{name}: {out}"
        );
        assert!(!out.contains("no value named"), "{name}: {out}");
    }
}

#[test]
fn issue_161_an_unrolled_accumulator_is_not_a_dead_assignment() {
    let out = compile(
        "accumulator",
        "module m;\nentity E { v: integer out }\n\
         impl E { process { let sum: integer = 0; for i in 0..3 { sum = sum + i; } v = sum; } }\n",
        &["-D", "warnings", "--emit", "metadata"],
        false,
    );
    assert!(out.contains("check ok") && !out.contains("W-P014"), "{out}");
}

#[test]
fn issue_165_ranged_testbench_storage_and_locals_are_checked() {
    for (name, body, message) in [
        (
            "storage",
            "let s: integer<0..5> = 0;\nprocess { let y: integer = 100; s = y; await 1ns; }",
            "`s` left its range 0..5 (it was 100)",
        ),
        (
            "local",
            "process { let r: integer<-3..3> = -3; r = r - 1; await 1ns; }",
            "`r` left its range -3..3 (it was -4)",
        ),
    ] {
        let out = compile(
            name,
            &format!("module m;\n#[test] entity T {{}}\nimpl T {{\n{body}\n}}\n"),
            &[],
            true,
        );
        assert!(
            out.contains(message) && out.contains("1 failed"),
            "{name}: {out}"
        );
    }
    let out = compile(
        "in_range",
        "module m;\n#[test] entity T {}\nimpl T { process { let r: integer<0..9> = 5; r = r + 4; await 1ns; } }\n",
        &[],
        true,
    );
    assert!(out.contains("1 passed"), "{out}");
}

/// A negative discriminant is one like any other (owner, 2026-12-17): the enum
/// is stored by its count of variants. Beside one past `i64::MAX` it has no
/// 64-bit number.
#[test]
fn issue_166_a_negative_discriminant_is_its_number() {
    let out = compile(
        "negative_discriminant",
        "module m;\nenum K { A = -5, B = 5, C }\n\
         entity E { k: K in, n: integer out }\nimpl E { n = integer(k); }\n\
         #[test] entity T {}\nimpl T {\nlet k: K; let n: integer; let e: E = { .k = k, .n = n };\n\
         process { await 1ns; assert!(n == -5, \"low\"); k = K::C; await 1ns; assert!(n == 6, \"high\");\n\
         k = K::A; await 1ns; assert!(n < 0 and integer(k) == -5, \"back\"); }\n}\n",
        &[],
        true,
    );
    assert!(out.contains("1 passed"), "{out}");
    let out = metadata(
        "wide_discriminants",
        "module m;\nenum K { A = -1, B = 0xFFFF_FFFF_FFFF_FFFF }\nentity E { k: K out }\nimpl E { k = K::A; }\n",
    );
    assert!(
        out.contains("`K` has discriminants from -1 (`A`) to 18446744073709551615 (`B`)"),
        "{out}"
    );
}

#[test]
fn issue_167_resolve_on_a_struct_with_fields_is_rejected() {
    let out = metadata(
        "struct_resolve",
        "module m;\nstruct Packet { pub x: integer }\n\
         impl Resolve for Packet { fn resolve(rhs: Packet) -> Packet { return { .x = self.x + rhs.x }; } }\n",
    );
    assert!(
        out.contains("`Resolve` cannot be implemented for `Packet`, a struct with fields"),
        "{out}"
    );
}

#[test]
fn issue_902_std_lints_json_cli_errors_and_runtime_import_help() {
    // std's own warnings are not the user's: `-D warnings` still builds.
    let out = compile(
        "deny_std_sync",
        "module deny_std_sync;\nuse std::sync::Sync2;\n#[test] entity Tb {}\n\
         impl Tb {\n  let clk: Bit = '0';\n  let d: Bit = '0';\n  let q: Bit;\n\
           let u: Sync2 = Sync2 { .clk = clk, .d = d, .q = q };\n\
           process { await 1ns; assert!(q == '0'); }\n}\n",
        &["-D", "warnings"],
        true,
    );
    assert!(!out.contains("W-P015") && out.contains("1 passed"), "{out}");
    // Every CLI error is JSON under `--error-format json`.
    for args in [
        vec!["--error-format", "json", "--print", "file-names"],
        vec![
            "--error-format",
            "json",
            "--module-cfg",
            "nosuch=foo",
            "x.siox",
        ],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(&args)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?}");
        assert!(
            stderr
                .lines()
                .all(|line| line.starts_with("{\"$message_type\":\"diagnostic\"")),
            "{args:?}: {stderr}"
        );
    }
    // Only real runtime functions are offered.
    let out = metadata(
        "fs_import",
        "module fs_import;\nuse std::fs::read_to_string;\n",
    );
    assert!(
        !out.contains("call `read_to_string(..)` directly")
            && out.contains("`read(..)`, `exists(..)`"),
        "{out}"
    );
    let out = metadata(
        "fs_read_import",
        "module fs_read_import;\nuse std::fs::read;\n",
    );
    assert!(out.contains("call `read(..)` directly"), "{out}");
}

#[test]
fn issues_870_891_string_results_compare_with_literals() {
    // `format!`, `to_string()` and generic methods returning `String`
    // compared with a literal by text, not by handle bits.
    let out = compile(
        "string_equality",
        r#"module string_equality;
use std::collections::{VecDeque, BTreeMap};
#[test] entity Fmt {}
impl Fmt { process {
    assert!(format!("{}", 42) == "42", "fmt");
    assert!((42).to_string() == "42", "to_string");
    assert!(format!("{}", 42) != "43", "ne");
} }
#[test] entity Unwrap {}
impl Unwrap { process {
    let s2: String = format!("hel{}", "lo");
    let o: Option<String> = Some(s2);
    assert!(o.unwrap() == "hello", "unwrap");
} }
#[test] entity UnwrapOr {}
impl UnwrapOr { process {
    let n: Option<String> = None;
    let got: String = n.unwrap_or("fallback");
    assert!(got == "fallback", "unwrap_or");
} }
#[test] entity Deque {}
impl Deque { process {
    let dq: VecDeque<String> = VecDeque::default();
    dq.push_back("a");
    assert!(dq.pop_front().unwrap() == "a", "deque");
} }
#[test] entity Map {}
impl Map { process {
    let m: BTreeMap<String, String> = BTreeMap::default();
    m.insert("k1", "hello");
    assert!(m.get("k1").unwrap() == "hello", "map");
} }
"#,
        &[],
        true,
    );
    assert!(out.contains("5 passed"), "{out}");
}

#[test]
fn issue_890_a_vec_literal_in_a_generic_constructor_is_a_runtime_vec() {
    let out = compile(
        "some_vec",
        "module some_vec;\n#[test] entity T {}\nimpl T { process {\n\
         let ov: Option<Vec<integer>> = Some(Vec<integer>([7, 8]));\n\
         assert!(ov.unwrap().len() == 2, \"len\");\n\
         assert!(ov.unwrap()[1] == 8, \"elem\");\n\
         let r: Result<Vec<integer>, integer> = Ok(Vec<integer>([1, 2, 3]));\n\
         assert!(r.unwrap().len() == 3, \"ok\");\n} }\n",
        &[],
        true,
    );
    assert!(out.contains("1 passed"), "{out}");
}

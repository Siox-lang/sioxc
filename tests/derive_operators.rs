//! A newtype has the operators it defines or derives, and none of its base's
//! (owner ruling 2026-12-25): `a / b` on a `struct Celsius(signed<8>);`
//! divided the raw words, 126 for -7 / 2.

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn directory(name: &str) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "siox_derive_operators_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&directory);
    directory
}

fn compile(name: &str, source: &str) -> Compilation {
    let directory = directory(name);
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(directory.join("app.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(directory.join("app")),
    )
}

/// What the program prints, on both streams.
fn run(name: &str, source: &str) -> String {
    let compilation = compile(name, source);
    let shown = compilation.render_diagnostics();
    assert!(compilation.succeeded(), "{shown}");
    let output = Command::new(directory(name).join("app")).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// The diagnostics of a program that must not compile.
fn refused(name: &str, source: &str) -> String {
    let compilation = compile(name, source);
    assert!(!compilation.succeeded(), "compiled:\n{source}");
    compilation.render_diagnostics()
}

/// `(expression, value)` lines, printed by a test process over `locals`.
fn values(name: &str, declarations: &str, locals: &str, lines: &[(&str, &str)]) {
    let prints: String = (lines.iter().enumerate())
        .map(|(at, (value, _))| format!("print!(\"<{at}:{{}}>\\n\", {value});\n"))
        .collect();
    let out = run(
        name,
        &format!(
            "module app;\nuse std::bits::*;\nuse std::fixed::*;\nuse std::logic::*;\n{declarations}\n\
             #[test] entity T {{}}\nimpl T {{ process {{ {locals}\n{prints} }} }}\n"
        ),
    );
    for (at, (value, expected)) in lines.iter().enumerate() {
        let line = format!("<{at}:{expected}>");
        assert!(out.contains(&line), "{value} is not {expected}:\n{out}");
    }
}

const ALL: &str = "#[derive(Add, Sub, Mul, Div, Rem, Neg, Not, And, Or, Xor, Shl, Shr, Eq, Ord)]\n\
                   struct S(signed<8>);";

#[test]
fn every_operator_is_the_bases() {
    values(
        "every",
        &format!("{ALL}\nconst LOW: S = S(-9); const HIGH: S = S(-8);\nfn inside(s: S) -> Bool {{ match s {{ -9..3 => {{ return true; }} _ => {{ return false; }} }} }}"),
        "let a: S = S(-7); let b: S = S(2); let k: integer = 2;",
        &[
            ("signed<8>(a + b)", "-5"),
            ("signed<8>(a - b)", "-9"),
            ("signed<8>(a * b)", "-14"),
            ("signed<8>(a / b)", "-3"),
            ("signed<8>(a % b)", "-1"),
            ("signed<8>(-a)", "7"),
            ("signed<8>(not a)", "6"),
            ("signed<8>(a and b)", "0"),
            ("signed<8>(a or b)", "-5"),
            ("signed<8>(a xor b)", "-5"),
            ("signed<8>(a << 1)", "-14"),
            ("signed<8>(a >> 1)", "-4"),
            ("signed<8>(a >> k)", "-2"),
            ("a < b", "true"),
            ("a >= b", "false"),
            ("a == b", "false"),
            // A literal is an `S` where `let s: S = 1;` makes one of it.
            ("signed<8>(a + 1)", "-6"),
            ("signed<8>(1 + a)", "-6"),
            ("a < 0", "true"),
            ("a == -7", "true"),
            ("signed<8>(a + -1)", "-8"),
            ("signed<8>(-1 - a)", "6"),
            // So is one in a pattern, and a range is ordered as `a` is.
            ("match a { -7 => 1, _ => 0 }", "1"),
            ("match a { -9..3 => 1, _ => 0 }", "1"),
            ("match a { LOW..HIGH => 1, _ => 0 }", "0"),
            ("inside(a)", "true"),
        ],
    );
}

#[test]
fn every_kind_of_base_derives() {
    values(
        "bases",
        &format!(
            "{ALL}\n\
             #[derive(Add, Sub, Mul, Div, Rem, Neg, Shl, Eq, Ord)] struct I(integer);\n\
             #[derive(Add, Mul, Div, Neg, Eq, Ord)] struct R(real);\n\
             #[derive(Add, Div, Shr, Eq, Ord)] struct SS(S);\n\
             #[derive(Add, Div, Neg, Xor, Shr, Eq, Ord)] struct G<W: integer>(signed<W>);\n\
             #[derive(Mul, Div, Eq, Ord)] struct GX<W: integer, F: integer>(sfixed<W, F>);\n\
             #[derive(And, Xor, Not)] struct Mask([Bit; 4]);\n\
             impl Mask {{ pub fn at(i: integer) -> Bit {{ return self.0[i]; }} }}\n\
             #[derive(And, Xor, Not, Eq)] struct L(Logic); #[derive(Xor)] struct Four<T>([T; 4]); #[derive(And, Xor, Eq)] struct Bits<N: integer>([Bit; N]);\n\
             const C: S = S(-6) / S(2);\n\
             fn twice<T: Add<T, T>>(a: T) -> T {{ return a + a; }}"
        ),
        "let i: I = I(-7); let r: R = R(1.5); let s: SS = SS(S(-7));\n\
         let g: G<8> = G<8>(-7); let f: GX<8, 4> = GX<8, 4>(1.5);\n\
         let m: Mask = Mask(['0', '1', '0', '1']); let n: Mask = Mask(['0', '0', '1', '1']);\n\
         let x: Mask = m xor n; let y: Mask = not m; let one: Logic = '1'; let l: L = L(one);\n\
         let four: Four<Bit> = Four<Bit>(['0', '1', '0', '1']); let none: Four<Bit> = four xor four; let bits: Bits<2> = Bits<2>(['1', '0']); let ones: Bits<2> = Bits<2>(['1', '1']); let c: S = S(100); c += S(5); c /= S(4);",
        &[
            ("integer(i / I(2))", "-3"),
            ("integer(i % I(4))", "-3"),
            ("integer(-i << 1)", "14"),
            ("i < I(0)", "true"),
            ("real(r / R(2.0))", "0.75"),
            ("real(-r)", "-1.5"),
            ("signed<8>(S(s / SS(S(2))))", "-3"),
            ("signed<8>(S(s >> 1))", "-4"),
            ("s < SS(S(0))", "true"),
            ("signed<8>(g / G<8>(2))", "-3"),
            ("signed<8>(-g)", "7"),
            ("signed<8>(g xor g)", "0"),
            ("signed<8>(G<8>(-9) / G<8>(2))", "-4"),
            ("signed<8>(g / G<8>(-2) / G<8>(-1))", "-3"),
            ("G<8>(-9) < g", "true"),
            ("sfixed<8, 4>(f * f / GX<8, 4>(-0.5))", "-4.5"),
            ("signed<8>(g >> 1)", "-4"),
            ("g < G<8>(0)", "true"),
            ("sfixed<8, 4>(f * f)", "2.25"),
            ("sfixed<8, 4>(f / GX<8, 4>(0.5))", "3"),
            ("x.at(0)", "'0'"),
            ("x.at(1)", "'1'"),
            ("x.at(3)", "'0'"),
            ("y.at(0)", "'1'"),
            ("(l xor l) == L(one)", "false"),
            ("(bits xor ones) == Bits<2>(['0', '1'])", "true"),
            ("(bits and ones) == bits", "true"),
            ("signed<8>(C)", "-3"),
            ("signed<8>(twice(S(4)))", "8"),
            ("signed<8>(c)", "26"),
        ],
    );
}

#[test]
fn hardware_derives_too() {
    let out = run(
        "hardware",
        &format!(
            "module app;\nuse std::bits::*;\n{ALL}\n\
             entity E {{ a: S in, b: S in, q: S out, n: S out, h: S out, x: S out, lt: Bool out }}\n\
             impl E {{ q = a / b; n = -a; h = a >> 1; x = a xor b; lt = a < b; }}\n\
             #[test] entity T {{}}\n\
             impl T {{\n\
                 let a: S = S(-7); let b: S = S(2); let q: S; let n: S; let h: S; let x: S; let lt: Bool;\n\
                 let e: E = {{ .a = a, .b = b, .q = q, .n = n, .h = h, .x = x, .lt = lt }};\n\
                 process {{ await 1ns; print!(\"<{{}} {{}} {{}} {{}} {{}}>\", signed<8>(q), signed<8>(n), signed<8>(h), signed<8>(x), lt); }}\n\
             }}\n"
        ),
    );
    assert!(out.contains("<-3 7 -4 -5 true>"), "{out}");
}

/// The derived `Div` is the user's call away: the message is at the user's
/// line, not in the written impl.
#[test]
fn a_division_by_zero_stops_at_the_division() {
    let out = run(
        "zero",
        "module app;\nuse std::bits::*;\n#[derive(Div)] struct S(signed<8>);\n\
         #[test] entity T {}\nimpl T { process {\n\
         let z: S = S(0);\n\
         let q: S = S(5) / z;\n\
         } }\n",
    );
    assert!(out.contains("division by zero"), "{out}");
    assert!(out.contains("app.siox:7:"), "{out}");
}

const PLAIN: &str = "struct S(signed<8>); struct I(integer); struct AR([Bit; 2]); struct G<W: integer>(signed<W>);\n\
                     #[derive(Add)] struct A(unsigned<8>);\n";

fn refused_statement(name: &str, statement: &str) -> String {
    refused(
        name,
        &format!(
            "module app;\nuse std::bits::*;\n{PLAIN}#[test] entity T {{}}\nimpl T {{ process {{\n\
             let a: S = S(-3); let b: S = S(2); let i: I = I(1); let q: A = A(1); let n: integer = 3;\n\
             let r: AR = AR(['0', '1']);\n{statement}\n}} }}\n"
        ),
    )
}

#[test]
fn a_newtype_has_no_operator_of_its_base() {
    for (at, (statement, message, derive)) in [
        ("let q: S = a + b;", "no `+` for `S`", "Add"),
        ("let q: S = a - b;", "no `-` for `S`", "Sub"),
        ("let q: S = a * b;", "no `*` for `S`", "Mul"),
        ("let q: S = a / b;", "no `/` for `S`", "Div"),
        ("let q: S = a % b;", "no `%` for `S`", "Rem"),
        ("let q: S = a and b;", "no `and` for `S`", "And"),
        ("let q: S = a or b;", "no `or` for `S`", "Or"),
        ("let q: S = a xor b;", "no `xor` for `S`", "Xor"),
        ("let q: S = a << 1;", "no `<<` for `S`", "Shl"),
        ("let q: S = a >> 1;", "no `>>` for `S`", "Shr"),
        ("let q: S = -a;", "no `-` for `S`", "Neg"),
        ("let q: S = not a;", "no `not` for `S`", "Not"),
        ("let q: Bool = a == b;", "no `==` for `S`", "Eq"),
        ("let q: Bool = a != -3;", "no `!=` for `S`", "Eq"),
        ("let q: Bool = a < b;", "no `<` for `S`", "Ord"),
        ("let q: Bool = 0 >= a;", "no `>=` for `S`", "Ord"),
        ("a += b;", "no `+` for `S`", "Add"),
        ("let q: S = 1 + a;", "no `+` for `S`", "Add"),
        ("assert_eq!(a, b);", "no `==` for `S`", "Eq"),
        ("let q: I = i / i;", "no `/` for `I`", "Div"),
        ("let q: Bool = i < i;", "no `<` for `I`", "Ord"),
        ("let q: AR = r and r;", "no `and` for `AR`", "And"),
        ("match a { -3 => {} _ => {} }", "no `==` for `S`", "Eq"),
        ("match a { -5..0 => {} _ => {} }", "no `<` for `S`", "Ord"),
        ("let q: S = S(1) + S(2);", "no `+` for `S`", "Add"),
        ("let q: G<8> = G<8>(1) + G<8>(2);", "no `+` for `G`", "Add"),
        (
            "let l: [S; 1] = [a]; let q: Bool = l == l;",
            "no `==` for `S`",
            "Eq",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let out = refused_statement(&format!("none{at}"), statement);
        assert!(out.contains(message), "{statement}:\n{out}");
        assert!(
            out.contains(&format!("`#[derive({derive})]`")),
            "{statement}:\n{out}"
        );
        assert!(out.contains("write `type "), "{statement}:\n{out}");
    }
}

/// A derived `+` takes an `A`: an `integer` value is none, as it is in no
/// other place, and the custom operators have no derive.
#[test]
fn a_derived_operator_takes_the_newtype() {
    for (at, (statement, message)) in [
        (
            "let s: A = q + n;",
            "no `+` operator for `A` with a right operand of type `integer`",
        ),
        ("let s: A = q + unsigned<8>(1);", "no `+` operator for `A`"),
        ("let s: S = a nand b;", "no `nand` for `S`"),
        ("let s: Bool = (a, b) == (a, b);", "has no `==`"),
    ]
    .into_iter()
    .enumerate()
    {
        let out = refused_statement(&format!("operand{at}"), statement);
        assert!(out.contains(message), "{statement}:\n{out}");
    }
}

/// Everywhere an operator is checked: hardware, constants, generic bodies.
#[test]
fn no_place_reads_the_word() {
    for (at, (item, symbol)) in [
        ("entity E { a: S in, y: S out } impl E { y = a / a; }", "/"),
        ("const K: S = S(4) / S(2);", "/"),
        ("const K: Bool = S(1) < S(2);", "<"),
        ("#[derive(Eq)] struct H { pub s: S }", "=="),
    ]
    .into_iter()
    .enumerate()
    {
        let out = refused(
            &format!("place{at}"),
            &format!(
                "module app;\nuse std::bits::*;\n{PLAIN}{item}\n#[test] entity T {{}}\nimpl T {{ process {{ }} }}\n"
            ),
        );
        assert!(
            out.contains(&format!("no `{symbol}` for `S`")),
            "{item}:\n{out}"
        );
    }
}

#[test]
fn a_derive_needs_a_newtype_whose_base_has_the_operator() {
    for (at, (declaration, message)) in [
        (
            "#[derive(Add)] struct P { pub a: integer, pub b: integer }",
            "cannot derive `Add` for `P`",
        ),
        (
            "#[derive(Neg)] struct P((integer, integer));",
            "cannot derive `Neg` for `P`",
        ),
        (
            "#[derive(Add)] #[vector] struct P([Bit]);",
            "cannot derive `Add` for `P`",
        ),
        ("#[derive(Nand)] struct P(Bit);", "cannot derive `Nand`"),
        (
            "#[derive(Add)] struct P(Bool);",
            "`#[derive(Add)]` writes for `P`",
        ),
        (
            "#[derive(And)] struct P(integer);",
            "`#[derive(And)]` writes for `P`",
        ),
        (
            "struct S(signed<8>); #[derive(Div)] struct P(S);",
            "`#[derive(Div)]` writes for `P`",
        ),
        ("#[derive(Add)] enum P { A, B }", "applies to a struct"),
    ]
    .into_iter()
    .enumerate()
    {
        let out = refused(
            &format!("derive{at}"),
            &format!("module app;\nuse std::bits::*;\n{declaration}\n#[test] entity T {{}}\nimpl T {{ process {{ }} }}\n"),
        );
        assert!(out.contains(message), "{declaration}:\n{out}");
    }
}

/// An alias is its base, and an enum has its own `==`.
#[test]
fn aliases_and_enums_keep_theirs() {
    values(
        "kept",
        "type Celsius = signed<8>; enum Mode { Idle, Run }",
        "let a: Celsius = -7; let b: Celsius = 2; let m: Mode = Mode::Run;",
        &[
            ("a / b", "-3"),
            ("a < b", "true"),
            ("m == Mode::Run", "true"),
            ("m != Mode::Run", "false"),
        ],
    );
}

/// `G<W>(x)` in a generic body builds a `G` of the body's `W`: no native
/// lowering, so a generic newtype's operator could not be written at all.
#[test]
fn a_generic_body_builds_a_generic_newtype() {
    values(
        "generic",
        "struct G<W: integer>(signed<W>); struct GX<W: integer, F: integer>(sfixed<W, F>);\n\
         fn make<W: integer>(v: signed<W>) -> G<W> { return G<W>(v); }\n\
         impl<W: integer, F: integer> GX<W, F> { pub fn double() -> GX<W, F> { return GX<W, F>(sfixed<W, F>(self) + sfixed<W, F>(self)); } }",
        "let v: signed<8> = -7; let x: GX<8, 4> = GX<8, 4>(1.25);",
        &[("signed<8>(make(v))", "-7"), ("sfixed<8, 4>(x.double())", "2.5")],
    );
}

/// The suggested derive is an edit that compiles.
#[test]
fn the_suggested_derive_compiles() {
    let program = |declaration: &str| {
        format!(
            "module app;\nuse std::bits::*;\n{declaration}\n#[test] entity T {{}}\n\
             impl T {{ process {{ let a: S = S(-7); assert!(signed<8>(a / a) == 1); }} }}\n"
        )
    };
    for (at, declaration) in [
        "pub struct S(signed<8>);",
        "#[derive(Eq)]\nstruct S(signed<8>);",
    ]
    .into_iter()
    .enumerate()
    {
        let mut source = program(declaration);
        let compilation = compile(&format!("edit{at}"), &source);
        let edit = (compilation.diagnostics().iter())
            .flat_map(|diagnostic| &diagnostic.suggestions)
            .flat_map(|suggestion| &suggestion.edits)
            .next()
            .expect("an edit");
        source.replace_range(
            edit.span.start as usize..edit.span.end as usize,
            &edit.replacement,
        );
        run(&format!("edited{at}"), &source);
    }
}

/// A program uses a compiled library's derived impls, and a division by zero in
/// one is at the program's line.
#[test]
fn a_librarys_derived_operators_reach_its_users() {
    let directory = directory("library");
    std::fs::create_dir_all(directory.join("deps")).unwrap();
    std::fs::write(
        directory.join("base.siox"),
        "module base;\nuse std::bits::*;\n#[derive(Add, Div, Xor, Shr, Eq, Ord)] pub struct S(signed<8>);\n\
         #[derive(Div)] pub struct G<W: integer>(signed<W>);\npub struct Bare(signed<8>);\n",
    )
    .unwrap();
    let app = |body: &str| {
        format!(
            "module app;\nuse std::bits::*;\nuse base::{{S, G, Bare}};\n#[test] entity T {{}}\n\
             impl T {{ process {{ let a: S = S(-7); let b: S = S(2); let z: S = S(0);\n{body}\n}} }}\n"
        )
    };
    let sioxc = |arguments: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(arguments)
            .current_dir(&directory)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        (output.status.success(), text)
    };
    let (done, text) = sioxc(&["base.siox", "--emit", "metadata", "-o", "deps/base.smeta"]);
    assert!(done, "{text}");
    std::fs::remove_file(directory.join("base.siox")).unwrap();
    let build = |body: &str| {
        std::fs::write(directory.join("app.siox"), app(body)).unwrap();
        sioxc(&[
            "app.siox",
            "--test",
            "-o",
            "app",
            "--extern",
            "base=deps/base.smeta",
        ])
    };
    let run = || {
        let output = Command::new(directory.join("app")).output().unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr)
    };
    let (done, text) = build(
        "print!(\"<{} {} {} {} {}>\\n\", signed<8>(a / b), signed<8>(a xor b), signed<8>(a >> 1), a < b, signed<8>(G<8>(-9) / G<8>(2)));\n\
         let q: S = a / z;",
    );
    assert!(done, "{text}");
    let out = run();
    assert!(out.contains("<-3 -5 -4 true -4>"), "{out}");
    assert!(
        out.contains("division by zero") && out.contains("app.siox:7:"),
        "{out}"
    );
    let (done, text) = build("let q: Bare = Bare(1) + Bare(2);");
    assert!(!done && text.contains("no `+` for `Bare`"), "{text}");
}

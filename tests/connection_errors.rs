//! A connection of a number to a port of another kernel type is one mistake
//! and one error, at the connection, which says how to convert. Elaboration
//! and lowering both reported it, and lowering once for each element.
#![cfg(feature = "cli")]

use std::process::Command;

#[test]
fn one_mistake_is_one_error() {
    for (name, port, own, helps) in [
        ("real", "integer", "real", true),
        ("natural", "natural", "integer", true),
        ("array", "[integer; 3]", "[natural; 3]", false),
        ("rows", "[[real; 2]; 2]", "[[integer; 2]; 2]", false),
        ("field", "F<integer>", "F<natural>", true),
        ("fields", "[F<integer>; 2]", "[F<natural>; 2]", false),
        ("tuple", "(integer, real)", "(real, real)", false),
        ("format", "ufixed<4, 2>", "ufixed<4, 4>", true),
        ("formats", "[ufixed<4, 2>; 2]", "[ufixed<4, 4>; 2]", false),
        ("inner", "F<ufixed<4, 2>>", "F<ufixed<4, 4>>", true),
        ("enums", "F<Hue>", "F<Tone>", true),
        ("rows_of", "[F<Hue>; 2]", "[F<Tone>; 2]", false),
        ("vector", "F<unsigned<8>>", "F<signed<8>>", true),
        ("bit", "F<Bit>", "F<Logic>", true),
        ("ranged", "integer<0..7>", "natural<0..7>", true),
        ("sign", "signed<8>", "unsigned<8>", false),
        ("signs", "[unsigned<8>; 2]", "[signed<8>; 2]", false),
        ("enum", "Bool", "integer", false),
    ] {
        for (way, entity, connection) in [
            ("in", format!("p: {port} in"), ".p = s"),
            ("out", format!("p: {port} out"), ".p = s"),
            ("inout", format!("p: {port} inout"), ".p = s"),
        ] {
            let source = format!(
                "module m; use std::fixed::*;
enum Hue {{ X, Y }} enum Tone {{ P, Q }}
struct F<T> {{ pub v: T, pub u: unsigned<4> }}
entity L {{ {entity} }} impl L {{}}
#[test] entity Tb {{}}
impl Tb {{
    let s: {own};
    let l: L = {{
        {connection}
    }};
    process {{ await 1ns; }}
}}
"
            );
            let file = std::env::temp_dir().join(format!(
                "siox_connection_{name}_{way}_{}.siox",
                std::process::id()
            ));
            std::fs::write(&file, source).unwrap();
            let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
                .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
                .args(["--test", "--emit", "ir", "-A", "warnings"])
                .arg(&file)
                .output()
                .unwrap();
            let _ = std::fs::remove_file(&file);
            let [out, err] =
                [&output.stdout, &output.stderr].map(|bytes| String::from_utf8_lossy(bytes));
            let said = format!("{out}{err}");
            assert_eq!(said.matches("error[").count(), 1, "{name} {way}: {said}");
            assert!(said.contains("type mismatch on port"), "{said}");
            assert!(said.contains(".siox:9:"), "{name} {way}: {said}");
            // An output is converted where it is read, not where it connects.
            assert!(
                way != "in" || said.contains("convert it") == helps,
                "{name}: {said}"
            );
        }
    }
}

/// The compiler's word on `body` in a test, after some declarations.
fn said(name: &str, body: &str) -> String {
    let source = format!(
        "module m; use std::fixed::*; use std::linalg::Vector;
enum Hue {{ X, Y }} enum Tone {{ P, Q }}
struct F<T> {{ pub v: T, pub u: unsigned<4> }}
struct Bus {{ pub a: Bit, pub d: unsigned<8> }}
struct Other {{ pub a: Bit, pub d: unsigned<8> }}
view Reader for Bus {{ a in, d in }}
struct Wide<W: integer> {{ pub a: Bit, pub d: unsigned<W> }}
view WideReader for Wide {{ a in, d in }}
entity Gen<T, W: integer> {{ p: F<T> in, q: [F<T>; 2] in, r: ufixed<W, 2> in }} impl<T, W: integer> Gen<T, W> {{}}
entity Pass<T> {{ p: F<T> in }} impl<T> Pass<T> {{ let g: Gen<T, 4> = {{ .p = p }}; }}
{body}
"
    );
    let file =
        std::env::temp_dir().join(format!("siox_connects_{name}_{}.siox", std::process::id()));
    std::fs::write(&file, source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "--emit", "ir", "-A", "warnings"])
        .arg(&file)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&file);
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// A port of a generic entity has the type its arguments give it.
#[test]
fn a_generic_port_has_the_type_of_its_instance() {
    for (name, own, instance, connection, error) in [
        ("same", "F<integer>", "Gen<integer, 4>", ".p = s", ""),
        (
            "type",
            "F<natural>",
            "Gen<integer, 4>",
            ".p = s",
            "the port is `F<integer>` but `s` is `F<natural>`",
        ),
        (
            "array",
            "[F<Tone>; 2]",
            "Gen<Hue, 4>",
            ".q = s",
            "the port is `[F<Hue>; 2]` but `s` is `[F<Tone>; 2]`",
        ),
        ("format", "ufixed<4, 2>", "Gen<Hue, 4>", ".r = s", ""),
        (
            "point",
            "ufixed<4, 3>",
            "Gen<Hue, 4>",
            ".r = s",
            "the port is `ufixed<4, 2>` but `s` is `ufixed<4, 3>`",
        ),
        ("within", "F<Tone>", "Pass<Tone>", ".p = s", ""),
    ] {
        let said = said(
            name,
            &format!(
                "#[test] entity Tb {{}} impl Tb {{ let s: {own}; let g: {instance} = {{ {connection} }};
                 let a: [{instance}; 2]; a[0] = {instance} {{ {connection} }}; process {{ await 1ns; }} }}"
            ),
        );
        match error {
            // The other inputs of `Gen` stay unconnected here, which is its
            // own error (E-P005) and says nothing about the types.
            "" => assert_eq!(
                said.matches("error[").count(),
                said.matches("error[E-P005]").count(),
                "{name}: {said}"
            ),
            error => assert_eq!(said.matches(error).count(), 2, "{name}: {said}"),
        }
    }
}

/// What connected stays connected: a struct to its view, an array to a
/// newtype of it, bits and vectors of them to one another.
#[test]
fn what_may_differ_still_connects() {
    for (name, port, own) in [
        ("view", "Bus Reader", "Bus"),
        ("views", "[Bus Reader; 2]", "[Bus; 2]"),
        ("generic_view", "Wide<8> WideReader", "Wide<8>"),
        ("newtype", "Vector<integer, 3> in", "[integer; 3]"),
        ("bit", "Bit in", "Logic"),
        ("logic", "Logic in", "Bit"),
        ("bits", "unsigned<8> in", "[Bit; 8]"),
        ("rows", "[unsigned<8>; 2] in", "[[Bit; 8]; 2]"),
        ("labels", "unsigned<8> in", "unsigned<15..8>"),
        ("range", "F<integer<0..7>> in", "F<integer>"),
    ] {
        let said = said(
            name,
            &format!(
                "entity L {{ p: {port} }} impl L {{}} #[test] entity Tb {{}}
                 impl Tb {{ let s: {own}; let l: L = {{ .p = s }}; process {{ await 1ns; }} }}"
            ),
        );
        assert!(!said.contains("error"), "{name}: {said}");
    }
    let wrong = said(
        "wrong_view",
        "entity L { p: Bus Reader } impl L {} #[test] entity Tb {}
         impl Tb { let s: Other; let l: L = { .p = s }; process { await 1ns; } }",
    );
    assert!(
        wrong.contains("the port is `Bus` but `s` is `Other`"),
        "{wrong}"
    );
}

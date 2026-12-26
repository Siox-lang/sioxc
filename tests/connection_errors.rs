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
        ("tuple", "(integer, real)", "(real, real)", true),
        ("ranged", "integer<0..7>", "natural<0..7>", true),
        ("enum", "Bool", "integer", false),
    ] {
        for (way, entity, connection) in [
            ("in", format!("p: {port} in"), ".p = s"),
            ("out", format!("p: {port} out"), ".p = s"),
        ] {
            let source = format!(
                "module m;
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
            assert!(said.contains(".siox:8:"), "{name} {way}: {said}");
            assert_eq!(said.contains("convert it"), helps, "{name} {way}: {said}");
        }
    }
}

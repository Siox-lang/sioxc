//! `signed` and `unsigned` become one another only by a conversion that is
//! written (owner, 2026-12-26), wherever a value is stored. The bits were
//! reread in silence: 200 of an `unsigned<8>` was -56 in a `signed<8>`.
#![cfg(feature = "cli")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use siox::diag::Applicability;
use std::process::Command;

fn compile(name: &str, source: &str, emit: Emit) -> (Compilation, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_signs_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let request = CompileRequest::new(SourceInput::memory(dir.join("m.siox"), source), emit);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(request.with_output(dir.join("m")));
    (compilation, dir.join("m"))
}

/// A program that stores `u` in each kind of place of `s`'s type, and what
/// each store is written like.
const PLACES: [(&str, &str); 14] = [
    ("assignment", "s = u;"),
    ("initial", "let n: S = u; s = n;"),
    ("argument", "s = taken(u);"),
    ("method", "s = h.kept(u);"),
    ("return", "s = given(u);"),
    ("field", "h = H { .v = u }; s = h.v;"),
    ("field_write", "h.v = u; s = h.v;"),
    ("element", "xs[1] = u; s = xs[1];"),
    ("array", "xs = [u, u]; s = xs[1];"),
    ("tuple", "t = (u, 1); s = t.0;"),
    ("branch", "s = if u != 0 { u } else { 0 };"),
    ("concat", "s = { u[7..4], u[3..0] };"),
    ("vec", "v.push(u); s = v[0];"),
    ("sum", "s = u + u;"),
];

fn program(statement: &str, own: &str, other: &str) -> String {
    format!(
        "module m;
use std::bits::*;
type S = {own}<8>;
type U = {other}<8>;
struct H {{ pub v: S }}
impl H {{ pub fn kept(x: S) -> S {{ return x; }} }}
fn taken(x: S) -> S {{ return x; }}
fn given(x: U) -> S {{ return RETURNED; }}
#[test] entity Tb {{}}
impl Tb {{
    process {{
        let u: U = 100; let s: S = 0; let h: H; let xs: [S; 2]; let t: (S, integer); let v: Vec<S>;
        {statement}
        print!(\"got {{}}\", s);
    }}
}}
"
    )
}

#[test]
fn no_place_takes_the_other_sign() {
    for (own, other) in [("signed", "unsigned"), ("unsigned", "signed")] {
        for (place, statement) in PLACES {
            let returned = match place {
                "return" => "x".to_string(),
                _ => format!("{own}<8>(x)"),
            };
            let source = program(statement, own, other).replace("RETURNED", &returned);
            let name = format!("{own}_{place}");
            let (refused, _) = compile(&name, &source, Emit::TestExecutable);
            let said = refused.render_diagnostics();
            assert!(!refused.succeeded(), "{name} compiled");
            assert!(said.contains(&format!("`{own}<")), "{name}: {said}");
            let errors: Vec<_> = refused.diagnostics.diagnostics().iter().collect();
            assert_eq!(errors.len(), 1, "{name}: {said}");
            // What it suggests compiles, and keeps the bits.
            let [suggestion] = errors[0].suggestions.as_slice() else {
                panic!("{name} suggests no edit: {said}");
            };
            assert_eq!(suggestion.applicability, Applicability::MachineApplicable);
            let mut fixed = source.clone();
            let mut edits: Vec<_> = suggestion.edits.iter().collect();
            edits.sort_by_key(|edit| std::cmp::Reverse(edit.span.start));
            for edit in edits {
                let at = edit.span.start as usize..edit.span.end as usize;
                fixed.replace_range(at, &edit.replacement);
            }
            let (compiled, binary) = compile(&name, &fixed, Emit::TestExecutable);
            let said = compiled.render_diagnostics();
            assert!(compiled.succeeded(), "{name}: {fixed}{said}");
            let output = Command::new(binary).output().unwrap();
            let printed = String::from_utf8_lossy(&output.stdout);
            let value = match (place, own) {
                ("sum", "signed") => "got -56\n",
                ("sum", _) => "got 200\n",
                _ => "got 100\n",
            };
            assert!(printed.contains(value), "{name}: {printed}");
        }
    }
}

/// A number and a bit string are of no sign, and what is neither `signed`
/// nor `unsigned` is as before.
#[test]
fn literals_and_other_vectors_are_not_affected() {
    let source = "module m;
use std::bits::*; use std::logic::*;
const C: signed<8> = x\"F6\";
entity E { u: unsigned<8> in, s: signed<8> in, y: signed<8> out, z: unsigned<8> out }
impl E { let l: [Logic; 8]; l = [Logic](u); y = signed(l); z = unsigned<8>(s); }
#[test] entity Tb {}
impl Tb {
    let u: unsigned<8> = 200; let s: signed<8> = -3; let y: signed<8>; let z: unsigned<8>;
    let e: E = { .u = u, .s = s, .y = y, .z = z };
    process {
        await 1ns;
        let a: signed<8> = -1; let b: signed<8> = x\"80\"; let c: signed<8> = \"11111110\";
        let w: signed<12> = signed<12>(u); let n: unsigned<8> = unsigned<8>(a);
        print!(\"got {} {} {} {} {} {} {} {}\", y, z, C, a, b, c, w, n);
        s = \"1X0Z1X0Z\"; await 1ns;
        print!(\"{:?} {:?} {:?} {:?}\", z[3], z[2], z[1], z[0]);
    }
}
";
    let (compiled, binary) = compile("literals", source, Emit::TestExecutable);
    assert!(compiled.succeeded(), "{}", compiled.render_diagnostics());
    let output = Command::new(binary).output().unwrap();
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(
        printed.contains("got -56 253 -10 -1 -128 -2 200 255\n"),
        "{printed}"
    );
    assert!(printed.contains("'1' 'X' '0' 'Z'"), "{printed}");
}

/// Of another width too, the conversion would cut the value: no edit does
/// that by itself.
#[test]
fn another_width_is_not_mended() {
    let source = "module m;
entity E { u: unsigned<16> in, y: signed<8> out } impl E { y = u; }
";
    let (refused, _) = compile("width", source, Emit::Metadata);
    let said = refused.render_diagnostics();
    assert!(
        said.contains("cannot assign unsigned<16> to signed<8>"),
        "{said}"
    );
    let mut errors = refused.diagnostics.diagnostics().iter();
    assert!(errors.all(|error| error.suggestions.is_empty()), "{said}");
}

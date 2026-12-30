//! Each kind of part of a concatenation beside each other, in every place a
//! value is written: an array joins as its elements, the leftmost first, and a
//! metavalue is kept. A `[Logic; 2]` joined as the bits of its codes, a single
//! `Logic` lost its code beside others, and as a connection none was built.
#![cfg(feature = "cli")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn compile(name: &str, source: &str) -> (Compilation, std::path::PathBuf) {
    let id = std::process::id();
    let dir = std::env::temp_dir().join(format!("siox_concatenation_parts_{name}_{id}"));
    std::fs::create_dir_all(&dir).unwrap();
    let source = SourceInput::memory(dir.join("m.siox"), source);
    let request = CompileRequest::new(source, Emit::TestExecutable).with_output(dir.join("m"));
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(request);
    (compilation, dir.join("m"))
}

/// What the test in `source` prints, a line each.
fn printed(name: &str, source: &str) -> Vec<String> {
    let (compilation, binary) = compile(name, source);
    let said = compilation.render_diagnostics();
    let failure = &compilation.failure;
    assert!(
        compilation.succeeded(),
        "{name}: {source}\n{said}{failure:?}"
    );
    let output = Command::new(&binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{name}: {text}");
    (text.lines().skip(2)).map(str::to_string).collect()
}

/// A part: its name, its type and value where it is declared, how it is
/// written, and its elements, the leftmost first.
type Part = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

const LOGIC: [Part; 5] = [
    ("l", "Logic", "'Z'", "l", "Z"),
    ("la", "[Logic; 2]", "\"0Z\"", "la", "0Z"),
    ("lr", "[Logic; 5..3]", "\"1X0\"", "lr", "1X0"),
    ("l1", "[Logic; 1]", "\"X\"", "l1", "X"),
    ("ls", "[Logic; 4]", "\"01ZX\"", "ls[1..2]", "1Z"),
];
const BIT: [Part; 3] = [
    ("b", "Bit", "'1'", "b", "1"),
    ("ba", "[Bit; 3]", "\"011\"", "ba", "011"),
    ("br", "[Bit; 3..2]", "\"10\"", "br", "10"),
];
const VECTOR: [Part; 2] = [
    ("f", "unsigned<2>", "\"1Z\"", "f", "1Z"),
    ("fs", "unsigned<4>", "\"X01Z\"", "fs[1..0]", "1Z"),
];
const LITERAL: [Part; 2] = [("", "", "", "'1'", "1"), ("", "", "", "\"01\"", "01")];
const UNKNOWN: [Part; 2] = [
    ("", "", "", "\"0X\"", "0X"),
    ("", "", "", "{ la, '1' }", "0Z1"),
];

const DECLARED: &str = "module m;
use std::bits::*; use std::fixed::*; use std::logic::*;
";

/// Prints the elements of `name`, `count` of them, the leftmost first.
fn shown(name: &str, count: usize) -> String {
    let each = (0..count).map(|k| format!("{name}[{name}::left + {k} * {name}_step]"));
    format!(
        "let {name}_step: integer = if {name}::ascending {{ 1 }} else {{ -1 }}; print!(\"{}\", {});",
        "{:?}".repeat(count),
        each.collect::<Vec<_>>().join(", ")
    )
}

/// How a part is written in a `target`: an array of bits joins numbers as a
/// number, and a format is made from an array of `Logic`.
fn converted(target: &str, part: &Part) -> String {
    let (_, ty, _, written, _) = part;
    if target.starts_with('[') {
        return written.to_string();
    }
    let logic = match ty.starts_with("[Bit") {
        true => format!("[Logic]({written})"),
        false => written.to_string(),
    };
    match (target.starts_with("unsigned"), *ty) {
        (false, "Bit") => format!("Logic({written})"),
        (true, ty) if ty.starts_with('[') => format!("unsigned({logic})"),
        (true, "") => written.replace("la", "unsigned(la)"),
        _ => logic,
    }
}

/// Each of `parts` beside each into a `target<N>`, written in `place`.
fn joined(target: &str, place: &str, parts: &[Part]) {
    let of = |count: String| target.replace('N', &count);
    let declared: Vec<_> = parts.iter().filter(|part| !part.0.is_empty()).collect();
    let values: String = (declared.iter())
        .map(|(name, ty, value, ..)| format!("{name}: {ty} = {value};"))
        .map(|value| match place.starts_with("const") {
            true => format!("const {value}\n"),
            false => format!("let {value} "),
        })
        .collect();
    let pairs: Vec<_> = (parts.iter())
        .flat_map(|one| parts.iter().map(move |other| (one, other)))
        .map(|(one, other)| {
            let bits = format!("{}{}", one.4, other.4);
            let written = [one, other].map(|part| converted(target, part)).join(", ");
            let written = match target.starts_with("ufixed") {
                true => format!("{}([Logic]({{ {written} }}))", of(bits.len().to_string())),
                false => format!("{{ {written} }}"),
            };
            (written, bits)
        })
        .collect();
    let each = |write: &dyn Fn(usize, &str, usize) -> String| -> String {
        (pairs.iter().enumerate())
            .map(|(at, (value, bits))| write(at, value, bits.len()) + "\n")
            .collect()
    };
    let ty = |count: usize| of(count.to_string());
    let mut source = DECLARED.to_string();
    match place {
        "assigned" | "initial" => {
            let body = each(&|at, value, count| {
                let ty = ty(count);
                let write = match place {
                    "assigned" => format!("let r{at}: {ty}; r{at} = {value};"),
                    _ => format!("let r{at}: {ty} = {value};"),
                };
                write + &shown(&format!("r{at}"), count)
            });
            source +=
                &format!("#[test] entity Tb {{}}\nimpl Tb {{ process {{ {values}{body} }} }}\n");
        }
        "const" => {
            let constants =
                each(&|at, value, count| format!("const R{at}: {} = {value};", ty(count)));
            let body = each(&|at, _, count| {
                format!("let r{at}: {} = R{at};", ty(count)) + &shown(&format!("r{at}"), count)
            });
            source += &format!(
                "{values}{constants}#[test] entity Tb {{}}\nimpl Tb {{ process {{ {body} }} }}\n"
            );
        }
        _ => {
            let design = each(&|at, value, count| match place {
                "driver" | "clocked" => format!("r{at} = {value};"),
                "port" => format!("let e{at}: Pass<{count}> = {{ .a = {value}, .y = r{at} }};"),
                _ => format!("let c{at}: {} = {value}; r{at} = c{at};", ty(count)),
            });
            let design = match place {
                "clocked" => format!("process {{ if clk.rising() {{ {design} }} }}"),
                _ => design,
            };
            // A constant is read as it is, and a signal through a port.
            let ports = |write: &dyn Fn(&Part) -> String| -> String {
                let given = declared.iter().filter(|_| !place.starts_with("const"));
                given.map(|part| write(part)).collect()
            };
            let inputs = ports(&|(name, ty, ..)| format!("{name}: {ty} in, "));
            let wired = ports(&|(name, ..)| format!(".{name} = {name}, "));
            let outputs = each(&|at, _, count| format!("r{at}: {} out,", ty(count)));
            let wires = each(&|at, _, count| format!("let r{at}: {};", ty(count)));
            let results = each(&|at, _, _| format!(".r{at} = r{at},"));
            let body = each(&|at, _, count| shown(&format!("r{at}"), count));
            let (before, within) = match place.starts_with("const") {
                true => (&*values, ""),
                false => ("", &*values),
            };
            let open = of("K".into());
            source += &format!(
                "{before}entity Pass<K: integer> {{ a: {open} in, y: {open} out }}
impl<K: integer> Pass<K> {{ y = a; }}
entity E {{ {inputs}clk: Bit in, {outputs} }}
impl E {{ {design} }}
#[test] entity Tb {{}}
impl Tb {{ {within}let clk: Bit = '0'; {wires}
    let e: E = {{ {wired}.clk = clk, {results} }};
    process {{ await 1ns; clk = '1'; await 1ns; {body} }}
}}
"
            );
        }
    }
    let kind: String = target.chars().filter(|c| c.is_alphanumeric()).collect();
    let lines = printed(&format!("{kind}_{place}"), &source);
    for ((value, bits), line) in pairs.iter().zip(&lines) {
        assert_eq!(&line.replace('\'', ""), bits, "{target} {place}: {value}");
    }
}

const PLACES: [&str; 7] = [
    "assigned",
    "initial",
    "const",
    "driver",
    "clocked",
    "port",
    "const_initial",
];

#[test]
fn every_part_beside_every_other_in_a_vector() {
    let parts = [&LOGIC[..], &BIT, &VECTOR, &LITERAL, &UNKNOWN].concat();
    for place in PLACES {
        joined("unsigned<N>", place, &parts);
    }
}

/// The labels of a format place its point, and those of a concatenation do not
/// matter.
#[test]
fn every_part_beside_every_other_in_a_format() {
    let parts = [&LOGIC[..], &BIT, &LITERAL, &UNKNOWN].concat();
    for place in PLACES {
        joined("ufixed<N, 1>", place, &parts);
    }
}

#[test]
fn every_part_beside_every_other_in_an_array() {
    let logic = [&LOGIC[..], &LITERAL, &UNKNOWN].concat();
    let bit = [&BIT[..], &LITERAL].concat();
    for place in PLACES {
        joined("[Logic; N]", place, &logic);
        joined("[Bit; N]", place, &bit);
    }
}

/// Into an array of anything else whole elements are joined, and arrays of
/// them: `{ a, x }` of a `[T; 2]` and a `T`.
#[test]
fn an_array_joins_its_elements() {
    let kinds = [
        ("unsigned<4>", ["3", "5"], "9", "3 5 9"),
        ("signed<4>", ["-3", "5"], "-1", "-3 5 -1"),
        ("integer", ["3", "5"], "9", "3 5 9"),
        (
            "Color",
            ["Color::Red", "Color::Blue"],
            "Color::Green",
            "Red Blue Green",
        ),
        ("[Logic; 2]", ["\"0Z\"", "\"1X\""], "\"01\"", "0Z 1X 01"),
        (
            "P",
            ["P { .a = 1, .b = 'Z' }", "P { .a = 2, .b = '1' }"],
            "P { .a = 3, .b = 'X' }",
            "1'Z' 2'1' 3'X'",
        ),
    ];
    for (ty, [one, two], last, expected) in kinds {
        let shown = |name: &str| {
            let (form, fields) = match ty {
                "P" => ("{}{:?}", [".a", ".b"].as_slice()),
                _ => ("{}", [""].as_slice()),
            };
            let values: Vec<_> = (0..3)
                .flat_map(|at| {
                    fields
                        .iter()
                        .map(move |field| format!("{name}[{at}]{field}"))
                })
                .collect();
            format!(
                "print!(\"{}\", {});",
                [form; 3].join(" "),
                values.join(", ")
            )
        };
        let source = format!(
            "{DECLARED}enum Color {{ Red, Green, Blue }}
struct P {{ pub a: integer, pub b: Logic }}
const A: [{ty}; 2] = [{one}, {two}]; const X: {ty} = {last}; const R: [{ty}; 3] = {{ A, X }};
entity Pass {{ a: [{ty}; 3] in, y: [{ty}; 3] out }} impl Pass {{ y = a; }}
entity E {{ a: [{ty}; 2] in, x: {ty} in, r: [{ty}; 3] out, s: [{ty}; 3] out, t: [{ty}; 3] out }}
impl E {{ let c: [{ty}; 3] = {{ A, X }}; t = c; r = {{ a, x }}; let p: Pass = {{ .a = {{ a, x }}, .y = s }}; }}
#[test] entity Tb {{}}
impl Tb {{
    let a: [{ty}; 2] = [{one}, {two}]; let x: {ty} = {last};
    let r: [{ty}; 3]; let s: [{ty}; 3]; let t: [{ty}; 3];
    let e: E = {{ .a = a, .x = x, .r = r, .s = s, .t = t }};
    process {{
        await 1ns;
        let b: [{ty}; 2] = [{one}, {two}]; let y: {ty} = {last};
        let u: [{ty}; 3]; u = {{ b, y }}; let v: [{ty}; 3] = {{ b[0..0], b[1], y }};
        {}
    }}
}}
",
            ["r", "s", "t", "u", "v", "R"].map(shown).join(" ")
        );
        let kind: String = ty.chars().filter(|c| c.is_alphanumeric()).collect();
        let lines = printed(&format!("elements_{kind}"), &source);
        assert_eq!(&lines[..6], [expected; 6], "{ty}");
    }
}

/// A function's parameter joins as what it is given does.
#[test]
fn a_parameter_is_joined() {
    let source = format!(
        "{DECLARED}fn twice(a: Logic) -> unsigned<2> {{ return {{ a, a }}; }}
fn join(a: [Logic; 2], b: Bit) -> unsigned<3> {{ return {{ unsigned(a), b }}; }}
entity E {{ l: Logic in, a: [Logic; 2] in, r: unsigned<2> out, s: unsigned<3> out }}
impl E {{ r = twice(l); s = join(a, '1'); }}
#[test] entity Tb {{}}
impl Tb {{
    let l: Logic = 'Z'; let a: [Logic; 2] = \"0X\"; let r: unsigned<2>; let s: unsigned<3>;
    let e: E = {{ .l = l, .a = a, .r = r, .s = s }};
    process {{
        await 1ns;
        let m: Logic = 'X'; let t: unsigned<2> = twice(m); let u: unsigned<3> = join(a, '0');
        print!(\"{{:?}}{{:?}} {{:?}}{{:?}}{{:?}}\", r[1], r[0], s[2], s[1], s[0]);
        print!(\"{{:?}}{{:?}} {{:?}}{{:?}}{{:?}}\", t[1], t[0], u[2], u[1], u[0]);
    }}
}}
"
    );
    let lines = printed("parameter", &source);
    assert_eq!(&lines[..2], ["'Z''Z' '0''X''1'", "'X''X' '0''X''0'"]);
}

#[test]
fn a_part_that_does_not_fit_is_named() {
    for (declaration, message) in [
        (
            "let r: [Logic; 3] = { l, l };",
            "cannot initialize [Logic; 3] with [Logic; 4]",
        ),
        (
            "let r: [integer; 5] = { i, i };",
            "cannot initialize [integer; 5] with [integer; 4]",
        ),
        (
            "let r: [integer; 3] = { i, 1.5 };",
            "a concatenation into [integer; 3] joins elements of integer, and `1.5` is a `real`",
        ),
        (
            "let r: unsigned<4> = { i, l };",
            "a concatenation joins bits, and `i` is a `[integer; 2]`",
        ),
    ] {
        let source = format!(
            "{DECLARED}#[test] entity Tb {{}}
impl Tb {{ process {{ let l: [Logic; 2] = \"01\"; let i: [integer; 2] = [1, 2]; {declaration} }} }}
"
        );
        let said = compile("refused", &source).0.render_diagnostics();
        assert_eq!(said.matches("error[").count(), 1, "{said}");
        assert!(said.contains(message), "{said}");
    }
}

//! Each process and each connection that assigns an input port of a test's
//! instance is a driver of it, as in an entity: two of them are an error
//! (E-P014), but for a type that resolves them. What a process wrote took the
//! place of what the connection gave, and two connections were an error for
//! `Logic` too.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// What was said, and, where it compiled, what was printed and the waveform.
type Ran = (String, Option<(Vec<String>, String)>);

fn run(name: &str, source: &str, debug: bool) -> Ran {
    let name = format!("siox_portdrv_{name}_{debug}_{}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let request = CompileRequest::new(
        SourceInput::memory(dir.join("m.siox"), source.to_string()),
        Emit::TestExecutable,
    );
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(request.with_output(dir.join("m")).with_debug(debug));
    let said = compilation.render_diagnostics();
    let ran = compilation.succeeded().then(|| {
        let output = (Command::new(dir.join("m")).arg("-o").arg(dir.join("m.vcd"))).output();
        let output = output.unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{source}: {text}");
        let printed = text.lines().skip_while(|line| !line.starts_with("running"));
        let printed = (printed.skip(1))
            .take_while(|line| !line.starts_with("test "))
            .map(str::to_string);
        let wave = std::fs::read_to_string(dir.join("m.vcd")).unwrap();
        (printed.collect(), wave)
    });
    let _ = std::fs::remove_dir_all(&dir);
    (said, ran)
}

const ENTITIES: &str = "module m; use std::logic::*;
struct P { pub v: integer, pub w: Logic }
entity Int { a: integer in, y: integer out } impl Int { y = a; }
entity Bits { a: Bit in, y: Bit out } impl Bits { y = a; }
entity Lo { a: Logic in, y: Logic out } impl Lo { y = a; }
entity Vec4 { a: [Logic; 4] in, y: [Logic; 4] out } impl Vec4 { y = a; }
entity Uns { a: unsigned<4> in, y: unsigned<4> out } impl Uns { y = a; }
entity Sig { a: signed<4> in, y: signed<4> out } impl Sig { y = a; }
entity Many { a: [integer; 2] in, y: integer out } impl Many { y = a[0] + a[1]; }
entity Str { p: P in, y: integer out, z: Logic out } impl Str { y = p.v; z = p.w; }
";

fn test(body: &str) -> String {
    format!("{ENTITIES}#[test] entity T {{}} impl T {{ {body} }}")
}

/// What the test `body` prints, the same with `-g`.
#[track_caller]
fn prints(name: &str, body: &str, expected: &[&str]) -> String {
    let mut wave = String::new();
    for debug in [true, false] {
        let (said, ran) = run(name, &test(body), debug);
        let (printed, trace) = ran.unwrap_or_else(|| panic!("{name}: {said}"));
        assert_eq!(printed, expected, "{name} {debug}");
        wave = trace;
    }
    wave
}

/// What is said of `source`, which two drivers are an error in.
#[track_caller]
fn rejected(name: &str, source: &str) -> String {
    let (said, ran) = run(name, source, false);
    assert!(ran.is_none(), "{name} compiled");
    assert_eq!(said.matches("error[").count(), 1, "{name}: {said}");
    assert!(said.contains("error[E-P014]"), "{name}: {said}");
    assert!(
        said.contains("is driven by 2 conflicting sources"),
        "{name}: {said}"
    );
    said
}

/// The ways to drive a port twice, for an entity `$E` and two values.
const TWICE: [(&str, &str); 5] = [
    (
        "connected",
        "let e: $E = { .a = $1 }; process { e.a = $2; }",
    ),
    ("after", "let e: $E; e.a = $1; process { e.a = $2; }"),
    (
        "processes",
        "let e: $E; process { e.a = $1; } process { e.a = $2; }",
    ),
    ("both", "let e: $E = { .a = $1 }; e.a = $2;"),
    ("statements", "let e: $E; e.a = $1; e.a = $2;"),
];

/// A test and an entity with the same `body`.
fn both(body: &str, ty: &str) -> [String; 2] {
    [
        test(&format!(
            "{body} process {{ await 1ns; print!(\"{{}} {{}}\", e.a, e.y); }}"
        )),
        format!(
            "{ENTITIES}entity Top {{ y: {ty} out, z: {ty} out }}
impl Top {{ {body} y = e.y; z = e.a; }}
#[test] entity T {{}} impl T {{ let y: {ty}; let z: {ty}; let t: Top = {{ .y = y, .z = z }};
    process {{ await 1ns; print!(\"{{}} {{}}\", z, y); }} }}"
        ),
    ]
}

#[test]
fn a_test_and_an_entity_agree_on_two_drivers() {
    for (entity, ty, one, two, resolved) in [
        ("Int", "integer", "3", "7", None),
        ("Bits", "Bit", "'0'", "'1'", None),
        ("Lo", "Logic", "'0'", "'1'", Some("'X' 'X'")),
        ("Lo", "Logic", "'1'", "'1'", Some("'1' '1'")),
        ("Lo", "Logic", "'Z'", "'0'", Some("'0' '0'")),
        (
            "Vec4",
            "[Logic; 4]",
            "\"01Z1\"",
            "\"0011\"",
            Some("0X11 0X11"),
        ),
        ("Uns", "unsigned<4>", "3", "7", Some("0X11 0X11")),
        ("Uns", "unsigned<4>", "5", "5", Some("5 5")),
        ("Sig", "signed<4>", "-3", "-3", Some("-3 -3")),
    ] {
        for (form, body) in TWICE {
            let body = (body.replace("$E", entity))
                .replace("$1", one)
                .replace("$2", two);
            for (at, source) in both(&body, ty).iter().enumerate() {
                let name = format!("agree_{entity}_{form}_{at}");
                match resolved {
                    None => drop(rejected(&name, source)),
                    Some(expected) => {
                        let (said, ran) = run(&name, source, false);
                        let (printed, _) = ran.unwrap_or_else(|| panic!("{name}: {said}"));
                        assert_eq!(printed, [expected], "{name}");
                    }
                }
            }
        }
    }
}

/// The error stands at the process's write and names the connection.
#[test]
fn the_error_is_at_the_write_of_the_process() {
    for (name, body) in [
        (
            "declared",
            "let x: integer = 3;
let e: Int = {
.a = x };
process {
e.a = 7; }",
        ),
        (
            "after",
            "let x: integer = 3;
let e: Int;
e.a = x;
process {
e.a = 7; }",
        ),
    ] {
        let said = rejected(&format!("at_{name}"), &test(body));
        let first = ENTITIES.lines().count() + 1;
        assert!(
            said.contains(&format!("m.siox:{}:", first + 4)),
            "{name}: {said}"
        );
        let connection = format!("conflicting source 2 (at {}:", first + 2);
        assert!(said.contains(&connection), "{name}: {said}");
    }
}

/// Only the parts that two drivers share are driven twice.
#[test]
fn parts_of_a_port_have_their_own_drivers() {
    prints(
        "parts",
        "let e: Many; e.a[0] = 3; process { e.a[1] = 4; await 1ns; print!(\"{}\", e.y); }",
        &["7"],
    );
    prints(
        "fields",
        "let e: Str; e.p.w = '1';
         process { e.p.v = 4; e.p.w = '0'; await 1ns; print!(\"{} {}\", e.y, e.z); }",
        &["4 'X'"],
    );
    prints(
        "element",
        "let x: [Logic; 4] = \"1010\"; let e: Vec4 = { .a = x }; e.a[3] = x[0];
         process { e.a[2] = '0'; await 1ns; print!(\"{}\", e.y);
                   e.a[2] = 'Z'; await 1ns; print!(\"{}\", e.y); }",
        &["10XX", "101X"],
    );
    prints(
        "slots",
        "let e: [Int; 3]; for i in 0..1 { e[i].a = i; }
         process { e[2].a = 9; await 1ns; print!(\"{} {} {}\", e[0].y, e[1].y, e[2].y); }",
        &["0 1 9"],
    );
    for (name, body) in [
        (
            "element",
            "let e: Many; e.a[0] = 3; process { e.a[0] = 4; }",
        ),
        (
            "index",
            "let e: Many; e.a[0] = 3; process { for i in 0..1 { e.a[i] = 4; } }",
        ),
        (
            "field",
            "let x: P; let e: Str = { .p = x }; process { e.p.v = 3; }",
        ),
        (
            "slot",
            "let e: [Int; 3]; for i in 0..1 { e[i].a = i; } process { e[1].a = 9; }",
        ),
    ] {
        rejected(&format!("part_{name}"), &test(body));
    }
}

/// `::event`, `::old` and the waveform are of what the drivers resolve to.
#[test]
fn a_change_of_a_driver_is_an_event_of_the_port() {
    let wave = prints(
        "event",
        "let x: Logic = '0'; let e: Lo = { .a = x };
         process { e.a = 'Z'; await 1ns; e.a = '1'; await 1ns; x = '1'; await 1ns;
                   e.a = 'Z'; await 1ns; x = 'Z'; await 1ns; }
         process { for _i in 1..4 { await e.a::event; print!(\"{} {}\", e.a::old, e.a); } }",
        &["'U' '0'", "'0' 'X'", "'X' '1'", "'1' 'Z'"],
    );
    let port = (wave.lines())
        .find(|line| line.starts_with("$var") && line.ends_with(" a $end"))
        .and_then(|line| line.split_whitespace().nth(3))
        .unwrap();
    let values: Vec<&str> = (wave.lines())
        .filter_map(|line| line.strip_suffix(port))
        .filter(|value| value.len() == 1)
        .collect();
    assert_eq!(values, ["0", "x", "1", "z"], "{wave}");
    assert!(!wave.contains("$source"), "{wave}");
}

/// A process that alone writes a port is its one driver.
#[test]
fn one_process_may_write_a_port_often() {
    prints(
        "once",
        "let e: Int; let f: Bits;
         process { e.a = 1; f.a = '1'; e.a = 2; await 1ns; print!(\"{} {}\", e.y, f.y);
                   e.a = 3; await 1ns; print!(\"{}\", e.y); }",
        &["2 '1'", "3"],
    );
}

/// A number given to one of several drivers left its codes at `'U'`.
#[test]
fn an_inout_part_is_driven_with_a_number() {
    let source = "module m; use std::logic::*;
entity Io { p: unsigned<4> inout } impl Io { p = 5; }
entity Top { y: unsigned<4> out, z: unsigned<8> inout }
impl Top { let b: [unsigned<4>; 2]; let i: Io = { .p = b[1] }; y = b[1]; let k: Io = { .p = z[7..4] }; }
#[test] entity T {} impl T { let y: unsigned<4>; let z: unsigned<8>; let t: Top = { .y = y, .z = z };
    process { await 1ns; print!(\"{} {}\", y, z); } }";
    let (said, ran) = run("inout", source, false);
    assert_eq!(ran.expect(&said).0, ["5 0101UUUU"]);
}

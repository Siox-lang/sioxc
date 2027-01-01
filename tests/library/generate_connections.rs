//! An instance that a generate declares is connected after its declaration
//! (`for i in 0..3 { let e: Ev; e.a = x[i]; y[i] = e.y; }`, language 3.12)
//! as an element of an array of instances is, in a test and in an entity. The
//! connection was a warning that the port has none, and then had no native
//! code.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// What compiling `source` says and, if it compiles, what its tests print
/// and the instances of its waveform.
fn run(name: &str, source: &str, debug: bool) -> (String, Option<(String, Vec<String>)>) {
    let dir =
        std::env::temp_dir().join(format!("siox_gencon_{name}_{debug}_{}", std::process::id()));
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
        assert!(output.status.success(), "{name}: {text}");
        let wave = std::fs::read_to_string(dir.join("m.vcd")).unwrap();
        (text, instances(&wave))
    });
    let _ = std::fs::remove_dir_all(&dir);
    (said, ran)
}

/// The paths of the instances `e` in a waveform, inside the test.
fn instances(wave: &str) -> Vec<String> {
    let (mut path, mut found) = (Vec::new(), Vec::new());
    for line in wave.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["$scope", _, name, ..] => {
                path.push(*name);
                if *name == "e" || name.starts_with("e_") {
                    found.push(path[1..].join("."));
                }
            }
            ["$upscope", ..] => drop(path.pop()),
            _ => {}
        }
    }
    found.sort();
    found
}

/// What compiling `source` says, which has to fail.
#[track_caller]
fn rejected(name: &str, source: &str) -> String {
    let (said, ran) = run(name, source, false);
    assert!(ran.is_none(), "{name} compiled");
    said
}

/// A port of each kind, and the type of its values.
const PARTS: &str = "module m;
use std::logic::*;
struct Pair { pub v: integer, pub w: Logic }
struct All {
    pub n: integer, pub b: Logic, pub u: unsigned<8>, pub p: Pair, pub l: [integer; 2],
}
entity Ev {
    n: integer in, b: Logic in, u: unsigned<8> in, p: Pair in, l: [integer; 2] in,
    m: integer out, c: Logic out, v: unsigned<8> out, q: Pair out, k: [integer; 2] out,
}
impl Ev {
    m = n + 1;
    c = not b;
    v = u + 1;
    q = Pair { .v = p.v + 1, .w = not p.w };
    k[0] = l[1];
    k[1] = l[0];
}
entity Pad { a: Logic in, p: Logic inout }
impl Pad { p = a; }
";

const VALUES: &str = "4 '1' 05 (5,'0') [30, 3] '0'
5 '0' 06 (6,'X') [40, 4] '1'
6 '1' 07 (7,'0') [50, 5] 'L'
7 'X' 08 (8,'1') [60, 6] 'Z'
";

/// The ports, and the field that each output goes to.
const INPUTS: [&str; 5] = ["n", "b", "u", "p", "l"];
const OUTPUTS: [(&str, &str); 5] = [("m", "n"), ("c", "b"), ("v", "u"), ("q", "p"), ("k", "l")];

/// An `Ev` and a `Pad` connected to the elements `at` of the arrays `x`, `y`
/// and `z`, the ports that `declared` picks where they are declared.
fn pair(at: &str, bare: bool, declared: fn(usize) -> bool) -> String {
    let mut within = Vec::new();
    let mut after = String::new();
    for (place, port) in INPUTS.iter().enumerate() {
        match declared(place) {
            true => within.push(format!(".{port} = x[{at}].{port}")),
            false => after += &format!("e.{port} = x[{at}].{port}; "),
        }
    }
    for (place, (port, field)) in OUTPUTS.iter().enumerate() {
        match declared(place + INPUTS.len()) {
            true => within.push(format!(".{port} = y[{at}].{field}")),
            false => after += &format!("y[{at}].{field} = e.{port}; "),
        }
    }
    let block = match bare && within.is_empty() {
        true => String::new(),
        false => format!(" = {{ {} }}", within.join(", ")),
    };
    format!(
        "let e: Ev{block}; {after}
         let io: Pad = {{ .p = z[{at}] }}; io.a = x[{at}].b;"
    )
}

/// `body` in a test, or in an entity of one, with four values to connect.
fn program(body: &str, entity: bool) -> String {
    let (hardware, body) = match entity {
        true => (
            format!(
                "entity Top {{ x: [All; 4] in, y: [All; 4] out, z: [Logic; 4] inout }}
                 impl Top {{ {body} }}"
            ),
            "let top: Top = { .x = x, .y = y, .z = z };",
        ),
        false => (String::new(), body),
    };
    format!(
        "{PARTS}{hardware}
#[test] entity T {{}}
impl T {{
    let x: [All; 4]; let y: [All; 4]; let z: [Logic; 4];
    {body}
    process {{
        await 1ns;
        for i in 0..3 {{
            x[i].n = i + 3;
            x[i].u = i + 4;
            x[i].p.v = i + 4;
            x[i].l = [i + 3, (i + 3) * 10];
        }}
        x[0].b = '0'; x[1].b = '1'; x[2].b = 'L'; x[3].b = 'Z';
        x[0].p.w = '1'; x[1].p.w = 'Z'; x[2].p.w = 'H'; x[3].p.w = '0';
        await 1ns;
        for i in 0..3 {{
            print!(\"{{}} {{}} {{:02x}} ({{}},{{}}) {{:?}} {{}}\", y[i].n, y[i].b, y[i].u, y[i].p.v,
                   y[i].p.w, y[i].l, z[i]);
        }}
    }}
}}
"
    )
}

/// The generate around `inner`, which takes the index, and the instances it
/// builds.
type Place = (
    &'static str,
    fn(&dyn Fn(&str) -> String) -> String,
    &'static str,
);

const PLACES: [Place; 9] = [
    (
        "loop",
        |inner| format!("for i in 0..3 {{ {} }}", inner("i")),
        "e_0 e_1 e_2 e_3",
    ),
    (
        "label",
        |inner| format!("st: for i in 3..0 {{ {} }}", inner("i")),
        "st[0].e st[1].e st[2].e st[3].e",
    ),
    (
        "if",
        |inner| {
            let (one, each) = (inner("0"), inner("i"));
            format!("if 1 < 2 {{ {one} }} for i in 1..3 {{ if i > 0 {{ {each} }} }}")
        },
        "e e_1 e_2 e_3",
    ),
    (
        "if_label",
        |inner| {
            let each = inner("i");
            format!("for i in 0..3 {{ t: if i < 2 {{ {each} }} else {{ {each} }} }}")
        },
        "t_0.e t_1.e t_2.e t_3.e",
    ),
    (
        "nested",
        |inner| {
            format!(
                "for i in 0..1 {{ for j in 0..1 {{ {} }} }}",
                inner("i * 2 + j")
            )
        },
        "e_0_0 e_0_1 e_1_0 e_1_1",
    ),
    (
        "nested_label",
        |inner| {
            let each = inner("i * 2 + j");
            format!("rows: for i in 0..1 {{ cols: for j in 0..1 {{ {each} }} }}")
        },
        "rows[0].cols[0].e rows[0].cols[1].e rows[1].cols[0].e rows[1].cols[1].e",
    ),
    (
        "label_in_loop",
        |inner| {
            let each = inner("i * 2 + j");
            format!("for i in 0..1 {{ cols: for j in 0..1 {{ {each} }} }}")
        },
        "cols_0[0].e cols_0[1].e cols_1[0].e cols_1[1].e",
    ),
    (
        "block",
        |inner| format!("for i in 0..3 {{ {{ {} }} }}", inner("i")),
        "e_0 e_1 e_2 e_3",
    ),
    (
        "block_label",
        |inner| {
            format!(
                "b: {{ {} }} for i in 1..3 {{ c: {{ {} }} }}",
                inner("0"),
                inner("i")
            )
        },
        "b.e c_1.e c_2.e c_3.e",
    ),
];

/// How an instance is connected: whether its `let` has no `= {}`, and the
/// ports that the declaration connects.
type Way = (&'static str, bool, fn(usize) -> bool);

fn each_place(entity: bool) {
    let mut slots = String::from("let e: [Ev; 4]; let io: [Pad; 4]; for i in 0..3 { ");
    slots += "io[i] = Pad { .p = z[i] }; io[i].a = x[i].b; ";
    for port in INPUTS {
        slots += &format!("e[i].{port} = x[i].{port}; ");
    }
    for (port, field) in OUTPUTS {
        slots += &format!("y[i].{field} = e[i].{port}; ");
    }
    let (said, ran) = run(
        &format!("slots_{entity}"),
        &program(&(slots + "}"), entity),
        false,
    );
    let expected = ran.expect(&said).0;
    assert!(expected.contains(VALUES), "{expected}");

    for (name, place, built) in PLACES {
        let built: Vec<String> = (built.split(' '))
            .map(|instance| match entity {
                true => format!("top.{instance}"),
                false => instance.to_string(),
            })
            .collect();
        let ways: [Way; 5] = [
            ("after", false, |_| false),
            ("bare", true, |_| false),
            ("read", false, |port| port < 5),
            ("written", false, |port| port >= 5),
            ("partly", false, |port| port % 2 == 0),
        ];
        for (way, bare, declared) in ways {
            // Each way in an unlabelled loop and under a label, two elsewhere.
            let debug = way == "partly";
            if !(debug || way == "after" || matches!(name, "loop" | "label")) {
                continue;
            }
            let source = program(&place(&|at| pair(at, bare, declared)), entity);
            let case = format!("{name}_{way}_{entity}");
            let (said, ran) = run(&case, &source, debug);
            let (text, instances) = ran.unwrap_or_else(|| panic!("{case}: {said}"));
            assert_eq!(said, "", "{case}");
            assert_eq!(text, expected, "{case}");
            assert_eq!(instances, built, "{case}");
        }
    }
}

#[test]
fn a_test_connects_what_a_generate_declares() {
    each_place(false);
}

#[test]
fn so_does_an_entity() {
    each_place(true);
}

/// What the instances of a generate pass to each other, a signal of the
/// generate too, and an instance of the same name outside it.
#[test]
fn instances_of_a_generate_connect_to_each_other() {
    let parts = "module m;
entity Inc { a: integer in, y: integer out } impl Inc { y = a + 1; }
#[test] entity T {}
impl T {
    let x: [integer; 2] = [3, 4]; let y: [integer; 2]; let z: [integer; 2]; let w: integer;
";
    let source = format!(
        "{parts}
    let e: Inc; e.a = 10; w = e.y;
    for i in 0..1 {{ let e: Inc; let f: Inc; e.a = x[i]; f.a = e.y; y[i] = f.y; }}
    l: for i in 0..1 {{
        let e: Inc; let f: Inc; let s: integer;
        e.a = x[i] * 2; s = e.y; f.a = s; z[i] = f.y;
    }}
    process {{ await 1ns; print!(\"{{}} {{:?}} {{:?}}\", w, y, z); }}
}}"
    );
    let (said, ran) = run("chain", &source, false);
    assert!(ran.expect(&said).0.contains("11 [5, 6] [8, 10]\n"));
    assert_eq!(said, "");

    // With a statement that is no connection, the test's run in order.
    let source = format!(
        "{parts}
    for i in 0..1 {{ let e: Inc; e.a = x[i]; await 1ns; y[i] = e.y; }}
    for i in 0..1 {{ let s: integer = x[i]; let f: Inc = {{ .a = x[i] }}; z[i] = s; }}
    await 1ns;
    print!(\"{{:?}} {{:?}}\", y, z);
}}"
    );
    let (said, ran) = run("ordered", &source, false);
    assert!(ran.expect(&said).0.contains("[4, 5] [3, 4]\n"));
    assert_eq!(said, "");
}

const INC: &str = "module m;
use std::logic::*;
entity Inc { a: integer in, y: integer out } impl Inc { y = a + 1; }
entity Pad { a: Logic in, p: Logic inout } impl Pad { p = a; }
";

/// `body` in a test and in an entity, with what to connect to.
fn both(body: &str) -> [String; 2] {
    [
        format!(
            "{INC}#[test] entity T {{}}
impl T {{ let x: [integer; 2] = [3, 4]; let y: [integer; 2]; let n: [Logic; 2]; {body} }}"
        ),
        format!(
            "{INC}entity Top {{ x: [integer; 2] in, y: [integer; 2] out, n: [Logic; 2] inout }}
impl Top {{ {body} }}
#[test] entity T {{}}
impl T {{
    let x: [integer; 2] = [3, 4]; let y: [integer; 2]; let n: [Logic; 2];
    let top: Top = {{ .x = x, .y = y, .n = n }};
}}"
        ),
    ]
}

/// A port has one connection, in the declaration or after it.
#[test]
fn a_port_connected_twice_is_an_error() {
    let twice = [
        (
            "plain",
            "let e: Inc = { .a = x[0] }; e.a = x[1]; y[0] = e.y;",
            "e.a",
        ),
        (
            "slot",
            "let e: [Inc; 2]; for i in 0..1 { e[i] = Inc { .a = x[i] }; } e[1].a = x[0];",
            "e[1].a",
        ),
        (
            "declared",
            "for i in 0..1 { let e: Inc = { .a = x[i] }; e.a = x[1]; y[i] = e.y; }",
            "e_1.a",
        ),
        (
            "after",
            "s: for i in 0..1 { let e: Inc; e.a = x[i]; e.a = x[1]; y[i] = e.y; }",
            "s[1].e.a",
        ),
    ];
    for (name, body, port) in twice {
        for (source, path) in both(body).iter().zip(["T", "T.top"]) {
            let said = rejected(&format!("twice_{name}"), source);
            let expected = format!("`{path}.{port}` is driven by 2 conflicting sources");
            assert!(
                said.contains("E-P014") && said.contains(&expected),
                "{said}"
            );
        }
    }
}

/// An `inout` port shares its net only where its instance is built (#191).
#[test]
fn an_inout_port_connected_afterwards_is_an_error() {
    let after = [
        ("plain", "let io: Pad; io.p = n[0];", "io.p"),
        (
            "slot",
            "let io: [Pad; 2]; for i in 0..1 { io[i].p = n[i]; }",
            "io[1].p",
        ),
        (
            "generate",
            "for i in 0..1 { let io: Pad; io.p = n[i]; }",
            "io_1.p",
        ),
    ];
    for (name, body, port) in after {
        for source in both(body) {
            let said = rejected(&format!("inout_{name}"), &source);
            let expected = format!("inout port `{port}` is connected by assignment");
            assert!(
                said.contains("E-P003") && said.contains(&expected),
                "{said}"
            );
        }
    }
}

/// The instances of a generate are its own: neither another iteration nor
/// what is outside names one.
#[test]
fn an_instance_of_another_iteration_has_no_name() {
    let wrong = [
        (
            "built",
            "for i in 0..1 { let e: Inc; e_0.a = x[i]; }",
            "`e_0`",
        ),
        (
            "label",
            "s: for i in 0..1 { let e: Inc; s[1 - i].e.a = x[i]; }",
            "`s`",
        ),
        (
            "outside",
            "for i in 0..1 { let e: Inc; } e.a = x[0];",
            "`e`",
        ),
    ];
    for (name, body, what) in wrong {
        for source in both(body) {
            let said = rejected(&format!("other_{name}"), &source);
            let expected = format!("unknown value {what}");
            assert!(
                said.contains("E-P001") && said.contains(&expected),
                "{said}"
            );
        }
    }
}

#[test]
fn an_array_of_instances_in_a_generate_is_an_error() {
    let body = "for i in 0..0 { let e: [Inc; 2]; for j in 0..1 { e[j].a = x[j]; } }";
    for source in both(body) {
        let said = rejected("array", &source);
        assert!(said.contains("E-P017"), "{said}");
        assert!(
            said.contains("`e` is an array of instances in a generate"),
            "{said}"
        );
    }
}

/// An input that a generate connects, in one iteration at least, has no
/// warning, and one that it forgets
/// has: of each instance, for its own port.
#[test]
fn a_forgotten_port_is_still_a_warning() {
    for source in both("for i in 0..1 { let e: Inc; if i == 1 { e.a = x[i]; } y[i] = e.y; }") {
        let (said, ran) = run("connected", &source, false);
        assert!(ran.is_some() && !said.contains("W-P012"), "{said}");
    }
    for source in
        both("for i in 0..1 { let e: Inc; y[i] = e.y; } for i in 0..1 { let f: Inc; f.a = x[i]; }")
    {
        let (said, ran) = run("forgotten", &source, false);
        assert!(ran.is_some(), "{said}");
        assert_eq!(said.matches("W-P012").count(), 2, "{said}");
    }
}

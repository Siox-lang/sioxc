//! A connection between numbers of different ranges is an assignment (§3.26):
//! the value arrives whole, with its sign, and is checked against the range
//! of where it arrives. A test's variable on such a port was "no native
//! lowering"; between signals of as many bits `-3` arrived as `5` in silence.
#![cfg(feature = "llvm")]

use std::process::{Command, Output};

const TYPES: [(&str, i64, i64); 5] = [
    ("integer", i64::MIN, i64::MAX),
    ("integer<0..5>", 0, 5),
    ("integer<0..7>", 0, 7),
    ("integer<-4..3>", -4, 3),
    ("integer<-100..100>", -100, 100),
];
/// The same of `natural`, which has no negative numbers.
const NATURALS: [(&str, i64, i64); 4] = [
    ("natural", 0, i64::MAX),
    ("natural<0..5>", 0, 5),
    ("natural<0..7>", 0, 7),
    ("natural<0..200>", 0, 200),
];
const VALUES: [i64; 8] = [0, 3, 5, 7, -1, -3, -4, 20];

/// A way for a value to get from an `A` to a `B`: the entities, what the test
/// declares, how it gives the value and how it reads it again.
struct Way {
    name: &'static str,
    entities: &'static str,
    declared: &'static str,
    given: &'static str,
    read: &'static str,
    /// The narrower side of an `inout` checks what the other side drives.
    back: bool,
}

const fn way(
    name: &'static str,
    entities: &'static str,
    declared: &'static str,
    given: &'static str,
    read: &'static str,
) -> Way {
    Way {
        name,
        entities,
        declared,
        given,
        read,
        back: false,
    }
}

const THROUGH: &str = "let x: integer = 1; let z: integer; let e: E# = { .x = x, .z = z };";

const WAYS: [Way; 18] = [
    way(
        "test_to_port",
        "entity E# { p: B in, z: integer out } impl E# { z = p; }",
        "let p: A = 1; let z: integer; let e: E# = { .p = p, .z = z };",
        "p = V;",
        "z",
    ),
    way(
        "port_to_test",
        "entity E# { x: integer in, q: A out } impl E# { q = x; }",
        "let x: integer = 1; let q: B; let e: E# = { .x = x, .q = q };",
        "x = V;",
        "q",
    ),
    way(
        "to_a_port",
        "entity L# { p: B in, z: integer out } impl L# { z = p; }
         entity E# { x: integer in, z: integer out }
         impl E# { let s: A = 1; s = x; let l: L# = { .p = s, .z = z }; }",
        THROUGH,
        "x = V;",
        "z",
    ),
    way(
        "from_a_port",
        "entity L# { x: integer in, q: A out } impl L# { q = x; }
         entity E# { x: integer in, z: integer out }
         impl E# { let s: B; let l: L# = { .x = x, .q = s }; z = s; }",
        THROUGH,
        "x = V;",
        "z",
    ),
    way(
        "assigned",
        "entity E# { x: integer in, z: integer out }
         impl E# { let s: A = 1; let t: B; s = x; t = s; z = t; }",
        THROUGH,
        "x = V;",
        "z",
    ),
    way(
        "field_to_port",
        "entity E# { p: Pair<B> in, z: integer out } impl E# { z = p.v; }",
        "let p: Pair<A> = { .v = 1, .w = 1 }; let z: integer; let e: E# = { .p = p, .z = z };",
        "p.v = V;",
        "z",
    ),
    way(
        "field_from_port",
        "entity E# { x: integer in, q: Pair<A> out } impl E# { q.v = x; q.w = 1; }",
        "let x: integer = 1; let q: Pair<B>; let e: E# = { .x = x, .q = q };",
        "x = V;",
        "q.v",
    ),
    way(
        "field_between",
        "entity L# { p: Pair<B> in, z: integer out } impl L# { z = p.v; }
         entity E# { x: integer in, z: integer out }
         impl E# { let s: Pair<A> = { .v = 1, .w = 1 }; process { s.v = x; s.w = 1; }
                   let l: L# = { .p = s, .z = z }; }",
        THROUGH,
        "x = V;",
        "z",
    ),
    way(
        "elements_to_port",
        "entity E# { p: [B; 3] in, z: integer out } impl E# { z = p[1]; }",
        "let p: [A; 3] = [1, 1, 1]; let z: integer; let e: E# = { .p = p, .z = z };",
        "p[1] = V;",
        "z",
    ),
    way(
        "elements_from_port",
        "entity E# { x: integer in, q: [A; 3] out } impl E# { q[0] = 1; q[1] = x; q[2] = 1; }",
        "let x: integer = 1; let q: [B; 3]; let e: E# = { .x = x, .q = q };",
        "x = V;",
        "q[1]",
    ),
    way(
        "element_to_port",
        "entity E# { p: B in, z: integer out } impl E# { z = p; }",
        "let p: [A; 3] = [1, 1, 1]; let z: integer; let e: E# = { .p = p[1], .z = z };",
        "p[1] = V;",
        "z",
    ),
    way(
        "array_assigned",
        "entity E# { x: integer in, z: integer out }
         impl E# { let s: [A; 3] = [1, 1, 1]; let t: [B; 3];
                   process { s[0] = 1; s[1] = x; s[2] = 1; } t = s; z = t[1]; }",
        THROUGH,
        "x = V;",
        "z",
    ),
    way(
        "array_assigned_in_a_test",
        "",
        "let s: [A; 3] = [1, 1, 1]; let t: [B; 3];",
        "s[1] = V; await 0ns; t = s;",
        "t[1]",
    ),
    way(
        "structs_assigned",
        "entity E# { x: integer in, z: integer out }
         impl E# { let s: [Full<A>; 2]; let t: [Full<B>; 2];
                   process { s[0].v = 1; s[1].v = x; s[1].u = 9; s[1].w = 2; s[0].u = 7; }
                   t = s;
                   z = if t[1].u == 9 and t[0].u == 7 and t[1].w == 2 { t[1].v } else { 99 }; }",
        THROUGH,
        "x = V;",
        "z",
    ),
    way(
        "structs_to_a_port",
        "entity L# { p: Held<B> in, z: integer out }
         impl L# { z = if p.xs[1].u == 9 and p.xs[0].w == 3 { p.xs[1].v } else { 99 }; }
         entity E# { x: integer in, z: integer out }
         impl E# { let s: Held<A>; process { s.xs[1].v = x; s.xs[1].u = 9; s.xs[0].w = 3; }
                   let l: L# = { .p = s, .z = z }; }",
        THROUGH,
        "x = V;",
        "z",
    ),
    way(
        "structs_from_a_test",
        "entity E# { p: [Full<B>; 2] in, z: integer out }
         impl E# { z = if p[1].u == 9 and p[0].w == 3 { p[1].v } else { 99 }; }",
        "let s: [Full<A>; 2]; let z: integer; let e: E# = { .p = s, .z = z };",
        "s[1].v = V; s[1].u = 9; s[0].w = 3;",
        "z",
    ),
    way(
        "structs_in_a_test",
        "",
        "let s: [Full<A>; 2]; let t: [Full<B>; 2]; let z: integer;",
        "s[1].v = V; s[1].u = 9; s[0].w = 3; await 0ns; t = s; await 0ns;
         z = if t[1].u == 9 and t[0].w == 3 { t[1].v } else { 99 };",
        "z",
    ),
    Way {
        name: "inout",
        entities: "entity L# { p: B inout, x: integer in } impl L# { p = x; }
         entity E# { x: integer in, z: integer out }
         impl E# { let s: A; let l: L# = { .p = s, .x = x }; z = s; }",
        declared: THROUGH,
        given: "x = V;",
        read: "z",
        back: true,
    },
];

/// Every pair of types: the values both hold arrive as they are, and each
/// that only the first holds fails its test.
fn program(way: &Way, kernel: &str, types: &[(&str, i64, i64)]) -> String {
    let mut source = String::from(
        "module m;\nstruct Pair<T> { pub v: T, pub w: T }\n\
         struct Full<T> { pub v: T, pub u: unsigned<4>, pub w: T }\n\
         struct Held<T> { pub tag: Bit, pub xs: [Full<T>; 2] }\n",
    );
    for (a, (from, low, high)) in types.iter().enumerate() {
        for (b, (to, least, most)) in types.iter().enumerate() {
            let id = format!("{a}{b}");
            let typed = |text: &str, value: i64| {
                // Whole words: `A` and `B` are types, `V` the value.
                let mut out = String::new();
                let mut rest = text;
                while let Some(at) = rest.find(['A', 'B', 'V', '#']) {
                    let alone = |c: Option<char>| !c.is_some_and(|c| c.is_alphanumeric());
                    let word = alone(rest[..at].chars().next_back())
                        && alone(rest[at + 1..].chars().next());
                    out.push_str(&rest[..at]);
                    match &rest[at..=at] {
                        "#" => out.push_str(&id),
                        "A" if word => out.push_str(from),
                        "B" if word => out.push_str(to),
                        "V" if word => out.push_str(&value.to_string()),
                        other => out.push_str(other),
                    }
                    rest = &rest[at + 1..];
                }
                out + rest
            };
            source += &typed(way.entities, 0);
            let declared = typed(way.declared, 0);
            let (first, second) = match way.back {
                true => ((*least, *most), (*low, *high)),
                false => ((*low, *high), (*least, *most)),
            };
            let holds = |(low, high): (i64, i64), value| low <= value && value <= high;
            let given = VALUES.iter().filter(|value| holds(first, **value));
            let (good, bad): (Vec<i64>, Vec<i64>) = given.partition(|value| holds(second, **value));
            let read = way.read;
            source +=
                &format!("\n#[test] entity Good{id} {{}} impl Good{id} {{ {declared} process {{\n");
            for value in good {
                let given = typed(way.given, value);
                source += &format!("{given} await 1ns; assert_eq!({read}, {value});\n");
            }
            source += "} }\n";
            for (n, value) in bad.into_iter().enumerate() {
                let given = typed(way.given, value);
                source += &format!(
                    "#[should_fail] #[test] entity Bad{id}x{n} {{}} impl Bad{id}x{n} {{ {declared}
                     process {{ {given} await 1ns; print!(\"{value} came as {{}}\", {read}); }} }}\n"
                );
            }
        }
    }
    source.replace("integer", kernel)
}

/// Build a program's tests, with `options`, and run them.
fn run(name: &str, source: &str, options: &[&str]) -> (Output, Option<Output>) {
    let id = std::process::id();
    let dir = std::env::temp_dir().join(format!("siox_ranged_{name}{}_{id}", options.len()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("m.siox"), source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "m.siox", "-o", "m"])
        .args(options)
        .current_dir(&dir)
        .output()
        .unwrap();
    let ran = (built.status.success()).then(|| {
        Command::new(dir.join("m"))
            .current_dir(&dir)
            .output()
            .unwrap()
    });
    let _ = std::fs::remove_dir_all(&dir);
    (built, ran)
}

fn text(output: &Output) -> String {
    let [out, err] = [&output.stdout, &output.stderr].map(|bytes| String::from_utf8_lossy(bytes));
    format!("{out}{err}")
}

fn every_pair(options: &[&str]) {
    for way in &WAYS {
        for (kernel, types) in [("integer", &TYPES[..]), ("natural", &NATURALS[..])] {
            let mut options = options.to_vec();
            options.extend(["-A", "warnings"]);
            let name = format!("{}_{kernel}", way.name);
            let (built, ran) = run(&name, &program(way, kernel, types), &options);
            let ran = ran.unwrap_or_else(|| panic!("{name}: {}", text(&built)));
            assert!(ran.status.success(), "{name}: {}", text(&ran));
        }
    }
}

#[test]
fn a_value_arrives_whole_or_fails_its_test() {
    every_pair(&[]);
}

#[test]
fn so_it_does_in_a_debug_build() {
    every_pair(&["-g"]);
}

#[test]
fn the_failure_names_the_port_and_the_connection() {
    for (write, message, line) in [
        (
            "step = 9;",
            "`Tb.e.step` left its range 0..5 (it was 9)",
            "m.siox:8:",
        ),
        (
            "step = 5;",
            "`Tb.y` left its range 0..45 (it was 50)",
            "m.siox:8:",
        ),
        // The variable's own range, at its declaration.
        (
            "own = own + 3;",
            "`own` left its range 0..7 (it was 8)",
            "m.siox:9:",
        ),
        (
            "own = 6;",
            "`Tb.f.step` left its range 0..5 (it was 6)",
            "m.siox:10:",
        ),
    ] {
        let source = format!(
            "module m;
entity E {{ step: integer<0..5> in, y: integer<0..90> out }}
impl E {{ y = step * 10; }}
#[test] entity Tb {{}}
impl Tb {{
    let step: integer = 1;
    let y: integer<0..45>;
    let e: E = {{ .step = step, .y = y }};
    let own: integer<0..7> = 5;
    let f: E = {{ .step = own }};
    process {{ {write} await 1ns; print!(\"after\"); }}
}}
"
        );
        let (built, ran) = run("names", &source, &[]);
        let said = text(&ran.unwrap_or_else(|| panic!("{}", text(&built))));
        assert!(said.contains(message) && said.contains(line), "{said}");
        assert!(!said.contains("after"), "{said}");
    }
}

/// One variable on ports of several ranges, and a variable that one instance
/// drives and another reads.
#[test]
fn a_name_connects_several_ranges() {
    let source = "module m;
entity Out { x: integer in, q: integer<-4..3> out } impl Out { q = x; }
entity In { p: integer<-9..9> in, z: integer out } impl In { z = p * 2; }
entity Same { p: integer in, z: integer out } impl Same { z = p + 1; }
#[test] entity Tb {}
impl Tb {
    let x: integer = 1; let mid: integer; let a: integer; let b: integer;
    let o: Out = { .x = x, .q = mid };
    let i: In = { .p = mid, .z = a };
    let s: Same = { .p = mid, .z = b };
    let v: integer = 2; let c: integer; let d: integer;
    let j: In = { .p = v, .z = c };
    let t: Same = { .p = v, .z = d };
    process {
        x = -3; v = -7;
        await 1ns;
        print!(\"{} {} {} {} {}\", mid, a, b, c, d);
        v = 8 after 1ns;
        await 2ns;
        print!(\"{} {}\", c, d);
    }
}
";
    let (built, ran) = run("several", source, &[]);
    let said = text(&ran.unwrap_or_else(|| panic!("{}", text(&built))));
    assert!(said.contains("-3 -6 -2 -14 -6\n16 9\n"), "{said}");
}

#[test]
fn an_integer_is_no_natural_with_a_range_either() {
    for (port, own) in [
        ("natural", "integer<0..5>"),
        ("integer<0..5>", "natural"),
        ("Pair<natural>", "Pair<integer>"),
        ("Pair<Small>", "Pair<natural>"),
        ("[Small; 2]", "[natural; 2]"),
        ("Small", "natural"),
    ] {
        let source = format!(
            "module m;
struct Pair<T> {{ pub v: T }}
type Small = integer<0..5>;
entity E {{ p: {port} in }} impl E {{}}
#[test] entity Tb {{}}
impl Tb {{ let p: {own}; let e: E = {{ .p = p }}; process {{ await 1ns; }} }}
"
        );
        let (built, _) = run("natural", &source, &[]);
        let said = text(&built);
        assert!(
            said.contains("type mismatch on port"),
            "{port} {own}: {said}"
        );
    }
}

#[test]
fn nor_is_it_between_entities() {
    for direction in ["in", "inout"] {
        let source = format!(
            "module m;
type Small = integer<0..5>;
entity L {{ p: Small {direction}, z: integer out }} impl L {{ z = p; }}
entity E {{ n: natural in, z: integer out }}
impl E {{ let s: natural; s = n; let l: L = {{ .p = s, .z = z }}; }}
"
        );
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("siox_ranged_{direction}_{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("m.siox"), source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(["m.siox", "--emit", "ir"])
            .current_dir(&dir)
            .output()
            .unwrap();
        let said = text(&output);
        let wanted = "type mismatch on port `p`: the port is `integer` but `s` is `natural`";
        assert!(said.contains(wanted), "{direction}: {said}");
        assert!(said.contains("m.siox:5:"), "{direction}: {said}");
    }
}

/// An array of structs is one signal, whose numbers have ranges in it.
#[test]
fn an_array_of_structs_is_converted() {
    let wide = "Pair<integer>";
    let small = "Pair<integer<-4..3>>";
    for (name, entities, declared, read) in [
        (
            "assigned",
            format!("entity E {{ x: integer in, z: integer out }} impl E {{ let s: [{wide}; 2]; let t: [{small}; 2]; FILL t = s; z = t[1].v; }}"),
            "let z: integer; let e: E = { .x = x, .z = z };".to_string(),
            "z",
        ),
        (
            "nested",
            "entity E { x: integer in, z: integer out } impl E { let g: [[integer; 2]; 2]; let h: [[integer<-4..3>; 2]; 2]; process { g[0][0] = 0; g[0][1] = 1; g[1][0] = 2; g[1][1] = x; } h = g; z = h[1][1]; }".to_string(),
            "let z: integer; let e: E = { .x = x, .z = z };".to_string(),
            "z",
        ),
        (
            "between",
            format!("entity L {{ p: [{small}; 2] in, z: integer out }} impl L {{ z = p[1].v; }} entity E {{ x: integer in, z: integer out }} impl E {{ let s: [{wide}; 2]; FILL let l: L = {{ .p = s, .z = z }}; }}"),
            "let z: integer; let e: E = { .x = x, .z = z };".to_string(),
            "z",
        ),
        (
            "to_port",
            format!("entity E {{ p: [{small}; 2] in, z: integer out }} impl E {{ z = p[1].v; }}"),
            format!("let s: [{wide}; 2]; let z: integer; let e: E = {{ .p = s, .z = z }};"),
            "s[1].v = x; await 1ns; z",
        ),
        (
            "from_port",
            format!("entity E {{ x: integer in, s: [{wide}; 2] out }} impl E {{ FILL }}"),
            format!("let t: [{small}; 2]; let e: E = {{ .x = x, .s = t }};"),
            "t[1].v",
        ),
        (
            "in_a_test",
            String::new(),
            format!("let s: [{wide}; 2]; let t: [{small}; 2];"),
            "s[1].v = x; await 0ns; t = s; await 0ns; t[1].v",
        ),
    ] {
        let entities = entities.replace("FILL", "process { s[0].v = 1; s[1].v = x; s[1].w = '1'; }");
        let (steps, read) = read.rsplit_once(' ').unwrap_or(("", read));
        let source = format!(
            "module m;
struct Pair<T> {{ pub v: T, pub w: Bit }}
{entities}
#[test] entity Tb {{}}
impl Tb {{
    let x: integer = -2; {declared}
    process {{
        await 1ns; {steps} print!(\"{{}}\", {read});
        x = 3; await 1ns; {steps} print!(\"{{}}\", {read});
        x = 5; await 1ns; {steps} print!(\"came as {{}}\", {read});
    }}
}}
"
        );
        let (built, ran) = run(&format!("structs_{name}"), &source, &["-A", "warnings"]);
        let said = text(&ran.unwrap_or_else(|| panic!("{name}: {}", text(&built))));
        assert!(said.contains("-2\n3\n"), "{name}: {said}");
        assert!(!said.contains("came as 5") && !said.contains("came as -"), "{name}: {said}");
        assert!(said.contains("range -4..3"), "{name}: {said}");
    }
}

/// The codes of a vector beside the number stay with it.
#[test]
fn an_unknown_bit_goes_along() {
    let source = "module m;
struct Full<T> { pub v: T, pub u: unsigned<4> }
entity L { p: [Full<integer<-4..3>>; 2] in, u: unsigned<4> out }
impl L { let t: [Full<integer>; 2]; t = p; u = t[1].u; }
#[test] entity Tb {}
impl Tb {
    let s: [Full<integer>; 2]; let u: unsigned<4>; let l: L = { .p = s, .u = u };
    process {
        s[1].u = \"1X0Z\"; await 1ns;
        print!(\"{:?} {:?} {:?} {:?}\", u[3], u[2], u[1], u[0]);
    }
}
";
    let (built, ran) = run("codes", source, &[]);
    let said = text(&ran.unwrap_or_else(|| panic!("{}", text(&built))));
    assert!(said.contains("'1' 'X' '0' 'Z'"), "{said}");
}

/// Each element of a slice is converted, too, and a loop's write of one.
#[test]
fn a_slice_and_a_payload_are_converted() {
    let source = "module m;
entity E { p: [integer<0..5>; 2] in, t: (integer<0..5>, Bit) in, o: Option<integer<-4..3>> in, z: integer out }
impl E { process { z = p[0] + p[1] * 10 + t.0 * 100; match o { Some(x) => { z = p[0] + x * 1000; } None => {} } } }
#[test] entity Tb {}
impl Tb {
    let a: [integer; 4] = [1, 2, 3, 4]; let t: (integer, Bit) = (1, '0'); let o: Option<integer>; let z: integer;
    let e: E = { .p = a[1..2], .t = t, .o = o, .z = z };
    process {
        o = None; await 1ns; print!(\"{}\", z);
        for i in 0..3 { a[i] = i; }
        t = (3, '1'); await 1ns; print!(\"{}\", z);
        o = Some(-2); await 1ns; print!(\"{}\", z);
        a[2] = 7; await 1ns; print!(\"after\");
    }
}
";
    let (built, ran) = run("slice", source, &[]);
    let said = text(&ran.unwrap_or_else(|| panic!("{}", text(&built))));
    assert!(said.contains("132\n321\n-1999\n"), "{said}");
    assert!(
        said.contains("`Tb.e.p[1]` left its range 0..5 (it was 7)"),
        "{said}"
    );
}

/// A value of such a type in a test, on no port at all.
#[test]
fn a_struct_of_a_ranged_argument_has_an_initializer() {
    let source = "module m;
struct Pair<T> { pub v: T, pub w: T }
#[test] entity Tb {}
impl Tb {
    let p: Pair<integer<0..5>> = { .v = 1, .w = 2 };
    let q: Pair<integer> = { .v = -1, .w = 300 };
    process { p.v = 3; await 0ns; print!(\"{} {} {} {}\", p.v, p.w, q.v, q.w); p = { .v = 4, .w = 5 }; await 0ns; print!(\"{}\", p.w); }
}
";
    let (built, ran) = run("struct", source, &[]);
    let said = text(&ran.unwrap_or_else(|| panic!("{}", text(&built))));
    assert!(said.contains("3 2 -1 300\n5\n"), "{said}");
}

/// Each element of an array goes to a port of its own range, also where
/// another element, or none, converts.
#[test]
fn elements_are_connected_one_by_one() {
    let source = "module m;
entity P { a: integer<0..5> in, y: integer<0..50> out } impl P { y = a * 10; }
#[test] entity Tb {}
impl Tb {
  let xs: [integer<0..9>; 3] = [1, 2, 3]; let ys: [integer; 3]; let zs: [integer<0..30>; 2];
  let p: P = { .a = xs[0], .y = ys[0] };
  let q: P = { .a = xs[1], .y = ys[1] };
  let r: P; r.a = xs[2]; ys[2] = r.y;
  let s: [P; 2]; for i in 0..1 { s[i] = P { .a = xs[i], .y = zs[i] }; }
  process {
    await 1ns; print!(\"{} {} {} {} {}\", ys[0], ys[1], ys[2], zs[0], zs[1]);
    xs[1] = 3; xs[2] = 5; await 1ns; print!(\"{} {} {} {} {}\", ys[0], ys[1], ys[2], zs[0], zs[1]);
    BAD await 1ns; print!(\"came {} {} {} {} {}\", ys[0], ys[1], ys[2], zs[0], zs[1]);
  }
}
";
    for (bad, says) in [
        ("", "came 10 30 50 10 30"),
        ("xs[2] = 7;", "`Tb.r.a` left its range 0..5 (it was 7)"),
        ("xs[1] = 5;", "`Tb.zs[1]` left its range 0..30 (it was 50)"),
    ] {
        let (built, ran) = run("elements", &source.replace("BAD", bad), &["-A", "warnings"]);
        let said = text(&ran.unwrap_or_else(|| panic!("{}", text(&built))));
        assert!(said.contains("10 20 30 10 20\n10 30 50 10 30\n"), "{said}");
        assert!(said.contains(says), "{bad}: {said}");
    }
}

/// An input that a connection converts for and the net of the test beside it
/// stay one signal each, however their elements are named.
#[test]
fn a_converted_array_stays_whole() {
    let source = "module m;
struct F<T> { pub v: T, pub u: unsigned<4> }
entity P { p: F<integer<0..5>> in, y: integer out } impl P { y = p.v * 10 + integer(p.u); }
entity A { p: [F<integer<0..5>>; 2] in, y: integer out, q: [F<integer<0..5>>; 2] out } impl A { y = p[1].v * 10 + integer(p[0].u); q[0].v = p[1].v; q[1].u = p[0].u; }
#[test] entity Tb {}
impl Tb { let s: [F<integer>; 2]; let y: integer; let z: integer; let o: [F<integer<-9..99>>; 2];
  let p: P = { .p = s[1], .y = y }; let a: A = { .p = s, .y = z, .q = o };
  process { s[1].v = 4; s[0].u = 7; s[1].u = 2; await 1ns; print!(\"{} {} {} {}\", y, z, o[0].v, o[1].u); s[1].v = 9; await 1ns; print!(\"came {} {}\", y, z); } }
";
    let (built, ran) = run("whole", source, &["-A", "warnings"]);
    let said = text(&ran.unwrap_or_else(|| panic!("{}", text(&built))));
    assert!(said.contains("42 47 4 7\n"), "{said}");
    assert!(said.contains("outside declared range 0..5"), "{said}");
    let file = std::env::temp_dir().join(format!("siox_whole_{}.siox", std::process::id()));
    std::fs::write(&file, source).unwrap();
    let listed = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "--emit", "ir"])
        .arg(&file)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&file);
    let listed = text(&listed);
    for whole in ["Tb.a.p", "Tb.s#"] {
        assert!(listed.contains(&format!("signal {whole} : ")), "{listed}");
    }
}

/// A variable between two instances has its own range beside theirs, also
/// where it only observes.
#[test]
fn an_observing_variable_is_checked() {
    let source = "module m;
entity S { x: integer in, y: integer<0..20> out } impl S { y = x * 2; }
entity D { a: integer<0..9> in, y: integer out } impl D { y = a + 100; }
#[test] entity Tb {}
impl Tb { let x: integer = 1; let y: integer<-5..15>; let z: integer; let w: integer<0..20>; let zz: integer;
  let s: S = { .x = x, .y = y }; let d: D = { .a = y, .y = z };
  let s2: S = { .x = x, .y = w }; let d2: D = { .a = w, .y = zz };
  process { await 1ns; print!(\"{} {} {} {}\", y, z, w, zz); x = 4; await 1ns; print!(\"{} {} {} {}\", y, z, w, zz); BAD await 1ns; print!(\"came {} {}\", y, z); } }
";
    for (bad, says) in [
        ("", "came 8 108"),
        ("x = 6;", "`Tb.d2.a` left its range 0..9 (it was 12)"),
        ("x = 9;", "left its range"),
    ] {
        let (built, ran) = run("observes", &source.replace("BAD", bad), &["-A", "warnings"]);
        let said = text(&ran.unwrap_or_else(|| panic!("{}", text(&built))));
        assert!(said.contains("2 102 2 102\n8 108 8 108\n"), "{said}");
        assert!(said.contains(says), "{bad}: {said}");
    }
}

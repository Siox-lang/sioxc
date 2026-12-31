//! A struct whose numbers have ranges is assigned to one whose numbers have
//! others (language 3.26): each field is converted and checked, as a number
//! of its own is. A field that takes other bits had no native lowering.
#![cfg(feature = "cli")]

use std::process::Command;

const DECLARED: &str = "module m;
struct F<T> { pub v: T, pub u: unsigned<4>, pub w: T }
struct N<T> { pub a: Bit, pub f: F<T>, pub b: Bit }
enum Sum<T> { Nothing, One(T), Two(unsigned<4>, F<T>) }
";

/// How a value goes from `x` through a struct of `A` numbers to one of `B`,
/// and is read there: `declared` and `written`, which copies `s` to `t`.
struct Way {
    name: &'static str,
    declared: &'static str,
    fill: &'static str,
    copy: &'static str,
    /// Whether the copy is one of processes alone.
    local: bool,
    read: &'static str,
}

const WAYS: [Way; 11] = [
    Way {
        name: "whole",
        declared: "let s: F<A>; let t: F<B>;",
        fill: "s.v = x; s.u = 9; s.w = 2;",
        copy: "t = s;",
        local: false,
        read: "z = if t.u == 9 and t.w == 2 { t.v } else { 99 };",
    },
    Way {
        name: "from_an_element",
        declared: "let s: [F<A>; 2]; let t: F<B>;",
        fill: "s[0].v = 1; s[1].v = x; s[1].u = 9; s[1].w = 2;",
        copy: "t = s[1];",
        local: false,
        read: "z = if t.u == 9 and t.w == 2 { t.v } else { 99 };",
    },
    Way {
        name: "to_an_element",
        declared: "let s: F<A>; let t: [F<B>; 2];",
        fill: "s.v = x; s.u = 9; s.w = 2;",
        copy: "t[1] = s; t[0] = s;",
        local: false,
        read: "z = if t[1].u == 9 and t[0].w == 2 { t[1].v } else { 99 };",
    },
    Way {
        name: "between_elements",
        declared: "let s: [F<A>; 2]; let t: [F<B>; 2];",
        fill: "s[0].v = 1; s[1].v = x; s[1].u = 9; s[0].w = 2;",
        copy: "t[0] = s[0]; t[1] = s[1];",
        local: false,
        read: "z = if t[1].u == 9 and t[0].w == 2 and t[0].v == 1 { t[1].v } else { 99 };",
    },
    Way {
        name: "through_a_local",
        declared: "let s: [F<A>; 2]; let t: [F<B>; 2];",
        fill: "s[0].v = 1; s[1].v = x; s[1].u = 9; s[1].w = 2;",
        copy: "let l: F<B> = s[1]; t[1] = l;",
        local: true,
        read: "z = if t[1].u == 9 and t[1].w == 2 { t[1].v } else { 99 };",
    },
    Way {
        name: "at_a_run_time_index",
        declared: "let s: [F<A>; 2]; let t: F<B>; let i: integer = 1;",
        fill: "s[0].v = 1; s[1].v = x; s[1].u = 9; s[1].w = 2;",
        copy: "t = s[i];",
        local: false,
        read: "z = if t.u == 9 and t.w == 2 { t.v } else { 99 };",
    },
    Way {
        name: "nested",
        declared: "let s: N<A>; let t: N<B>;",
        fill: "s.a = '1'; s.f.v = x; s.f.u = 9; s.f.w = 2; s.b = '1';",
        copy: "t = s;",
        local: false,
        read: "z = if t.a == '1' and t.b == '1' and t.f.u == 9 and t.f.w == 2 { t.f.v } else { 99 };",
    },
    Way {
        name: "nested_elements",
        declared: "let s: [N<A>; 2]; let t: [N<B>; 2];",
        fill: "s[1].a = '1'; s[1].f.v = x; s[1].f.u = 9; s[1].f.w = 2; s[1].b = '1'; s[0].f.v = 1;",
        copy: "t[1] = s[1]; t[0] = s[0];",
        local: false,
        read: "z = if t[1].b == '1' and t[1].f.u == 9 and t[1].f.w == 2 and t[0].f.v == 1 { t[1].f.v } else { 99 };",
    },
    Way {
        name: "tuple",
        declared: "let s: (A, unsigned<4>, A); let t: (B, unsigned<4>, B);",
        fill: "s = (x, 9, 2);",
        copy: "t = s;",
        local: false,
        read: "z = if t.1 == 9 and t.2 == 2 { t.0 } else { 99 };",
    },
    Way {
        name: "option",
        declared: "let s: Option<A>; let t: Option<B>;",
        fill: "s = Some(x);",
        copy: "t = s;",
        local: false,
        read: "match t { Some(v) => { z = v; } None => { z = 99; } }",
    },
    Way {
        name: "sum",
        declared: "let s: [Sum<A>; 2]; let t: [Sum<B>; 2];",
        fill: "s[0] = Sum::One(1); s[1] = Sum::Two(9, F { .v = x, .u = 3, .w = 2 });",
        copy: "t[0] = s[0]; t[1] = s[1];",
        local: false,
        read: "match t[1] { Sum::Two(u, f) => { z = if u == 9 and f.u == 3 and f.w == 2 { f.v } else { 99 }; } _ => { z = 98; } }",
    },
];

/// What each way does in an entity, or in the test itself.
fn source(way: &Way, kernel: &str, from: &str, to: &str, in_a_test: bool) -> String {
    let of = |text: &str| {
        text.replace("<A>", &format!("<{from}>"))
            .replace("<B>", &format!("<{to}>"))
            .replace(
                "(A, unsigned<4>, A)",
                &format!("({from}, unsigned<4>, {from})"),
            )
            .replace("(B, unsigned<4>, B)", &format!("({to}, unsigned<4>, {to})"))
    };
    let (declared, fill, copy, read) = (of(way.declared), way.fill, of(way.copy), way.read);
    let steps = |step: &str| {
        format!("x = 4; {step} print!(\"got {{}}\", z); x = 5; {step} print!(\"got {{}}\", z); x = 7; {step} print!(\"got {{}}\", z);")
    };
    if in_a_test {
        // A local of the block each time. What is written is seen after a wait.
        let step = format!(
            "await 0ns; if x > 0 {{ {fill} await 0ns; {copy} await 0ns; {read} }} await 0ns;"
        );
        let steps = steps(&step);
        return format!(
            "{DECLARED}#[test] entity Tb {{}}
impl Tb {{ let x: {kernel}; let z: {kernel}; {declared} process {{ {steps} }} }}
"
        );
    }
    // The generated `match` stands in a process; the copy is concurrent where
    // it can be.
    let body = match way.local {
        true => format!("process {{ {fill} }} process {{ {copy} }}"),
        false => format!("process {{ {fill} }} {copy}"),
    };
    let steps = steps("await 1ns;");
    format!(
        "{DECLARED}entity E {{ x: {kernel} in, z: {kernel} out }}
impl E {{ {declared} {body} process {{ {read} }} }}
#[test] entity Tb {{}}
impl Tb {{ let x: {kernel} = 4; let z: {kernel}; let e: E = {{ .x = x, .z = z }}; process {{ {steps} }} }}
"
    )
}

fn every_way(options: &[&str]) {
    let mut wrong = String::new();
    for way in &WAYS {
        for kernel in ["integer", "natural"] {
            for (from, to) in [
                ("0..7", ""),
                ("", "0..5"),
                ("0..7", "0..9"),
                ("0..9", "0..5"),
            ] {
                for in_a_test in [false, true] {
                    let ty = |range: &str| match range {
                        "" => kernel.to_string(),
                        range => format!("{kernel}<{range}>"),
                    };
                    let source = source(way, kernel, &ty(from), &ty(to), in_a_test);
                    let said = run(way.name, &source, options);
                    let fits = to != "0..5";
                    let right = said.contains("got 4\ngot 5\n")
                        && said.contains("got 7") == fits
                        && fits != (said.contains("range 0..5"));
                    if !right {
                        wrong += &format!(
                            "{} {} -> {} {}: {said}\n",
                            way.name,
                            ty(from),
                            ty(to),
                            if in_a_test { "in a test" } else { "" }
                        );
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// What the compiler or, if it is content, the test says.
fn run(name: &str, source: &str, options: &[&str]) -> String {
    let id = std::process::id();
    let dir = std::env::temp_dir().join(format!("siox_structs_{name}{}_{id}", options.len()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("m.siox"), source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "m.siox", "-o", "m", "-A", "warnings"])
        .args(options)
        .current_dir(&dir)
        .output()
        .unwrap();
    let output = match built.status.success() {
        true => Command::new(dir.join("m"))
            .current_dir(&dir)
            .output()
            .unwrap(),
        false => built,
    };
    let _ = std::fs::remove_dir_all(&dir);
    let [out, err] = [&output.stdout, &output.stderr].map(|bytes| String::from_utf8_lossy(bytes));
    format!("{out}{err}")
}

#[test]
fn each_field_is_converted_and_checked() {
    every_way(&[]);
}

#[test]
fn so_it_is_in_a_debug_build() {
    every_way(&["-g"]);
}

/// The payload that the tag does not select is not read as one.
#[test]
fn an_empty_sum_arrives_empty() {
    let said = run(
        "empty",
        &format!(
            "{DECLARED}entity E {{ n: Bit in, z: integer out }}
impl E {{ let s: Option<integer>; let t: Option<integer<0..5>>;
    process {{ if n == '1' {{ s = None; }} else {{ s = Some(3); }} }} t = s;
    process {{ match t {{ Some(v) => {{ z = v; }} None => {{ z = 99; }} }} }} }}
#[test] entity Tb {{}}
impl Tb {{ let n: Bit = '0'; let z: integer; let e: E = {{ .n = n, .z = z }};
    process {{ await 1ns; print!(\"{{}}\", z); n = '1'; await 1ns; print!(\"{{}}\", z);
               n = '0'; await 1ns; print!(\"{{}}\", z); }} }}
"
        ),
        &[],
    );
    assert!(said.contains("3\n99\n3\n"), "{said}");
}

/// A split array's element (`tests/wire_bundles.rs`) keeps its codes.
#[test]
fn the_codes_beside_a_number_stay() {
    let said = run(
        "codes",
        &format!(
            "{DECLARED}entity E {{ x: natural in, u: unsigned<4> in, z: natural out, y: unsigned<4> out }}
impl E {{ let s: [F<natural<0..7>>; 2]; let t: F<natural>;
    process {{ s[1].v = x; s[1].u = u; }} t = s[1]; z = t.v; y = t.u; }}
#[test] entity Tb {{}}
impl Tb {{ let x: natural = 6; let u: unsigned<4> = \"1X0Z\"; let z: natural; let y: unsigned<4>;
    let e: E = {{ .x = x, .u = u, .z = z, .y = y }};
    process {{ await 1ns; print!(\"{{}} {{:?}} {{:?}} {{:?}} {{:?}}\", z, y[3], y[2], y[1], y[0]); }} }}
"
        ),
        &[],
    );
    assert!(said.contains("6 '1' 'X' '0' 'Z'"), "{said}");
}

/// The variants of a payload enum share their bits: what one holds is no
/// number of another, whose range it does not have to be in.
#[test]
fn only_the_payload_that_is_there_is_checked() {
    for kernel in ["integer", "natural"] {
        for (ty, own, place) in [
            ("P<R>", "P<R>", ""),
            ("[P<R>; 2]", "[P<R>; 2]", "[1]"),
            ("H<R>", "H<R>", ".s"),
            ("P<R>", "P<K>", ""),
        ] {
            let source = format!(
                "module m;
enum P<T> {{ One(T), Two(unsigned<4>), Three }}
struct H<T> {{ pub a: Bit, pub s: P<T> }}
entity L {{ p: {ty} in, y: unsigned<4> out }}
impl L {{ process {{ match p{place} {{ P::Two(v) => {{ y = v; }} _ => {{ y = 0; }} }} }} }}
entity E {{ u: unsigned<4> in, y: unsigned<4> out }}
impl E {{ let s: {own}; process {{ s{place} = P::Two(u); }} let l: L = {{ .p = s, .y = y }}; }}
#[test] entity Tb {{}}
impl Tb {{
    let u: unsigned<4> = 1; let y: unsigned<4>; let w: unsigned<4>; let x: K = 3; let t: {own};
    let e: E = {{ .u = u, .y = y }}; let l: L = {{ .p = t, .y = w }};
    process {{
        t{place} = P::Two(u); await 1ns; print!(\"got {{}} {{}}\", y, w);
        u = 15; await 1ns; t{place} = P::Two(u); await 1ns; print!(\"got {{}} {{}}\", y, w);
        t{place} = P::One(x); await 1ns; print!(\"got {{}}\", w);
        x = 7; await 0ns; t{place} = P::One(x); await 1ns; print!(\"after\");
    }}
}}
"
            )
            .replace("<R>", &format!("<{kernel}<0..5>>"))
            .replace("<K>", &format!("<{kernel}>"))
            .replace(": K ", &format!(": {kernel} "));
            let said = run("payload", &source, &[]);
            assert!(
                said.contains("got 1 1\ngot 15 15\ngot 0\n")
                    && said.contains("0..5")
                    && !said.contains("\nafter"),
                "{kernel} {own} -> {ty}: {said}"
            );
        }
    }
}

/// Nor where a port of another range, which has no zero, takes it.
#[test]
fn an_absent_payload_need_not_fit_the_port() {
    for (kernel, to, from) in [
        ("integer", "<3..7>", ""),
        ("natural", "<3..7>", ""),
        ("integer", "<3..7>", "<0..1>"),
        ("integer", "<3..7>", "<-9..9>"),
        ("natural", "", "<3..7>"),
    ] {
        let source = format!(
            "module m;
enum P<T> {{ Three, One(T), Two(unsigned<4>) }}
entity L {{ p: P<{kernel}{to}> in, y: unsigned<4> out }}
impl L {{ process {{ match p {{ P::Two(v) => {{ y = v; }} P::One(v) => {{ y = 8; }} _ => {{ y = 0; }} }} }} }}
entity E {{ u: unsigned<4> in, x: {kernel} in, y: unsigned<4> out }}
impl E {{ let s: P<{kernel}{from}>;
    process {{ if u == 0 {{ s = P::One(x); }} else {{ s = P::Two(u); }} }}
    let l: L = {{ .p = s, .y = y }}; }}
#[test] entity Tb {{}}
impl Tb {{
    let u: unsigned<4> = 1; let x: {kernel} = 5; let y: unsigned<4>; let w: unsigned<4>;
    let t: P<{kernel}{from}>;
    let e: E = {{ .u = u, .x = x, .y = y }}; let l: L = {{ .p = t, .y = w }};
    process {{
        await 1ns; print!(\"got {{}} {{}}\", y, w);
        t = P::Two(u); await 1ns; print!(\"got {{}} {{}}\", y, w);
        u = 15; await 1ns; t = P::Two(u); await 1ns; print!(\"got {{}} {{}}\", y, w);
        u = 0; t = P::One(x); await 1ns; print!(\"got {{}} {{}}\", y, w);
    }}
}}
"
        );
        let said = run("absent", &source, &[]);
        assert!(
            said.contains("got 1 0\ngot 1 1\ngot 15 15\n"),
            "{kernel}{from}: {said}"
        );
        // The payload that is there still has to fit.
        assert_eq!(
            said.contains("got 8 8\n"),
            from != "<0..1>",
            "{kernel}{from}: {said}"
        );
    }
}

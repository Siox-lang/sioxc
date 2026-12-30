//! Plain arrays of enums inside hardware, whatever field an element takes:
//! an enum of 3 values takes 2 bits, one
//! of 5 and `Logic` take 4, one of 17 takes 8. Every case says what each
//! element of its output is in terms of the elements of its inputs, so no case
//! depends on how the arrays are stored.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

type Elements = [usize; 8];

/// `E` in the source is the element type, `FIRST` its first value.
struct Case {
    items: &'static str,
    body: &'static str,
    expected: fn(&Elements, &Elements, usize) -> Elements,
}

const CASES: &[Case] = &[
    // Whole arrays, and elements one by one.
    Case {
        items: "",
        body: "y = a;",
        expected: |a, _, _| *a,
    },
    Case {
        items: "",
        body: "for k in 0..7 { y[k] = a[7 - k]; }",
        expected: |a, _, _| std::array::from_fn(|k| a[7 - k]),
    },
    // Slices, both ways, and of an array declared the other way.
    Case {
        items: "",
        body: "y[0..3] = a[4..7]; y[4..7] = b[3..0];",
        expected: |a, b, _| [a[4], a[5], a[6], a[7], b[3], b[2], b[1], b[0]],
    },
    Case {
        items: "",
        body: "let d: [E; 7..0]; d = a; y[0] = d[7]; y[1..4] = d[3..0]; y[5..7] = d[0..2];",
        expected: |a, _, _| [a[0], a[4], a[5], a[6], a[7], a[7], a[6], a[5]],
    },
    // Labels from below zero.
    Case {
        items: "",
        body: "let d: [E; -3..4]; d = a; y[0] = d[-3]; y[1] = d[integer(i) - 3]; \
               y[2..7] = d[-1..4];",
        expected: |a, _, i| [a[0], a[i], a[2], a[3], a[4], a[5], a[6], a[7]],
    },
    // Run-time reads and writes.
    Case {
        items: "",
        body: "y[0] = a[i]; y[1..7] = b[1..7];",
        expected: |a, b, i| with(b, 0, a[i]),
    },
    Case {
        items: "",
        body: "process { let t: [E; 8] = a; t[i] = b[0]; y = t; }",
        expected: |a, b, i| with(a, i, b[0]),
    },
    Case {
        items: "",
        body: "process { let t: [E; 8] = a; t[2] = t[i]; t[7] = b[0]; y = t; }",
        expected: |a, b, i| [a[0], a[1], a[i], a[3], a[4], a[5], a[6], b[0]],
    },
    // Array literals, constants and choices between whole arrays.
    Case {
        items: "const K: [E; 4] = [FIRST, FIRST, FIRST, FIRST];",
        body: "y[0..3] = K; y[4..7] = [a[0], FIRST, b[0], a[1]];",
        expected: |a, b, _| [0, 0, 0, 0, a[0], 0, b[0], a[1]],
    },
    Case {
        items: "",
        body: "y = if a[0] == FIRST { a } else { b };",
        expected: |a, b, _| if a[0] == 0 { *a } else { *b },
    },
    Case {
        items: "",
        body: "y[0] = if a == b { a[1] } else { b[1] }; y[1] = if a[2..3] != b[2..3] { a[1] } \
               else { b[1] }; y[2..7] = a[2..7];",
        expected: |a, b, _| {
            let first = if a == b { a[1] } else { b[1] };
            let second = if a[2..4] != b[2..4] { a[1] } else { b[1] };
            with(&with(a, 0, first), 1, second)
        },
    },
    // Fields of structs, and arrays of arrays.
    Case {
        items: "struct Pair { pub v: [E; 8], pub w: E }",
        body: "let p: Pair; p.v = a; p.w = b[0]; y[0] = p.w; y[1] = p.v[i]; y[2..7] = p.v[2..7];",
        expected: |a, b, i| with(&with(a, 0, b[0]), 1, a[i]),
    },
    Case {
        items: "",
        body: "let m: [[E; 8]; 2]; m[0] = a; m[1] = b; y[0..3] = m[1][0..3]; y[4] = m[0][i]; \
               y[5..7] = m[0][5..7];",
        expected: |a, b, i| [b[0], b[1], b[2], b[3], a[i], a[5], a[6], a[7]],
    },
    // Functions.
    Case {
        items: "fn turn(v: [E; 8]) -> [E; 8] { let r: [E; 8]; \
                for k in 0..7 { r[k] = v[7 - k]; } return r; }",
        body: "y = turn(a);",
        expected: |a, _, _| std::array::from_fn(|k| a[7 - k]),
    },
    Case {
        items: "fn swap(v: [E; 8]) -> [E; 8] { let r: [E; 8] = v; r[0..3] = v[4..7]; \
                r[7..4] = v[0..3]; return r; }",
        body: "y = swap(a);",
        expected: |a, _, _| [a[4], a[5], a[6], a[7], a[3], a[2], a[1], a[0]],
    },
    Case {
        items: "fn pick(v: [E; 8], k: unsigned<3>) -> E { return v[k]; }\n\
                fn last(v: [E]) -> E { return v[v::right]; }",
        body: "y[0] = pick(a, i); y[1] = last(a[2..5]); y[2..7] = b[2..7];",
        expected: |a, b, i| with(&with(b, 0, a[i]), 1, a[5]),
    },
    // Ports between entities, whole and in part.
    Case {
        items: "entity Pass { x: [E; 4] in, z: [E; 4] out }\nimpl Pass { z = x; }",
        body: "let t: [E; 4]; let p: Pass = { .x = a[2..5], .z = t }; \
               let q: Pass = { .x = b[7..4], .z = y[4..7] }; y[0..3] = t;",
        expected: |a, b, _| [a[2], a[3], a[4], a[5], b[7], b[6], b[5], b[4]],
    },
    Case {
        items: "entity One { x: E in, z: E out }\nimpl One { z = x; }",
        body: "for k in 0..7 { let s: One = { .x = a[7 - k], .z = y[k] }; }",
        expected: |a, _, _| std::array::from_fn(|k| a[7 - k]),
    },
    // Registers.
    Case {
        items: "",
        body: "let r: [E; 8] = [FIRST, FIRST, FIRST, FIRST, FIRST, FIRST, FIRST, FIRST]; \
               process { if clk::event and clk == '1' { r = a; r[i] = b[0]; } } y = r;",
        expected: |a, b, i| with(a, i, b[0]),
    },
    Case {
        items: "",
        body: "let r: [E; 8]; process { if clk::event and clk == '1' { r[0..3] = a[4..7]; \
               r[4] = a[0]; r[5..7] = b[2..0]; } } y = r;",
        expected: |a, b, _| [a[4], a[5], a[6], a[7], a[0], b[2], b[1], b[0]],
    },
];

/// Concatenations and strings, which hold logic values only.
const LOGIC_CASES: &[Case] = &[
    Case {
        items: "",
        body: "y = { a[0], a[1..3], b[4], b[5..7] };",
        expected: |a, b, _| [a[0], a[1], a[2], a[3], b[4], b[5], b[6], b[7]],
    },
    Case {
        items: "fn same(v: [E; 4]) -> [E; 4] { return v; }",
        body: "y[0..3] = same(\"1X0Z\"); y[4..7] = a[0..3];",
        expected: |a, _, _| [3, 1, 2, 4, a[0], a[1], a[2], a[3]],
    },
];

/// `elements` with `value` at `position`.
fn with(elements: &Elements, position: usize, value: usize) -> Elements {
    let mut changed = *elements;
    changed[position] = value;
    changed
}

/// The lines a testbench prints, without the quotes of its characters.
fn run(name: &str, source: &str) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("siox_fields_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(dir.join("test")),
    );
    assert!(
        compilation.succeeded(),
        "{name}: {} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = Command::new(dir.join("test")).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {text}");
    let lines = text.lines().filter_map(|line| line.strip_prefix("| "));
    lines.map(|line| line.replace('\'', "")).collect()
}

/// `name0: ty in, name1: ty in, ..` and its like.
fn eight(part: impl Fn(usize) -> String) -> String {
    (0..8).map(part).collect::<Vec<_>>().join(", ")
}

/// Runs `cases` with elements of `ty`, whose values are `values`.
fn check(ty: &str, declaration: &str, values: &str, cases: &[&Case]) {
    let values: Vec<char> = values.chars().collect();
    let mut source =
        format!("module fields;\nuse std::logic::*;\nuse std::bits::unsigned;\n{declaration}\n");
    let mut instances = String::new();
    let mut prints = String::new();
    for (number, case) in cases.iter().enumerate() {
        let typed = |text: &str| {
            let text = text.replace("FIRST", &format!("'{}'", values[0]));
            let words = text.split_inclusive(|c: char| !c.is_alphanumeric());
            let mut typed = String::new();
            for word in words {
                match word.strip_prefix('E') {
                    Some(rest) if !rest.starts_with(char::is_alphanumeric) => {
                        typed.push_str(ty);
                        typed.push_str(rest);
                    }
                    _ => typed.push_str(word),
                }
            }
            typed
        };
        source += &format!(
            "{}\nentity Case{number} {{ clk: Bit in, i: unsigned<3> in, {}, {}, {} }}\n\
             impl Case{number} {{ let a: [{ty}; 8]; let b: [{ty}; 8]; let y: [{ty}; 8];\n",
            typed(case.items),
            eight(|k| format!("a{k}: {ty} in")),
            eight(|k| format!("b{k}: {ty} in")),
            eight(|k| format!("y{k}: {ty} out")),
        );
        for k in 0..8 {
            source += &format!("a[{k}] = a{k}; b[{k}] = b{k}; y{k} = y[{k}];\n");
        }
        source += &format!("{}\n}}\n", typed(case.body));
        instances += &format!(
            "let {}: {ty};\nlet c{number}: Case{number} = {{ .clk = clk, .i = i, {}, {}, {} }};\n",
            eight(|k| format!("y{number}_{k}")).replace(", ", &format!(": {ty}; let ")),
            eight(|k| format!(".a{k} = a{k}")),
            eight(|k| format!(".b{k} = b{k}")),
            eight(|k| format!(".y{k} = y{number}_{k}")),
        );
        prints += &format!(
            "print!(\"| {}\", {});\n",
            "{}".repeat(8),
            eight(|k| format!("y{number}_{k}"))
        );
    }
    let mut expected = Vec::new();
    let mut steps = String::new();
    // Any fixed sequence of values will do.
    let mut seed = 7usize;
    let mut next = |below: usize| {
        seed = (seed * 1_103_515_245 + 12_345) % (1 << 31);
        (seed >> 12) % below
    };
    for _ in 0..6 {
        let a: Elements = std::array::from_fn(|_| next(values.len()));
        let b: Elements = std::array::from_fn(|_| next(values.len()));
        let i = next(8);
        for k in 0..8 {
            steps += &format!("a{k} = '{}'; b{k} = '{}'; ", values[a[k]], values[b[k]]);
        }
        steps += &format!(
            "i = unsigned<3>({i}); await 1ns; clk = '1'; await 1ns;\n{prints}clk = '0'; await 1ns;\n"
        );
        for case in cases {
            let elements = (case.expected)(&a, &b, i);
            expected.push(elements.iter().map(|&at| values[at]).collect::<String>());
        }
    }
    source += &format!(
        "#[test] entity Tb {{}}\nimpl Tb {{ let clk: Bit; let i: unsigned<3>;\nlet {}: {ty}; \
         let {}: {ty};\n{instances}run: process {{\n{steps}}}\n}}\n",
        eight(|k| format!("a{k}")).replace(", ", &format!(": {ty}; let ")),
        eight(|k| format!("b{k}")).replace(", ", &format!(": {ty}; let ")),
    );
    let printed = run(&ty.to_lowercase(), &source);
    assert_eq!(printed.len(), expected.len());
    for (at, (printed, expected)) in printed.iter().zip(&expected).enumerate() {
        let case = cases[at % cases.len()];
        assert_eq!(printed, expected, "{ty}: {} {}", case.items, case.body);
    }
}

fn every(groups: &[&'static [Case]]) -> Vec<&'static Case> {
    groups.iter().copied().flatten().collect()
}

#[test]
fn arrays_of_three_values() {
    check(
        "Three",
        "enum Three { 'a', 'b', 'c' }",
        "abc",
        &every(&[CASES]),
    );
}

#[test]
fn arrays_of_five_values() {
    check(
        "Five",
        "enum Five { 'a', 'b', 'c', 'd', 'e' }",
        "abcde",
        &every(&[CASES]),
    );
}

#[test]
fn arrays_of_seventeen_values() {
    check(
        "Many",
        "enum Many { 'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', \
         'p', 'q' }",
        "abcdefghijklmnopq",
        &every(&[CASES]),
    );
}

#[test]
fn arrays_of_logic() {
    check("Logic", "", "UX01ZWLH-", &every(&[CASES, LOGIC_CASES]));
}

/// Two drivers of an array are resolved element by element: one that lets an
/// element go leaves it to the other, two that disagree give `'X'`.
#[test]
fn drivers_are_resolved_per_element() {
    let source = "module resolve; use std::logic::{Bit, Logic};
        entity Two { p: Logic in, q: Logic in, s: Bit in, y0: Logic out, y1: Logic out,
                     y2: Logic out, y3: Logic out }
        impl Two {
          let a: [Logic; 4]; let b: [Logic; 4]; let y: [Logic; 4];
          a[0] = p; a[1] = 'Z'; a[2] = p; a[3] = p;
          b[0] = q; b[1] = q; b[2] = 'Z'; b[3] = p;
          first: process { y = a; }
          second: process { if s == '1' { y = b; } else { y = \"ZZZZ\"; } }
          y0 = y[0]; y1 = y[1]; y2 = y[2]; y3 = y[3];
        }
        #[test] entity Tb {}
        impl Tb {
          let p: Logic; let q: Logic; let s: Bit; let y0: Logic; let y1: Logic; let y2: Logic;
          let y3: Logic;
          let d: Two = { .p = p, .q = q, .s = s, .y0 = y0, .y1 = y1, .y2 = y2, .y3 = y3 };
          run: process {
            p = '0'; q = '1'; s = '1'; await 1ns; print!(\"| {}{}{}{}\", y0, y1, y2, y3);
            s = '0'; await 1ns; print!(\"| {}{}{}{}\", y0, y1, y2, y3);
            p = '1'; s = '1'; await 1ns; print!(\"| {}{}{}{}\", y0, y1, y2, y3);
          }
        }";
    assert_eq!(run("resolve", source), ["X100", "0Z00", "1111"]);
}

/// An event on an element is one of that element, not of its neighbours.
#[test]
fn an_event_is_of_its_element() {
    let source = "module events; use std::bits::unsigned; enum Five { 'a', 'b', 'c', 'd', 'e' }
        entity Count { p: Five in, q: Five in, n: unsigned<8> out, m: unsigned<8> out }
        impl Count {
          let v: [Five; 4]; let c: unsigned<8> = 0; let d: unsigned<8> = 0;
          v[0] = p; v[1] = q; v[2] = p; v[3] = 'e';
          process { if v[1]::event { c = c + 1; } }
          process { if v[2]::event and v[2] == 'c' { d = d + 1; } }
          n = c; m = d;
        }
        #[test] entity Tb {}
        impl Tb {
          let p: Five; let q: Five; let n: unsigned<8>; let m: unsigned<8>;
          let e: Count = { .p = p, .q = q, .n = n, .m = m };
          run: process {
            await 1ns; p = 'b'; await 1ns; p = 'c'; await 1ns; print!(\"| {} {}\", n, m);
            q = 'd'; await 1ns; q = 'e'; await 1ns; q = 'e'; await 1ns; print!(\"| {} {}\", n, m);
          }
        }";
    assert_eq!(run("events", source), ["0 1", "2 1"]);
}

/// A table of rows gives a register its values, whatever numbers the source
/// gives those.
#[test]
fn a_table_of_numbered_values_starts_a_register() {
    let source = "module table; use std::logic::Bit; enum Kind { P = 9, Q = 2, R = 5, S = 1 }
        const K: [[Kind; 3]; 2] = [[Kind::S, Kind::P, Kind::R], [Kind::P, Kind::S, Kind::Q]];
        entity Rows { clk: Bit in, p: Kind out, q: Kind out, r: Kind out, s: Kind out }
        impl Rows {
          let m: [[Kind; 3]; 2] = K;
          process { if clk::event and clk == '1' { m[1][0] = Kind::Q; } }
          p = m[0][1]; q = m[1][2]; r = m[0][2]; s = m[1][0];
        }
        #[test] entity Tb {}
        impl Tb {
          let clk: Bit; let p: Kind; let q: Kind; let r: Kind; let s: Kind;
          let e: Rows = { .clk = clk, .p = p, .q = q, .r = r, .s = s };
          run: process {
            await 1ns; print!(\"| {} {} {} {}\", p, q, r, s);
            clk = '1'; await 1ns; print!(\"| {} {} {} {}\", p, q, r, s);
          }
        }";
    assert_eq!(run("table", source), ["P Q R P", "P Q R Q"]);
}

/// Vectors and arrays of their element type turn into each other, and a
/// concatenation takes an array apart by its elements.
#[test]
fn arrays_meet_vectors() {
    let source = "module meet; use std::logic::{Bit, Logic, ClockLike}; use std::bits::unsigned;
        entity Meet { clk: Bit in, u: unsigned<4> in, o: unsigned<4> out, z: unsigned<4> out,
                      a0: Logic out, b3: Logic out, e1: Logic out, x: Logic out, y: Logic out,
                      p: Logic out, q: Logic out }
        impl Meet {
          let a: [Logic; 4]; let b: [Logic; 4]; let c: [Logic; 2]; let d: [Logic; 4];
          let e: [Logic; 4];
          a = [Logic](u); b = [Logic; 4](u); o = unsigned(a); z = unsigned(b);
          c[0] = a[0]; c[1] = a[1]; { x, y } = c;
          process { if clk.rising() { { p, q } = c; d = [Logic](u); e = d; } }
          a0 = a[0]; b3 = b[3]; e1 = d[1];
        }
        #[test] entity Tb {}
        impl Tb {
          let clk: Bit; let u: unsigned<4>; let o: unsigned<4>; let z: unsigned<4>;
          let a0: Logic; let b3: Logic; let e1: Logic; let x: Logic; let y: Logic; let p: Logic;
          let q: Logic;
          let m: Meet = { .clk = clk, .u = u, .o = o, .z = z, .a0 = a0, .b3 = b3, .e1 = e1,
                          .x = x, .y = y, .p = p, .q = q };
          run: process {
            u = \"Z10X\"; await 1ns; clk = '1'; await 1ns;
            print!(\"| {}{}{} {}{} {}{} {}{}\", a0, b3, e1, o[3], z[0], x, y, p, q);
            u = 6; clk = '0'; await 1ns; clk = '1'; await 1ns;
            print!(\"| {}{}{} {} {} {}{} {}{}\", a0, b3, e1, o, z, x, y, p, q);
          }
        }";
    assert_eq!(run("meet", source), ["ZX1 ZX Z1 Z1", "001 6 6 01 01"]);
}

/// `{ c[1], c[0] } = c` swaps: the value is taken once, before any part is
/// written. (NVC 1.23.1 gives `ZZ` for `(c(1), c(0)) := c`, against the
/// standard, so `tests/mirror/logic_split` leaves this one out.)
#[test]
fn a_split_takes_its_value_once() {
    let source = "module once; use std::logic::Logic; use std::bits::unsigned;
        #[test] entity Tb {}
        impl Tb {
          let s: [Logic; 2] = \"ZX\";
          run: process {
            let c: [Logic; 2] = \"ZX\"; let h: unsigned<4> = 10; let l: unsigned<4> = 5;
            { c[1], c[0] } = c; { h, l } = { l, h }; { s[1], s[0] } = s;
            await 1ns;
            print!(\"| {} {} {} {}\", c, h, l, s);
          }
        }";
    assert_eq!(run("once", source), ["XZ 5 10 XZ"]);
}

//! An array of an enum's values shares one register, each element in a field of
//! it, or has a signal for each element.
//! Its elements, its parts, what it prints and its waves are those of an array
//! either way. Each expected line is worked out here from the elements, never
//! from another form of the same design.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;
use std::process::Command;

/// A directory with the test executable `test` of `source`.
fn build(name: &str, source: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_arrays_{name}_{}", std::process::id()));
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
    dir
}

/// The lines the testbench prints, without the quotes of its characters.
fn run(name: &str, source: &str) -> Vec<String> {
    let dir = build(name, source);
    let output = Command::new(dir.join("test")).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {text}");
    let lines = text.lines().filter_map(|line| line.strip_prefix("| "));
    lines.map(|line| line.replace('\'', "")).collect()
}

const VALUE: &str = "11010010";

/// The elements of [`VALUE`] at `labels`.
fn at(labels: &[usize]) -> String {
    let element = |&label: &usize| VALUE.as_bytes()[label] as char;
    labels.iter().map(element).collect()
}

/// A slice written either way takes its elements in the order written, of a
/// vector of either direction and of an array; a part written so fills them in
/// that order.
#[test]
fn slices_run_in_the_direction_they_are_written() {
    for (form, whole, half) in [
        ("descending", "W<8>", "W<0..3>"),
        ("ascending", "W<0..7>", "W<0..3>"),
        ("array", "[Bit; 8]", "[Bit; 4]"),
    ] {
        let printed = run(
            form,
            &format!(
                r#"module g;
use std::logic::Bit;
#[vector] struct W([Bit]);
entity E {{ a: {whole} in, up: {half} out, down: {half} out, y: {whole} out, z: {whole} out }}
impl E {{
    up = a[2..5]; down = a[5..2];
    y[0..3] = a[7..4]; y[7..4] = a[0..3];
    z[7..4] = a[7..4]; z[0..3] = a[0..3];
}}
#[test] entity T {{}}
impl T {{
    let a: {whole}; let up: {half}; let down: {half}; let y: {whole}; let z: {whole};
    let e: E = {{ .a = a, .up = up, .down = down, .y = y, .z = z }};
    run: process {{
        {set} await 1ns;
        print!("| {{}}{{}}{{}}{{}} {{}}{{}}{{}}{{}}", up[0], up[1], up[2], up[3], down[0], down[1], down[2], down[3]);
        print!("| {{}}{{}}{{}}{{}}{{}}{{}}{{}}{{}}", y[0], y[1], y[2], y[3], y[4], y[5], y[6], y[7]);
        print!("| {{}}{{}}{{}}{{}}{{}}{{}}{{}}{{}}", z[0], z[1], z[2], z[3], z[4], z[5], z[6], z[7]);
    }}
}}
"#,
                set = (VALUE.chars().enumerate())
                    .map(|(label, bit)| format!("a[{label}] = '{bit}'; "))
                    .collect::<String>(),
            ),
        );
        let expected = [
            format!("{} {}", at(&[2, 3, 4, 5]), at(&[5, 4, 3, 2])),
            at(&[7, 6, 5, 4, 3, 2, 1, 0]),
            at(&[0, 1, 2, 3, 4, 5, 6, 7]),
        ];
        assert_eq!(printed, expected, "{whole}");
    }
}

/// A loop whose bounds are read from a port writes every element it names.
#[test]
fn a_loop_over_a_ports_range_writes_every_element() {
    for (form, vector) in [("loop_array", "[Bit; 8]"), ("loop_vector", "W<8>")] {
        let printed = run(
            form,
            &format!(
                r#"module g;
use std::logic::Bit;
#[vector] struct W([Bit]);
entity E {{ a: {vector} in, y: {vector} out, z: {vector} out }}
impl E {{
    for k in a::low..a::high {{ y[k] = a[k]; }}
    process {{ for k in a::low..a::high {{ z[k] = not a[k]; }} }}
}}
#[test] entity T {{}}
impl T {{
    let a: {vector}; let y: {vector}; let z: {vector};
    let e: E = {{ .a = a, .y = y, .z = z }};
    run: process {{
        a[0] = '1'; a[1] = '1'; a[3] = '1'; a[6] = '1'; await 1ns;
        print!("| {{}}{{}}{{}}{{}}{{}}{{}}{{}}{{}}", y[0], y[1], y[2], y[3], y[4], y[5], y[6], y[7]);
        print!("| {{}}{{}}{{}}{{}}{{}}{{}}{{}}{{}}", z[0], z[1], z[2], z[3], z[4], z[5], z[6], z[7]);
    }}
}}
"#
            ),
        );
        let not: String = (VALUE.chars())
            .map(|bit| if bit == '1' { '0' } else { '1' })
            .collect();
        assert_eq!(printed, [VALUE.to_string(), not], "{vector}");
    }
}

/// `Bool`, an enum whose `'1'` comes first and one that numbers its variants
/// keep them through storage: a default, a literal, a constant or a runtime
/// index, a comparison, in hardware and in the testbench.
#[test]
fn elements_are_the_variants_of_their_enum() {
    let printed = run(
        "variants",
        r#"module g;
use std::logic::{Bit, ClockLike};
enum Inv { '1', '0' }
enum Dir { Up = 1, Down = 0 }
entity E { clk: Bit in, i: integer<0..2> in, b: [Bool; 3] out, v: [Inv; 3] out, d: [Dir; 3] out,
    read: Inv out, same: Bool out }
impl E {
    b = [true, false, true]; v = ['1', '0', '0'];
    process { if clk.rising() { d[i] = Dir::Down; } }
    read = v[i]; same = v[i] == '1';
}
#[test] entity T {}
impl T {
    let clk: Bit; let i: integer<0..2>; let b: [Bool; 3]; let v: [Inv; 3]; let d: [Dir; 3];
    let read: Inv; let same: Bool;
    let e: E = { .clk = clk, .i = i, .b = b, .v = v, .d = d, .read = read, .same = same };
    run: process {
        let x: [Inv; 3] = ['0', '1', '0']; let y: [Dir; 2]; let z: [Bool; 2];
        await 1ns;
        print!("| {} {} {}", b[0], b[1], b[2]);
        print!("| {}{}{} {} {}", v[0], v[1], v[2], read, same);
        print!("| {} {} {}", d[0], d[1], d[2]);
        i = 2; clk = '1'; await 1ns;
        print!("| {} {} {} {} {}", d[0], d[1], d[2], read, same);
        y[1] = Dir::Down; z[0] = x[1] == '1';
        print!("| {}{}{} {} {} {} {}", x[0], x[1], x[2], y[0], y[1], z[0], z[1]);
    }
}
"#,
    );
    let expected = [
        "true false true",
        "100 1 true",
        "Up Up Up",
        "Up Up Down 0 false",
        "010 Up Down true false",
    ];
    assert_eq!(printed, expected);
}

/// A constant table keeps its elements wherever it is read: whole, by row, by
/// element, in a struct, from a function, and as what a register starts at.
#[test]
fn constants_hold_the_elements_written() {
    let printed = run(
        "constants",
        r#"module g;
use std::logic::{Bit, ClockLike};
struct P { pub v: [Bit; 4], pub w: Bit }
fn fill() -> [Bit; 70] { let r: [Bit; 70]; r[0] = '1'; for k in 63..66 { r[k] = '1'; } return r; }
fn only(n: integer) -> [Bool; 3] { let r: [Bool; 3]; for k in 0..2 { r[k] = k == n; } return r; }
fn make() -> P { return { .v = ['0', '1', '1', '1'], .w = '1' }; }
const ROWS: [[Bit; 4]; 2] = [['1', '0', '1', '1'], ['0', '1', '1', '0']];
const ONE: P = { .v = ['1', '0', '0', '1'], .w = '1' };
const MADE: P = make();
const WIDE: [Bit; 70] = fill();
const PICK: [Bool; 3] = only(1);
const N: integer = if PICK[1] { 3 } else { 5 };
entity E { i: integer<0..3> in, n: [Bit; N] out, rows: [[Bit; 4]; 2] out, row: [Bit; 4] out, p: P out,
    made: [Bit; 4] out, e: [Bit; 5] out, pick: [Bool; 3] out }
impl E {
    let r: [[Bit; 4]; 2] = ROWS; let s: P = ONE; let w: [Bit; 70] = WIDE; let k: [Bool; 3] = PICK;
    rows = r; p = s; pick = k; row = ROWS[1]; made = MADE.v; n = [WIDE[0], WIDE[1], MADE.w];
    e = [ROWS[0][1], ROWS[0][i], ONE.v[3], w[66], w[67]];
}
#[test] entity T {}
impl T {
    let i: integer<0..3> = 2; let n: [Bit; N]; let rows: [[Bit; 4]; 2]; let row: [Bit; 4]; let p: P;
    let made: [Bit; 4]; let e: [Bit; 5]; let pick: [Bool; 3];
    let dut: E = { .i = i, .n = n, .rows = rows, .row = row, .p = p, .made = made, .e = e, .pick = pick };
    run: process {
        await 1ns;
        print!("| {} {} {} {} {}", rows[0], rows[1], row, p.v, p.w);
        print!("| {} {} {} {} {} {}", made, n, e, pick[0], pick[1], pick[2]);
    }
}
"#,
    );
    let expected = ["1011 0110 0110 1001 1", "0111 101 01110 false true false"];
    assert_eq!(printed, expected);
}

/// An array of another range connects to a port, or is assigned, by position;
/// a part given to a function is an array from zero.
#[test]
fn arrays_meet_by_position() {
    let printed = run(
        "positions",
        r#"module g;
use std::logic::Bit;
fn places(x: [Bit; 4]) -> integer {
    let n: integer = 0;
    for k in 0..3 { if x[k] == '1' { n = n * 10 + k + 1; } }
    return n;
}
entity Child { x: [Bit; 7..0] in, first: Bit out }
impl Child { first = x[7]; }
entity E { a: [Bit; 8] in, d: [Bit; 7..0] out, first: Bit out, up: integer out, down: integer out }
impl E {
    let c: Child = { .x = a, .first = first }; d = a;
    up = places(a[4..7]); down = places(a[7..4]);
}
#[test] entity T {}
impl T {
    let a: [Bit; 8] = "10010100"; let d: [Bit; 7..0]; let first: Bit; let up: integer; let down: integer;
    let e: E = { .a = a, .d = d, .first = first, .up = up, .down = down };
    run: process {
        await 1ns;
        print!("| {} {}{}{} {} {}", first, d[7], d[6], d[4], up, down);
        print!("| {} {}", places(a[4..7]), places(a[7..4]));
    }
}
"#,
    );
    // a[4..7] is 0100: its second element is set, the third counted from a[7].
    assert_eq!(printed, ["1 101 2 3", "2 3"]);
}

/// The VCD the test executable in `dir` writes.
fn wave(dir: PathBuf) -> String {
    let wave = dir.join("waves.vcd");
    let status = Command::new(dir.join("test")).arg("-o").arg(&wave).output();
    assert!(status.unwrap().status.success());
    let text = std::fs::read_to_string(wave).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    text
}

/// The changes of the one variable of `text` declared as `kind width .. name`.
fn changes(text: &str, declared: &str, name: &str) -> Vec<String> {
    let lines = || text.lines().filter(|line| line.starts_with('$'));
    let named = format!(" {name} $end");
    let mut found = lines().filter(|line| line.starts_with(declared) && line.ends_with(&named));
    let (Some(line), None) = (found.next(), found.next()) else {
        panic!("not one {declared} {name}: {text}");
    };
    let id = line.split_whitespace().nth(3).unwrap();
    let values = text.lines().filter_map(|line| {
        // `0v1`, `1v1` and `sA v1`, not `0v11` or `sA v11`.
        let (value, of) = line.split_once(' ').unwrap_or(line.split_at_checked(1)?);
        (of == id && !line.starts_with('$')).then(|| value.trim_start_matches('s').to_string())
    });
    values.collect()
}

/// A waveform shows each element as a signal of its own, under its label, by
/// its variant's name.
#[test]
fn waveforms_show_the_elements() {
    let dir = build(
        "waves",
        r#"module g;
use std::logic::Bit;
enum Dir { Up = 1, Down = 0 }
entity E { a: [Bit; 4] in, b: [Bool; 2] out, d: [Dir; 1..0] out }
impl E { b[0] = a[0] == '1'; b[1] = a[1] == '1'; d[1] = Dir::Up; d[0] = Dir::Down; }
#[test] entity T {}
impl T {
    let a: [Bit; 4]; let b: [Bool; 2]; let d: [Dir; 1..0];
    let e: E = { .a = a, .b = b, .d = d };
    run: process { await 1ns; a = "0111"; await 1ns; }
}
"#,
    );
    let text = wave(dir);
    let changes = |declared: &str, name: &str| changes(&text, declared, name);
    assert_eq!(changes("$var wire 1", "a[0]"), ["0"]);
    assert_eq!(changes("$var wire 1", "a[3]"), ["0", "1"]);
    assert_eq!(changes("$var string 1", "b[0]"), ["false"]);
    assert_eq!(changes("$var string 1", "b[1]"), ["false", "true"]);
    assert_eq!(changes("$var string 1", "d[1]"), ["Up"]);
    assert_eq!(changes("$var string 1", "d[0]"), ["Down"]);
}

/// An array prints as a list of its elements, however it is stored. Only
/// characters run together, as a vector's do.
#[test]
fn arrays_print_as_lists() {
    let source = "module p;\nuse std::logic::Bit;\n\
         enum Dir { Up = 1, Down = 0 }\n\
         entity E { a: [Bool; 3] in, y: [Bool; 3] out }\n\
         impl E { for i in 0..2 { y[i] = not a[i]; } }\n\
         #[test] entity Tb {}\n\
         impl Tb {\n\
         \x20   let a: [Bool; 3]; let y: [Bool; 3]; let e: E = { .a = a, .y = y };\n\
         \x20   check: process {\n\
         \x20       a = [true, false, true]; await 1ns;\n\
         \x20       let d: [Dir; 2] = [Dir::Up, Dir::Down]; let t: [Bit; 3] = \"101\";\n\
         \x20       let m: [[Bool; 2]; 2] = [[true, false], [false, true]];\n\
         \x20       print!(\"| {} {:?}\", a, a); print!(\"| {}\", y); print!(\"| {} {:?}\", d, d);\n\
         \x20       print!(\"| {} {:?}\", t, t); print!(\"| {}\", m); print!(\"| {:>8}\", d);\n\
         \x20   }\n\
         }\n";
    let expected = [
        "[true, false, true] [true, false, true]",
        "[false, true, false]",
        "[Up, Down] [Up, Down]",
        "101 101",
        "[[true, false], [false, true]]",
        "[Up, Down]",
    ];
    assert_eq!(run("lists", source), expected);
}

/// A number an enum gives its variant sizes an array, a vector and an entity.
#[test]
fn numbers_of_variants_are_sizes() {
    let source = "module p;\nuse std::logic::Bit;\nuse std::bits::unsigned;\n\
         enum Three { A = 10, B = 20, C }\n\
         enum Signed { L = -3, M, H = 6 }\n\
         const SIZE: integer = integer(Three::C);\n\
         const MIDDLE: Three = Three::B;\n\
         const SUM: integer = integer(MIDDLE) + integer(Signed::M);\n\
         entity E<W: integer> { y: [Bit; SIZE] out, z: unsigned<W> out }\n\
         impl<W: integer> E<W> {\n\
         \x20   for i in 0..SIZE-1 { y[i] = if i == integer(Three::A) { '1' } else { '0' }; }\n\
         \x20   z = W;\n\
         }\n\
         #[test] entity Tb {}\n\
         impl Tb {\n\
         \x20   let y: [Bit; SIZE]; let z: unsigned<SUM>; let e: E<SUM> = { .y = y, .z = z };\n\
         \x20   check: process {\n\
         \x20       let t: [Bit; integer(Three::B)];\n\
         \x20       await 1ns; print!(\"| {} {} {} {}\", y, z, SIZE, t::length);\n\
         \x20   }\n\
         }\n";
    assert_eq!(run("sizes", source), ["000000000010000000000 18 21 20"]);
}

/// An enum is stored by its count of values. The numbers the source gives them
/// show only where it asks for a number, in hardware and in a testbench.
#[test]
fn numbers_with_gaps_come_back() {
    let source = "module p;\nuse std::logic::Bit;\n\
         enum Two { A = 0, B = 200 }\n\
         enum Three { A = 10, B = 20, C = 30 }\n\
         enum Letter { 'a' = 9, 'b' = 4, 'c' = 6 }\n\
         #[vector] struct Letters([Letter]);\n\
         const SIZE: integer = integer(Three::B);\n\
         fn next(x: Three) -> Three {\n\
         \x20   return match x { Three::A => Three::B, Three::B => Three::C, Three::C => Three::A };\n\
         }\n\
         entity E { a: Three in, v: [Two; 4] in, i: integer<0..3> in, y: Three out, n: integer out, w: [Two; 4] out, m: integer out, l: Letters<3> out, is: Bool out }\n\
         impl E { y = next(a); n = integer(a); w = v; m = integer(v[i]); l = \"cab\"; is = a == 20; }\n\
         #[test] entity Tb {}\n\
         impl Tb {\n\
         \x20   let a: Three; let v: [Two; 4]; let i: integer<0..3>; let y: Three; let n: integer;\n\
         \x20   let w: [Two; 4]; let m: integer; let l: Letters<3>; let is: Bool;\n\
         \x20   let e: E = { .a = a, .v = v, .i = i, .y = y, .n = n, .w = w, .m = m, .l = l, .is = is };\n\
         \x20   check: process {\n\
         \x20       await 1ns; print!(\"| {} {} {} {} {} {}\", y, n, w, m, l, is);\n\
         \x20       a = Three::B; v[2] = Two::B; i = 2; await 1ns;\n\
         \x20       print!(\"| {} {} {} {} {} {}\", y, n, w, m, l, is);\n\
         \x20       let c: Letter = 'b'; let s: [Bit; SIZE];\n\
         \x20       print!(\"| {} {} {} {}\", integer(y), integer(v[2]), integer(c), s::length);\n\
         \x20   }\n\
         }\n";
    let expected = [
        "B 10 [A, A, A, A] 0 cab false",
        "C 20 [A, A, B, A] 200 cab true",
        "30 200 4 20",
    ];
    assert_eq!(run("numbers", source), expected);
    let mut request = CompileRequest::new(SourceInput::memory("numbers.siox", source), Emit::Ir);
    request.output = None;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(request);
    let design = compilation.design.expect("a design");
    for (name, width) in [("a", 2), ("v", 4), ("w", 4), ("y", 2)] {
        let path = format!("Tb.e.{name}");
        let signal = design.signals.iter().find(|signal| signal.path == path);
        assert_eq!(signal.map(|signal| signal.width), Some(width), "{name}");
    }
}

/// An enum to make arrays of. In a program `@T` is its name, and `@a`, `@b` and
/// `@c` are three of its variants, `@a` the one a value starts as.
struct Kind {
    name: &'static str,
    declaration: String,
    ty: &'static str,
    /// Every variant, as it is written and as it prints.
    variants: Vec<(String, String)>,
    /// The places of `@a`, `@b` and `@c` among them.
    chosen: [usize; 3],
    /// The numbers the source gives the variants, if it does.
    numbers: Vec<i64>,
}

impl Kind {
    /// An enum of variants numbered `numbers`.
    fn numbered(name: &'static str, numbers: Vec<i64>, chosen: [usize; 3]) -> Self {
        let labels = || (0..numbers.len()).map(|k| format!("V{k}"));
        let list: Vec<String> = (labels().zip(&numbers))
            .map(|(label, number)| format!("{label} = {number}"))
            .collect();
        Self {
            name,
            declaration: format!("enum Kind {{ {} }}", list.join(", ")),
            ty: "Kind",
            variants: labels().map(|v| (format!("Kind::{v}"), v)).collect(),
            chosen,
            numbers,
        }
    }

    /// Variant `a`, `b` or `c`, as it prints.
    fn one(&self, letter: char) -> &str {
        &self.variants[self.chosen[usize::from(letter as u8 - b'a')]].1
    }

    /// An array of those variants as it prints: characters run together.
    fn list(&self, letters: &str) -> String {
        let elements: Vec<&str> = letters.chars().map(|letter| self.one(letter)).collect();
        if self.numbers.is_empty() {
            elements.concat()
        } else {
            format!("[{}]", elements.join(", "))
        }
    }

    /// `program` on this enum.
    fn source(&self, program: &str) -> String {
        let mut source = format!(
            "module g;\nuse std::logic::{{Bit, Logic, ClockLike}};\n{}\n{program}",
            self.declaration
        )
        .replace("@T", self.ty);
        for (letter, &place) in ["@a", "@b", "@c"].iter().zip(&self.chosen) {
            source = source.replace(letter, &self.variants[place].0);
        }
        source
    }

    /// The lines `program` prints on this enum.
    fn run(&self, test: &str, program: &str) -> Vec<String> {
        run(&format!("{test}_{}", self.name), &self.source(program))
    }
}

/// Enums of 3, 5, 17 and 300 variants, whose elements take 2, 4, 8 and 16 bits,
/// with numbers out of order, with gaps and below zero; and std's logic values.
fn kinds() -> Vec<Kind> {
    let scattered = |count: i64| (0..count).map(|k| (k * 7) % count * 10 - 40).collect();
    let logic = "UX01ZWLH-";
    let mut kinds = vec![
        Kind::numbered("three", vec![5, -3, 900], [0, 1, 2]),
        Kind::numbered("five", vec![9, -2, 70_000, 4, 5], [0, 4, 2]),
        Kind::numbered("seventeen", scattered(17), [0, 5, 16]),
        Kind::numbered("many", scattered(300), [0, 258, 299]),
    ];
    kinds.push(Kind {
        name: "logic",
        declaration: String::new(),
        ty: "Logic",
        variants: (logic.chars())
            .map(|value| (format!("'{value}'"), value.to_string()))
            .collect(),
        chosen: [0, 3, 4],
        numbers: Vec::new(),
    });
    kinds
}

/// Hardware copies an array whole, in part and against its direction, gives it
/// to a port of another range, and reads the element a number picks.
#[test]
fn arrays_of_any_enum_move_in_hardware() {
    for kind in kinds() {
        let printed = kind.run(
            "move",
            r#"
entity Child { x: [@T; 3..0] in, y: [@T; 3..0] out, first: @T out }
impl Child { y = x; first = x[3]; }
entity E { a: [@T; 8] in, i: integer<0..7> in, y: [@T; 8] out, up: [@T; 4] out, down: [@T; 4] out,
    parts: [@T; 8] out, d: [@T; 2..-5] out, read: @T out, c: [@T; 4] out, first: @T out, same: Bool out }
impl E {
    let part: [@T; 4]; let child: Child = { .x = part, .y = c, .first = first };
    y = a; up = a[2..5]; down = a[5..2]; part = a[5..2];
    parts[0..3] = a[7..4]; parts[7..4] = a[0..3];
    d = a; read = a[i]; same = a == parts;
}
#[test] entity T {}
impl T {
    let a: [@T; 8]; let i: integer<0..7>; let y: [@T; 8]; let up: [@T; 4]; let down: [@T; 4];
    let parts: [@T; 8]; let d: [@T; 2..-5]; let read: @T; let c: [@T; 4]; let first: @T; let same: Bool;
    let e: E = { .a = a, .i = i, .y = y, .up = up, .down = down, .parts = parts, .d = d, .read = read,
        .c = c, .first = first, .same = same };
    run: process {
        await 1ns;
        print!("| {} {}", y, same);
        a = [@a, @b, @c, @b, @a, @c, @a, @b]; await 1ns;
        print!("| {}", y); print!("| {} {}", up, down); print!("| {}", parts);
        print!("| {} {} {}", d, d[2], d[-4]); print!("| {} {} {}", c, first, same);
        for k in 0..7 { i = k; await 1ns; print!("| {}", read); }
        // `i` is a signal: it picks the element once the process has waited.
        i = 3; await 1ns; a[i] = @c; a[7] = @a; await 1ns;
        print!("| {} {}", y, read);
    }
}
"#,
        );
        let mut expected = vec![
            format!("{} true", kind.list("aaaaaaaa")),
            kind.list("abcbacab"),
            format!("{} {}", kind.list("cbac"), kind.list("cabc")),
            kind.list("bacabcba"),
            format!(
                "{} {} {}",
                kind.list("abcbacab"),
                kind.one('a'),
                kind.one('a')
            ),
            format!("{} {} false", kind.list("cabc"), kind.one('c')),
        ];
        expected.extend("abcbacab".chars().map(|read| kind.one(read).to_string()));
        expected.push(format!("{} {}", kind.list("abccacaa"), kind.one('c')));
        assert_eq!(printed, expected, "{}", kind.name);
    }
}

/// A register keeps the elements a write leaves alone, starts as it is told or
/// as the first variant, and shifts through a part of itself.
#[test]
fn registers_of_any_enum_keep_their_elements() {
    for kind in kinds() {
        let printed = kind.run(
            "keep",
            r#"
entity E { clk: Bit in, x: @T in, i: integer<0..4> in, y: [@T; 5] out, line: [@T; 5] out, start: [@T; 5] out }
impl E {
    let kept: [@T; 5] = [@b, @c, @a, @b, @c];
    process { if clk.rising() { y[i] = x; kept[i] = x; line[1..4] = line[0..3]; line[0] = x; } }
    start = kept;
}
#[test] entity T {}
impl T {
    let clk: Bit; let x: @T; let i: integer<0..4>; let y: [@T; 5]; let line: [@T; 5]; let start: [@T; 5];
    let e: E = { .clk = clk, .x = x, .i = i, .y = y, .line = line, .start = start };
    run: process {
        await 1ns; print!("| {} {} {}", y, line, start);
        x = @c; i = 3; await 1ns; clk = '1'; await 1ns; print!("| {} {} {}", y, line, start);
        clk = '0'; x = @b; i = 0; await 1ns; clk = '1'; await 1ns; print!("| {} {} {}", y, line, start);
        clk = '0'; x = @a; i = 4; await 1ns; clk = '1'; await 1ns; print!("| {} {} {}", y, line, start);
    }
}
"#,
        );
        let expected = [
            ("aaaaa", "aaaaa", "bcabc"),
            ("aaaca", "caaaa", "bcacc"),
            ("baaca", "bcaaa", "bcacc"),
            ("baaca", "abcaa", "bcaca"),
        ];
        let line = |(y, line, start)| {
            let [y, line, start] = [y, line, start].map(|elements| kind.list(elements));
            format!("{y} {line} {start}")
        };
        assert_eq!(printed, expected.map(line), "{}", kind.name);
    }
}

/// Functions, loops, matches and choices take and give arrays, and a constant
/// table gives its elements whole, by row, by number and out of a struct.
#[test]
fn arrays_of_any_enum_go_through_functions_and_tables() {
    for kind in kinds() {
        let printed = kind.run(
            "through",
            r#"
struct Pack { pub v: [@T; 2], pub w: @T }
const TABLE: [@T; 3] = [@c, @a, @b];
const ROWS: [[@T; 2]; 2] = [[@a, @b], [@c, @b]];
const ONE: Pack = { .v = [@b, @c], .w = @b };
fn turn(x: [@T; 4]) -> [@T; 4] { let r: [@T; 4]; for k in 0..3 { r[k] = x[3 - k]; } return r; }
fn places(x: [@T; 4]) -> integer {
    let n: integer = 0;
    for k in 0..3 { if x[k] == @b { n = n * 10 + k + 1; } }
    return n;
}
entity E { a: [@T; 4] in, i: integer<0..2> in, turned: [@T; 4] out, n: integer out, next: [@T; 4] out,
    chosen: [@T; 4] out, looped: [@T; 4] out, entry: @T out, table: [@T; 3] out, row: [@T; 2] out, p: Pack out }
impl E {
    turned = turn(a); n = places(a[3..0]);
    for k in a::low..a::high { next[k] = match a[k] { @a => @b, @b => @c, _ => @a }; }
    process { for k in 0..3 { looped[k] = if a[k] == @b { @c } else { a[k] }; } }
    chosen = if i == 2 { a } else { turned };
    entry = TABLE[i]; table = TABLE; row = ROWS[1]; p = ONE;
}
#[test] entity T {}
impl T {
    let a: [@T; 4]; let i: integer<0..2>; let turned: [@T; 4]; let n: integer; let next: [@T; 4];
    let chosen: [@T; 4]; let looped: [@T; 4]; let entry: @T; let table: [@T; 3]; let row: [@T; 2]; let p: Pack;
    let e: E = { .a = a, .i = i, .turned = turned, .n = n, .next = next, .chosen = chosen, .looped = looped,
        .entry = entry, .table = table, .row = row, .p = p };
    run: process {
        a = [@c, @b, @a, @b]; await 1ns;
        print!("| {} {} {} {} {} {}", turned, n, next, looped, chosen, entry);
        i = 2; await 1ns;
        print!("| {} {} {} {} {} {}", chosen, entry, table, row, p.v, p.w);
        print!("| {} {} {} {}", turn(a), places(a), places(a[3..0]), TABLE);
        for k in 0..2 { print!("| {} {}", TABLE[k], match TABLE[k] { @a => 1, @b => 2, _ => 3 }); }
    }
}
"#,
        );
        let list = |elements| kind.list(elements);
        let one = |letter| kind.one(letter);
        let expected = [
            format!(
                "{} 13 {} {} {} {}",
                list("babc"),
                list("acbc"),
                list("ccac"),
                list("babc"),
                one('c')
            ),
            format!(
                "{} {} {} {} {} {}",
                list("cbab"),
                one('b'),
                list("cab"),
                list("cb"),
                list("bc"),
                one('b')
            ),
            format!("{} 24 13 {}", list("babc"), list("cab")),
            format!("{} 3", one('c')),
            format!("{} 1", one('a')),
            format!("{} 2", one('b')),
        ];
        assert_eq!(printed, expected, "{}", kind.name);
    }
}

/// Arrays of arrays and arrays in structs keep their elements through ports.
#[test]
fn arrays_of_any_enum_nest() {
    for kind in kinds() {
        let printed = kind.run(
            "nest",
            r#"
struct Pack { pub w: @T, pub v: [@T; 3], pub n: integer }
entity E { a: [[@T; 3]; 2] in, p: Pack in, i: integer<0..1> in, j: integer<0..2> in,
    y: @T out, row: [@T; 3] out, o: [[@T; 3]; 2] out, q: Pack out, last: @T out }
impl E { y = a[i][j]; row = a[i]; o[0] = a[1]; o[1] = a[0]; q = p; last = p.v[2]; }
#[test] entity T {}
impl T {
    let a: [[@T; 3]; 2]; let p: Pack; let i: integer<0..1>; let j: integer<0..2>;
    let y: @T; let row: [@T; 3]; let o: [[@T; 3]; 2]; let q: Pack; let last: @T;
    let e: E = { .a = a, .p = p, .i = i, .j = j, .y = y, .row = row, .o = o, .q = q, .last = last };
    run: process {
        a[0] = [@a, @b, @c]; a[1] = [@c, @c, @b]; p.v = [@b, @a, @c]; p.w = @b; p.n = -5; i = 1; j = 2; await 1ns;
        print!("| {} {} {}", y, row, o); print!("| {} {} {} {}", q.w, q.v, q.n, last);
        let r: integer = 0; let k: integer = 2; i = 0; a[r][k] = @a; p.v[k] = @b; await 1ns;
        print!("| {} {} {}", y, row, o); print!("| {} {} {} {}", q.w, q.v, q.n, last);
    }
}
"#,
        );
        let rows = |one, other| format!("[{}, {}]", kind.list(one), kind.list(other));
        let expected = [
            format!(
                "{} {} {}",
                kind.one('b'),
                kind.list("ccb"),
                rows("ccb", "abc")
            ),
            format!(
                "{} {} -5 {}",
                kind.one('b'),
                kind.list("bac"),
                kind.one('c')
            ),
            format!(
                "{} {} {}",
                kind.one('a'),
                kind.list("aba"),
                rows("ccb", "aba")
            ),
            format!(
                "{} {} -5 {}",
                kind.one('b'),
                kind.list("bab"),
                kind.one('b')
            ),
        ];
        assert_eq!(printed, expected, "{}", kind.name);
    }
}

/// A testbench's variables hold arrays too: whole, in part, by number, nested,
/// in a struct, a tuple, an option and a vector that grows.
#[test]
fn arrays_of_any_enum_are_testbench_values() {
    for kind in kinds() {
        let printed = kind.run(
            "values",
            r#"
struct Pack { pub w: @T, pub v: [@T; 3] }
#[test] entity T {}
impl T {
    let kept: [@T; 3] = [@b, @a, @c]; let down: [@T; 1..0];
    run: process {
        let x: [@T; 6]; print!("| {}", x);
        x = [@a, @b, @c, @b, @a, @c];
        let y: [@T; 3] = x[1..3]; let z: [@T; 3] = x[4..2]; let i: integer = 5;
        print!("| {} {} {:?}", x, y, z);
        x[0..2] = z; x[i] = x[1]; x[5..4] = y[0..1]; print!("| {} {} {}", x, x[i], x[2]);
        let w: [@T; 3] = [@b, @c, @b]; print!("| {} {} {}", y == z, y == w, y != z);
        for e in z { print!("| {}", e); }
        let m: [[@T; 2]; 3] = [[@a, @b], [@c, @b], [@b, @a]];
        m[1][0] = @b; i = 2; m[i][1] = @c; print!("| {} {} {}", m, m[i], m[i][0]);
        let p: Pack = { .w = @b, .v = [@c, @a, @b] }; let q: Pack = p; q.v[i] = @a; print!("| {} {} {}", p.v, q.v, q.w);
        let t: ([@T; 2], integer) = ([@b, @c], 3); let o: Option<[@T; 2]> = Option::Some([@c, @b]);
        print!("| {} {} {:?}", t, t.0[1], o);
        let v: Vec<[@T; 2]>; v.push([@b, @c]); v.push([@a, @b]); print!("| {} {} {}", v[0], v[1], v[1][1]);
        print!("| {} {}", kept, down);
        await 1ns;
        kept[1] = @c; down[1] = kept[0]; await 1ns; print!("| {} {}", kept, down);
        down = kept[1..2]; kept[i] = @a; await 1ns; print!("| {} {}", kept, down);
    }
}
"#,
        );
        let list = |elements| kind.list(elements);
        let one = |letter| kind.one(letter);
        let expected = [
            list("aaaaaa"),
            format!("{} {} {}", list("abcbac"), list("bcb"), list("abc")),
            format!("{} {} {}", list("abcbcb"), one('b'), one('c')),
            "false true true".into(),
            one('a').into(),
            one('b').into(),
            one('c').into(),
            format!(
                "[{}, {}, {}] {2} {}",
                list("ab"),
                list("bb"),
                list("bc"),
                one('b')
            ),
            format!("{} {} {}", list("cab"), list("caa"), one('b')),
            format!("({}, 3) {} Some({})", list("bc"), one('c'), list("cb")),
            format!("{} {} {}", list("bc"), list("ab"), one('b')),
            format!("{} {}", list("bac"), list("aa")),
            format!("{} {}", list("bcc"), list("ba")),
            format!("{} {}", list("bca"), list("cc")),
        ];
        assert_eq!(printed, expected, "{}", kind.name);
    }
}

/// More elements than a 64-bit word holds, with neighbours either side of every
/// word's end.
#[test]
fn arrays_of_any_enum_run_over_many_words() {
    for kind in kinds() {
        let printed = kind.run(
            "words",
            r#"
fn mark(x: [@T; 70]) -> [@T; 70] {
    let r: [@T; 70] = x;
    for k in 3..8 { r[k * 8 - 1] = @b; r[k * 8] = @c; }
    return r;
}
entity E { a: [@T; 70] in, i: integer<0..69> in, y: [@T; 70] out, read: @T out }
impl E { y[0..34] = a[35..69]; y[35..69] = a[0..34]; read = a[i]; }
#[test] entity T {}
impl T {
    let a: [@T; 70]; let i: integer<0..69>; let y: [@T; 70]; let read: @T;
    let e: E = { .a = a, .i = i, .y = y, .read = read };
    run: process {
        a[0] = @b; a[7] = @c; a[8] = @b; a[15] = @c; a[16] = @b; a[69] = @c; await 1ns;
        // After the wait: `a` is a signal, and `mark` is to read what was written.
        a = mark(a); await 1ns;
        print!("| {}", a); print!("| {} {}", y, a[62..65]);
        for k in 0..69 { if a[k] != @a { i = k; await 1ns; print!("| {} {}", k, read); } }
    }
}
"#,
        );
        let mut elements = vec!['a'; 70];
        for (place, element) in [
            (0, 'b'),
            (7, 'c'),
            (8, 'b'),
            (15, 'c'),
            (16, 'b'),
            (69, 'c'),
        ] {
            elements[place] = element;
        }
        for word in 3..=8 {
            elements[word * 8 - 1] = 'b';
            elements[word * 8] = 'c';
        }
        let text = |part: &[char]| kind.list(&part.iter().collect::<String>());
        let mut expected = vec![
            text(&elements),
            format!(
                "{} {}",
                text(&[&elements[35..], &elements[..35]].concat()),
                text(&elements[62..=65])
            ),
        ];
        for (place, &element) in elements.iter().enumerate() {
            if element != 'a' {
                expected.push(format!("{place} {}", kind.one(element)));
            }
        }
        assert_eq!(printed, expected, "{}", kind.name);
    }
}

/// Every variant, or one in twenty of a large enum, is stored, read back, and
/// has the number the source gives it.
#[test]
fn every_variant_comes_back_from_an_array() {
    for kind in kinds() {
        let places: Vec<usize> = (0..kind.variants.len())
            .rev()
            .step_by(1 + kind.variants.len() / 20)
            .collect();
        let count = places.len();
        let written: Vec<&str> = (places.iter())
            .map(|&place| kind.variants[place].0.as_str())
            .collect();
        let numbered = !kind.numbers.is_empty();
        let number = |of: &str| {
            if numbered {
                format!("integer({of})")
            } else {
                "0".into()
            }
        };
        let printed = kind.run(
            "variants",
            &format!(
                r#"
const ALL: [@T; {count}] = [{all}];
entity E {{ a: [@T; {count}] in, i: integer<0..{last}> in, y: @T out, n: integer out, t: @T out }}
impl E {{ y = a[i]; n = {port}; t = ALL[i]; }}
#[test] entity T {{}}
impl T {{
    let a: [@T; {count}]; let i: integer<0..{last}>; let y: @T; let n: integer; let t: @T;
    let e: E = {{ .a = a, .i = i, .y = y, .n = n, .t = t }};
    run: process {{
        for k in 0..{last} {{ a[k] = ALL[{last} - k]; }}
        for k in 0..{last} {{
            i = k; await 1ns;
            print!("| {{}} {{}} {{}} {{}} {{}}", y, n, t, a[k], {local});
        }}
    }}
}}
"#,
                all = written.join(", "),
                last = count - 1,
                port = number("a[i]"),
                local = number("a[k]"),
            ),
        );
        let expected: Vec<String> = (0..count)
            .map(|k| {
                let (_, here) = &kind.variants[places[k]];
                let (_, there) = &kind.variants[places[count - 1 - k]];
                let number = kind.numbers.get(places[count - 1 - k]);
                let number = number.copied().unwrap_or(0);
                format!("{there} {number} {here} {there} {number}")
            })
            .collect();
        assert_eq!(printed, expected, "{}", kind.name);
    }
}

/// A waveform has one variable for each element of any enum, under its label,
/// and no change but the element's own.
#[test]
fn waveforms_show_the_elements_of_any_enum() {
    for kind in kinds() {
        let dir = build(
            &format!("waves_{}", kind.name),
            &kind.source(
                r#"
entity E { a: [@T; 12] in, m: [[@T; 2]; 2] in, d: [@T; 1..-1] out }
impl E { d = a[4..6]; }
#[test] entity T {}
impl T {
    let a: [@T; 12]; let m: [[@T; 2]; 2]; let d: [@T; 1..-1];
    let e: E = { .a = a, .m = m, .d = d };
    run: process {
        await 1ns; a[0] = @b; a[5] = @c; a[11] = @c; m[1][0] = @b;
        await 1ns; a[5] = @b; a[7] = @c; await 1ns;
    }
}
"#,
            ),
        );
        let text = wave(dir);
        // A logic value shows as its wave state: `x` for `U`.
        let (declared, shown) = if kind.numbers.is_empty() {
            ("$var wire 1 ", ["x", "1", "z"])
        } else {
            let shown = ['a', 'b', 'c'].map(|letter| kind.one(letter));
            ("$var string 1 ", shown)
        };
        let expected = |letters: &str| -> Vec<&str> {
            let places = letters.bytes().map(|letter| usize::from(letter - b'a'));
            places.map(|place| shown[place]).collect()
        };
        let elements = (0..12)
            .map(|k| {
                let letters = match k {
                    0 => "ab",
                    5 => "acb",
                    7 | 11 => "ac",
                    _ => "a",
                };
                (format!("a[{k}]"), letters)
            })
            .chain([("m[0][1]", "a"), ("m[1][0]", "ab"), ("m[1][1]", "a")].map(own))
            .chain([("d[1]", "a"), ("d[0]", "acb"), ("d[-1]", "a")].map(own));
        for (name, letters) in elements {
            let seen = changes(&text, declared, &name);
            assert_eq!(seen, expected(letters), "{} {name}", kind.name);
        }
    }
}

/// `(name, letters)` with a name of its own.
fn own((name, letters): (&str, &'static str)) -> (String, &'static str) {
    (name.to_string(), letters)
}

/// Each element of a logic array is resolved between its own drivers, and the
/// operators on elements keep their unknowns.
#[test]
fn logic_arrays_resolve_and_compute_by_element() {
    let printed = run(
        "resolve",
        r#"module g;
use std::logic::Logic;
entity D { on: Logic in, y: [Logic; 4] out }
impl D { y = if on == '1' { ['0', 'Z', '1', 'Z'] } else { ['Z', 'Z', 'Z', 'Z'] }; }
entity F { on: Logic in, y: [Logic; 4] out }
impl F { y = if on == '1' { ['Z', '1', '0', 'Z'] } else { ['Z', 'Z', 'H', 'L'] }; }
entity E { s: Logic in, t: Logic in, bus: [Logic; 4] out, a: [Logic; 8] in, b: [Logic; 8] in,
    n: [Logic; 8] out, all: [Logic; 8] out, any: [Logic; 8] out, odd: [Logic; 8] out }
impl E {
    let d: D = { .on = s, .y = bus }; let f: F = { .on = t, .y = bus };
    for k in 0..7 { n[k] = not a[k]; all[k] = a[k] and b[k]; any[k] = a[k] or b[k]; odd[k] = a[k] xor b[k]; }
}
#[test] entity T {}
impl T {
    let s: Logic = '0'; let t: Logic = '0'; let bus: [Logic; 4]; let a: [Logic; 8]; let b: [Logic; 8];
    let n: [Logic; 8]; let all: [Logic; 8]; let any: [Logic; 8]; let odd: [Logic; 8];
    let e: E = { .s = s, .t = t, .bus = bus, .a = a, .b = b, .n = n, .all = all, .any = any, .odd = odd };
    run: process {
        a = "01XZUWLH"; b = "11110000"; await 1ns; print!("| {} {} {} {} {}", bus, n, all, any, odd);
        s = '1'; await 1ns; print!("| {}", bus);
        t = '1'; await 1ns; print!("| {}", bus);
        let x: [Logic; 8];
        for k in 0..7 { x[k] = a[k] and not b[k]; }
        print!("| {}", x);
    }
}
"#,
    );
    let expected = [
        "ZZHL 10XXUX10 01XX0000 1111UX01 10XXUX01",
        "0Z1L",
        "01XZ",
        "0000UX01",
    ];
    assert_eq!(printed, expected);
}

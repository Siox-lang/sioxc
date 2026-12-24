//! A testbench process reads and writes the elements of an array of enums the
//! same way whatever bits an element takes and however the array is stored
//! (`docs/proposals/packed-storage.md`). Each expected line is worked out here
//! from the elements, never from another form of the same program.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// An element type and three of its values as the source writes them, the
/// default first, each with what it prints.
struct Element {
    name: &'static str,
    values: [(&'static str, &'static str); 3],
}

/// One, two, four and eight bits an element, with gaps and negative numbers.
const ELEMENTS: [Element; 6] = [
    Element {
        name: "Bit",
        values: [("'0'", "0"), ("'1'", "1"), ("'1'", "1")],
    },
    Element {
        name: "Three",
        values: [("Three::A", "A"), ("Three::B", "B"), ("Three::C", "C")],
    },
    Element {
        name: "Sign",
        values: [("'a'", "a"), ("'b'", "b"), ("'c'", "c")],
    },
    Element {
        name: "Five",
        values: [("Five::A", "A"), ("Five::D", "D"), ("Five::E", "E")],
    },
    Element {
        name: "Logic",
        values: [("'U'", "U"), ("'Z'", "Z"), ("'1'", "1")],
    },
    Element {
        name: "Many",
        values: [("Many::M0", "M0"), ("Many::M9", "M9"), ("Many::M16", "M16")],
    },
];

const TYPES: &str = "module g;
use std::logic::{Bit, Logic};
enum Three { A = 10, B = 20, C = 30 }
enum Sign { 'a' = 9, 'b' = 14, 'c' = 16 }
enum Five { A = -900, B = -5, C = 0, D = 7, E = 100 }
enum Many { M0, M1, M2 = 30, M3, M4, M5, M6, M7, M8, M9 = 44, M10, M11, M12, M13, M14, M15, M16 = 1000 }
";

/// The elements the programs start from, as positions in [`Element::values`].
const START: [usize; 6] = [0, 1, 2, 2, 0, 1];

impl Element {
    /// `text` with the element type for `%T` and its values for `%0` to `%2`.
    fn write(&self, text: &str) -> String {
        let mut text = text.replace("%T", self.name);
        for (at, (value, _)) in self.values.iter().enumerate() {
            text = text.replace(&format!("%{at}"), value);
        }
        text
    }

    /// What the elements print, one after another.
    fn shown(&self, elements: &[usize]) -> String {
        let shown = elements.iter().map(|&at| self.values[at].1);
        shown.collect::<Vec<_>>().join(" ")
    }
}

/// A statement that prints the elements of `array` at `labels`.
fn show(array: &str, labels: impl IntoIterator<Item = usize>) -> String {
    let (holes, reads): (Vec<_>, Vec<_>) = labels
        .into_iter()
        .map(|label| ("{}", format!("{array}[{label}]")))
        .unzip();
    format!("print!(\"| {}\", {});\n", holes.join(" "), reads.join(", "))
}

/// The lines a process of these statements prints for `element`, without the
/// quotes of its characters. `a` holds [`START`], `q` the default values, `w`
/// and `seen` are signals, the second what a design makes of the first, and `i`
/// is 2 when the program runs.
fn run(name: &str, element: &Element, items: &str, statements: &str) -> Vec<String> {
    let start = START.map(|at| format!("%{at}")).join(", ");
    let source = element.write(&format!(
        "{TYPES}{items}
entity Pass {{ a: [%T; 6] in, y: [%T; 6] out }}
impl Pass {{ y = a; }}
#[test] entity T {{}}
impl T {{
    let w: [%T; 6]; let seen: [%T; 6]; let i: integer;
    let pass: Pass = {{ .a = w, .y = seen }};
    run: process {{
        let a: [%T; 6] = [{start}]; let q: [%T; 6];
        i = 2; await 1ns;
        {statements}
    }}
}}
"
    ));
    let name = format!("{name}_{}", element.name);
    let dir = std::env::temp_dir().join(format!("siox_elements_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), &source),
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

#[test]
fn elements_and_slices_are_read_and_written() {
    for element in &ELEMENTS {
        let statements = [
            show("q", 0..6),
            "q[1] = %2; q[i + 2] = %1;".into(),
            show("q", 0..6),
            show("a", [5, 3, 0]),
            "print!(\"| {} {}\", a[i], a[i - 1]);".into(),
            // Slices, along the array and against it.
            "let p: [%T; 3] = a[1..3];".into(),
            show("p", 0..3),
            "p = a[5..3];".into(),
            show("p", 0..3),
            "q[3..5] = p; q[2..0] = p;".into(),
            show("q", 0..6),
            "q[0..1] = [%2, %0];".into(),
            show("q", 0..6),
            // An index into a slice counts from where the slice starts.
            "print!(\"| {} {}\", a[1..4][i], a[4..1][i]);".into(),
        ]
        .concat();
        let expected = [
            vec![0; 6],
            vec![0, 2, 0, 0, 1, 0],
            vec![START[5], START[3], START[0]],
            vec![START[2], START[1]],
            vec![START[1], START[2], START[3]],
            vec![START[5], START[4], START[3]],
            vec![2, 0, 1, 1, 0, 2],
            vec![2, 0, 1, 1, 0, 2],
            vec![START[3], START[2]],
        ];
        assert_eq!(
            run("access", element, "", &statements),
            expected.map(|elements| element.shown(&elements)),
            "{}",
            element.name
        );
    }
}

/// A `for` walks the elements the array had when it started, also when its
/// body waits or writes to the array.
#[test]
fn loops_walk_the_elements_in_order() {
    for element in &ELEMENTS {
        let statements = "
        for x in a { print!(\"| {}\", x); }
        for x in a[3..1] { print!(\"| {}\", x); }
        for x in filled(%1) { print!(\"| {}\", x); }
        for x in a { a[4] = %2; a[5] = %0; await 1ns; print!(\"| {}\", x); }";
        let items = "fn filled(x: %T) -> [%T; 3] { let r: [%T; 3]; r[0] = x; r[2] = x; return r; }";
        let expected = [
            &START[..],
            &[START[3], START[2], START[1]],
            &[1, 0, 1],
            &START,
        ];
        let expected = expected.concat();
        assert_eq!(
            run("loops", element, items, statements),
            expected
                .iter()
                .map(|&at| element.shown(&[at]))
                .collect::<Vec<_>>(),
            "{}",
            element.name
        );
    }
}

#[test]
fn arrays_are_compared_matched_and_passed_on() {
    let items = "
struct Part { pub f: [%T; 6], pub n: integer, pub g: [%T; 2] }
fn with(v: [%T; 6], i: integer, x: %T) -> [%T; 6] { let r: [%T; 6] = v; r[i] = x; return r; }
fn last_first<T, N: integer>(v: [T; N]) -> [T; N] { let r: [T; N] = v; r[0] = v[N - 1]; return r; }
fn count(v: [%T], x: %T) -> integer { let n: integer = 0; for y in v { if x == y { n = n + 1; } } return n; }
";
    for element in &ELEMENTS {
        let statements = [
            "q = with(a, i, %0);".into(),
            show("q", 0..6),
            "q = last_first(a);".into(),
            show("q", 0..6),
            "let s: Part = { .f = a, .n = 7, .g = a[4..5] }; s.f[i + 1] = %0; let t: Part = s;".into(),
            show("t.f", 0..6),
            show("t.g", 0..2),
            "q = a; let h: [%T; 2] = a[0..1]; let e: [%T; 2] = a[4..5]; print!(\"| {} {}\", q == a, h == e);".into(),
            "q[5] = %0; print!(\"| {} {}\", q == a, q != a);".into(),
            "print!(\"| {} {}\", count(a, %0), count(a[0..1], %1));".into(),
            "for k in 0..5 { match a[k] { %0 => { print!(\"| first\"); } _ => { print!(\"| other\"); } } }"
                .into(),
        ]
        .concat();
        let mut expected = [
            vec![0, 1, 0, 2, 0, 1],
            vec![1, 1, 2, 2, 0, 1],
            vec![0, 1, 2, 0, 0, 1],
            vec![0, 1],
        ]
        .map(|elements| element.shown(&elements))
        .to_vec();
        expected.extend(["true true", "false true", "2 1"].map(String::from));
        expected.extend(START.map(|at| if at == 0 { "first" } else { "other" }.to_string()));
        assert_eq!(
            run("pass", element, items, &statements),
            expected,
            "{}",
            element.name
        );
    }
}

/// Signals of a design, whole, in part and after a delay.
#[test]
fn a_process_drives_and_reads_signals_of_arrays() {
    for element in &ELEMENTS {
        let statements = [
            "w = a; await 1ns;".into(),
            show("seen", 0..6),
            "w[1] = %2; w[i + 2] = %1; await 1ns;".into(),
            show("seen", 0..6),
            "w[2..3] = [%0, %1]; await 1ns; print!(\"| {} {}\", seen[i], seen[i + 1]);".into(),
            "w[0] = %1 after 2ns; w[4] = %2 after 3ns; w[5] = %2 after 3ns; await seen::event;"
                .into(),
            show("seen", 0..6),
            "await seen::event;".into(),
            show("seen", 0..6),
        ]
        .concat();
        let expected = [
            START.to_vec(),
            vec![0, 2, 2, 2, 1, 1],
            vec![0, 1],
            vec![1, 2, 0, 1, 1, 1],
            vec![1, 2, 0, 1, 2, 2],
        ];
        // Two of the one-bit element's values are the same, so the last write
        // changes nothing.
        let events = if element.name == "Bit" { 4 } else { 5 };
        let statements = if element.name == "Bit" {
            let at = statements.rfind("await seen::event;").unwrap();
            statements[..at].to_string()
        } else {
            statements
        };
        assert_eq!(
            run("signals", element, "", &statements),
            expected.map(|elements| element.shown(&elements))[..events],
            "{}",
            element.name
        );
    }
}

/// Slices compare element by element, and one is written after a delay as a
/// whole.
#[test]
fn slices_are_compared_and_written_later() {
    for element in &ELEMENTS {
        let statements = [
            "let b: [%T; 6] = a; b[1] = %0; w = a; await 1ns;
            print!(\"| {} {} {}\", if a[2..4] == b[2..4] { 1 } else { 0 },
                if a[0..2] == b[0..2] { 1 } else { 0 }, if w[3..5] != a[3..5] { 1 } else { 0 });
            w[1..3] = a[0..2] after 2ns; await 1ns;"
                .to_string(),
            show("w", 0..6),
            "await 2ns;".into(),
            show("w", 0..6),
        ]
        .concat();
        let mut expected = vec!["1 0 0".to_string()];
        expected.extend([START, [0, 0, 1, 2, 0, 1]].map(|elements| element.shown(&elements)));
        let lines = run("slices", element, "", &statements);
        assert_eq!(lines, expected, "{}", element.name);
    }
}

/// Elements of `Logic` in an array are whole values; in a vector they are a
/// bit and a companion. Going from one to the other keeps every value.
#[test]
fn logic_goes_between_arrays_and_vectors() {
    let logic = &ELEMENTS[4];
    let lines = run(
        "vectors",
        logic,
        "use std::bits::unsigned;",
        "let l: [Logic; 6] = \"01X1Z0\"; let u: unsigned<6> = unsigned<6>(l);
        print!(\"| {} {} {} {} {} {}\", u[5], u[4], u[3], u[2], u[1], u[0]);
        u[3] = l[4]; l[0] = u[1]; let b: [Logic; 6] = u.into();
        print!(\"| {} {}\", b, l);
        l = { l[3..5], b[0..1], 'H' };
        print!(\"| {}\", l);",
    );
    assert_eq!(lines, ["0 1 X 1 Z 0", "01Z1Z0 Z1X1Z0", "1Z001H"]);
}

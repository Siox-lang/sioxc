//! `--emit groups`: which assignments may run as one block, and what keeps the
//! others apart. Each line of the tables in
//! `docs/proposals/assignment-grouping.md`, both ways.

use siox::compiler::{Artifact, CompileRequest, Compiler, Emit, SourceInput};

fn listing(source: &str) -> String {
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory("app.siox", source), Emit::Groups),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    match compilation.artifact {
        Some(Artifact::Text(text)) => text,
        other => panic!("{other:?}"),
    }
}

/// The groups of an entity that is `body`, under a test that does `test`.
fn design(body: &str, test: &str) -> String {
    listing(&format!(
        "module b;\n\
         use std::logic::Bit;\n\
         use std::bits::unsigned;\n\
         entity E {{ clk: Bit in, en: Bit in, d: unsigned<8> in, o: unsigned<8> out }}\n\
         impl E {{ {body} }}\n\
         #[test] entity T {{}}\n\
         impl T {{\n\
         let clk: Bit = '0'; let en: Bit = '1'; let d: unsigned<8> = 0; let o: unsigned<8>;\n\
         let e: E = {{ .clk = clk, .en = en, .d = d, .o = o }};\n\
         {test} }}\n"
    ))
}

/// The assignments of each group, by what they write in `e`.
fn groups(text: &str) -> Vec<Vec<&str>> {
    let mut groups = Vec::new();
    for line in text.lines() {
        if line.starts_with("  group ") {
            groups.push(Vec::new());
        } else if line == "  apart" {
            break;
        } else if let (Some(group), Some((_, name))) = (groups.last_mut(), line.split_once("`T.e."))
        {
            group.push(name.trim_end_matches('`'));
        }
    }
    groups
}

/// What keeps the assignment to `name` of `e` apart.
fn why<'a>(text: &'a str, name: &str) -> &'a str {
    let name = format!("`T.e.{name}`: ");
    let found = text
        .lines()
        .find_map(|line| Some(line.split_once(&name)?.1));
    found.unwrap_or_else(|| panic!("{name} is not apart in\n{text}"))
}

const LOGIC: &str = "let a: unsigned<8>; let b: unsigned<8>; a = d + 1; b = a + 1;";
const REGISTER: &str = "let r: unsigned<8> = 0; process { if clk.rising() { r = b; } } o = r;";
const CLOCK: &str = "process { d = 1; await 1ns; clk = '1'; await 1ns; clk = '0'; await 1ns; }";

#[test]
fn what_ends_at_a_register_is_a_group() {
    let text = design(&format!("{LOGIC} {REGISTER}"), CLOCK);
    assert_eq!(groups(&text), [vec!["a", "b"], vec!["o"]], "{text}");
    assert!(text.contains("group 2 from `T.e.r`"), "{text}");
    assert!(text.contains("group 1 from `T.e.d`"), "{text}");
    assert!(why(&text, "r").contains("an edge"), "{text}");
}

/// The order is that of the data, and what only a waveform shows is grouped.
#[test]
fn a_group_is_in_the_order_of_the_data() {
    let text = design(
        "let a: unsigned<8>; let b: unsigned<8>; let c: unsigned<8>;\n\
         c = b + 1; b = a + 1; a = d + 1; o = c;",
        CLOCK,
    );
    assert_eq!(groups(&text), [["a", "b", "c", "o"]], "{text}");
}

/// The clock comes one delta cycle after the data.
#[test]
fn a_late_clock_keeps_the_data_apart() {
    let late = "process { d = 1; await 0ns; clk = '1'; await 1ns; clk = '0'; await 1ns; }";
    let text = design(&format!("{LOGIC} {REGISTER}"), late);
    assert_eq!(groups(&text), [["o"]], "{text}");
    assert!(
        why(&text, "b").contains("reads `T.e.b` at a time not known"),
        "{text}"
    );
    assert!(why(&text, "a").contains("wakes on `T.e.a`"), "{text}");
}

/// The register behind a gated clock looks one delta cycle later, while the
/// second assignment changes. Data that has only one to go is not touched.
#[test]
fn a_gated_clock_is_apart_and_so_is_its_data() {
    let gated = "let g: Bit; g = clk and en; let s: unsigned<8> = 0; let r: unsigned<8> = 0;\n\
                 let a: unsigned<8>; let b: unsigned<8>; let c: unsigned<8>;\n\
                 process { if clk.rising() { s = d; } }\n\
                 a = s + 1; b = a + 1; c = b + 1;\n\
                 process { if g.rising() { r = c; } } o = r;";
    let text = design(gated, CLOCK);
    assert!(why(&text, "g").contains("wakes on `T.e.g`"), "{text}");
    // Written: s in 2, c in 5. Grouped: c in 3. The register looks in 2.
    assert!(groups(&text).contains(&vec!["a", "b", "c"]), "{text}");
    // Two gates later it looks in 4.
    let later = gated.replace(
        "g = clk and en;",
        "let h: Bit; let i: Bit; h = clk and en; i = h and en; g = i and en;",
    );
    let text = design(&later, CLOCK);
    assert!(
        why(&text, "c").contains("may read `T.e.c` while it changes"),
        "{text}"
    );
    for clock in ["g", "h", "i"] {
        assert!(why(&text, clock).contains("wakes on"), "{text}");
    }
}

#[test]
fn an_asynchronous_reset_is_apart() {
    let text = design(
        "let n: Bit; n = not en; let r: unsigned<8> = 0;\n\
         process { if n == '1' { r = 0; } else if clk.rising() { r = d; } } o = r;",
        "process { en = '0'; await 1ns; en = '1'; await 1ns; }",
    );
    assert!(why(&text, "n").contains("wakes on `T.e.n`"), "{text}");
}

#[test]
fn when_a_test_looks_decides() {
    let read = |wait: &str| {
        let test = format!("process {{ d = 1; {wait} assert!(o == 3); await 1ns; }}");
        design(&format!("{LOGIC} o = b;"), &test)
    };
    for before in ["await 1ns;", "await 2 * 1ns;", "await clk.rising();"] {
        let text = read(before);
        assert_eq!(groups(&text), [["a", "b", "o"]], "{before}\n{text}");
    }
    for between in ["await 0ns;", "await d == 1;"] {
        let text = read(between);
        assert_eq!(groups(&text), [[""; 0]; 0], "{between}\n{text}");
    }
    let text = read("await o == 3;");
    assert!(why(&text, "o").contains("wakes on `o`"), "{text}");
}

/// A period that nothing changes is known; one that a process sets is not.
#[test]
fn a_time_held_in_the_test_is_followed() {
    let test = "let half: time = 1ns;\n\
                process { d = 1; await half; assert!(o == 3); await half / 2; }";
    let text = design(&format!("{LOGIC} o = b;"), test);
    assert_eq!(groups(&text), [["a", "b", "o"]], "{text}");
    let text = design(
        &format!("{LOGIC} o = b;"),
        &test.replace("d = 1;", "d = 1; half = 0ns;"),
    );
    assert!(why(&text, "o").contains("at a time not known"), "{text}");
}

/// A clock written `after` a time changes as the moment begins.
#[test]
fn a_clock_after_a_delay_is_no_loop() {
    let test = "clk = not clk after 5ns; process { d = 1; await clk.rising(); d = 2; await 20ns; }";
    let text = design(&format!("{LOGIC} {REGISTER}"), test);
    assert_eq!(groups(&text), [vec!["a", "b"], vec!["o"]], "{text}");
}

/// A latch holds what it had: at another delta cycle that is another value.
#[test]
fn what_may_keep_its_value_is_apart() {
    let text = design(
        "let l: unsigned<8> = 0; process { if en == '1' { l = d; } } o = l;",
        CLOCK,
    );
    assert!(
        why(&text, "l").contains("may leave `T.e.l` as it was"),
        "{text}"
    );
    let text = design(
        "let l: unsigned<8> = 0;\n\
         process { if en == '1' { l = d; } else { l = 0; } } o = l;",
        CLOCK,
    );
    assert_eq!(groups(&text), [["l", "o"]], "{text}");
}

/// The old value of what a group computes may be one it never computed.
#[test]
fn who_asks_what_was_before_keeps_it_apart() {
    let text = design(
        &format!(
            "{LOGIC} let r: unsigned<8> = 0;\n\
             process {{ if clk.rising() {{ r = b::old; }} }} o = r;"
        ),
        CLOCK,
    );
    let why = why(&text, "b");
    assert!(why.contains("asks what `T.e.b` was before"), "{text}");
}

/// A variable of the test has the value of an output from the commit on.
#[test]
fn what_a_variable_of_the_test_carries_is_apart() {
    let text = design(
        &format!("{LOGIC} o = b;"),
        "let x: unsigned<8>; x = o + 1; process { d = 1; await 1ns; assert!(x == 4); }",
    );
    assert!(text.contains("a variable of the test"), "{text}");
    assert_eq!(groups(&text), [[""; 0]; 0], "{text}");
}

#[test]
fn what_can_fail_is_apart() {
    let text = design(
        "let i: integer; let v: [unsigned<8>; 4]; let x: unsigned<8>;\n\
         i = 100 / integer(d); v = [d, d, d, d]; x = v[integer(d)]; o = x;",
        CLOCK,
    );
    assert_eq!(why(&text, "i"), "can fail", "{text}");
    assert_eq!(why(&text, "x"), "can fail", "{text}");
}

#[test]
fn a_loop_is_apart() {
    let text = design(
        "let a: Bit; let b: Bit; a = b and en; b = a and en; o = d;",
        CLOCK,
    );
    for name in ["a", "b"] {
        assert_eq!(why(&text, name), "is in a loop of assignments", "{text}");
    }
    assert_eq!(groups(&text), [["o"]], "{text}");
}

#[test]
fn a_design_without_tests_has_no_groups() {
    let text = listing(
        "module b; use std::logic::Bit;\n\
         entity E { a: Bit in, o: Bit out } impl E { o = not a; }",
    );
    assert!(text.starts_with("no tests"), "{text}");
}

/// The result of a method is read when all has settled: how many delta cycles
/// that takes decides when the test goes on.
#[test]
fn a_test_that_calls_a_method_of_an_entity_has_no_groups() {
    let body =
        format!("{LOGIC} o = b; pub fn next(by: unsigned<8>) -> unsigned<8> {{ return by + 1; }}");
    let called = design(
        &body,
        "let r: unsigned<8>; process { d = 1; await 1ns; r = e.next(3); await 1ns; }",
    );
    assert!(called.contains("calls a method of an entity"), "{called}");
    assert_eq!(groups(&called), [[""; 0]; 0], "{called}");
}

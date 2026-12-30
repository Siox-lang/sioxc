//! The compiler knows a library declaration by its `attr lang` role: under
//! another name, with the role kept, it is the same to every stage.

use super::*;
use std::collections::HashMap;

/// One program over the library's hooks: time, `Vec`, `String`, the logic and
/// number families, `Option`/`Result` with `?`, operators, comparison,
/// conversion, defaults, formatting, suffixes, iteration, and hardware.
const PROGRAM: &str = r##"module input;
use std::alloc::vec::Vec;
use std::alloc::string::String;
use std::bits::{unsigned, signed};
use std::logic::{Logic, ULogic};
use std::sim::time;
use std::fixed::{ufixed, sfixed};
use std::float::float;
#[derive(Eq)]
#[derive(Ord)]
pub struct Pt { pub x: integer, pub y: integer }
pub struct Meters(integer);
impl Add<Pt, Pt> for Pt { fn add(rhs: Pt) -> Pt { return { .x = self.x + rhs.x, .y = self.y + rhs.y }; } }
impl Sub<Pt, Pt> for Pt { fn sub(rhs: Pt) -> Pt { return { .x = self.x - rhs.x, .y = self.y - rhs.y }; } }
impl Mul<integer, Pt> for Pt { fn mul(rhs: integer) -> Pt { return { .x = self.x * rhs, .y = self.y * rhs }; } }
impl Neg<Pt> for Pt { fn neg() -> Pt { return { .x = 0 - self.x, .y = 0 - self.y }; } }
impl Default for Pt { static fn default() -> Pt { return { .x = 3, .y = 4 }; } }
impl From<integer> for Pt { static fn from(n: integer) -> Pt { return { .x = n, .y = n }; } }
impl Assign<Pt> for integer { static fn assign(value: Pt) -> integer { return value.x * 100 + value.y; } }
impl Display for Pt { fn fmt(f: Formatter) { write!(f, "<{}, {}>", self.x, self.y); } }
impl Suffix<"mtr", integer> for Meters { static fn suffix(v: integer) -> Meters { return Meters(v * 2); } }
fn half(n: integer) -> Option<integer> { if n % 2 == 0 { return Some(n / 2); } return None; }
fn quarter(n: integer) -> Option<integer> { return Some(half(half(n)?)?); }
fn check(n: integer) -> Result<integer, integer> { if n > 5 { return Err(n); } return Ok(n + 1); }
entity Count { clk: Bit in, a: unsigned<8> in, s: signed<8> in, l: Logic in, q: unsigned<8> out, w: signed<16> out, o: Logic out, c: Bit out }
impl Count {
  let r: unsigned<8> = 5;
  process { if clk.rising() { r = r + a; } }
  q = r; w = signed<16>(s) * 2; o = not l; c = if a > 3 { '1' } else { '0' };
}
#[test]
entity T {}
impl T {
  let clk: Bit; let a: unsigned<8> = 7; let s: signed<8> = -3; let l: Logic = '1'; let q: unsigned<8>; let w: signed<16>; let o: Logic; let c: Bit;
  let u: Count = { .clk = clk, .a = a, .s = s, .l = l, .q = q, .w = w, .o = o, .c = c };
  let bus: Logic = 'Z'; let ul: ULogic = 'U'; let un: ULogic;
  process {
    await 1ns; clk = '1'; await 1ns;
    print!("{} {} {} {}", q, w, o, c);
    print!("{} {} {}", bus, ul, un);
    let t: time = 5ns; let t2: time = t * 3 + 1us; print!("{} {} {}", t, t2, t < t2); await t;
    let v: Vec<integer> = [3, 1, 2]; v.push(9); let sum: integer = 0; for x in v { sum = sum + x; } print!("{} {} {}", v.len(), sum, v[1]);
    let vt: Vec<time>; vt.push(3ns); let v0: time = vt[0]; print!("{} {}", v0, vt.len());
    let st: String = format!("{}-{}", 1, 2); let s2: String = "abc"; print!("{} {} {} {}", st, st.len(), st == "1-2", s2);
    let p: Pt; let r: Pt = Pt(2); print!("{} {} {} {} {}", p, p + r, p - r, p * 2, -p); print!("{} {} {}", p == r, p < r, p >= r);
    print!("{} {}", quarter(8).unwrap_or(0), quarter(6).unwrap_or(0));
    let m: integer = match check(3) { Ok(x) => x, Err(e) => 0 - e }; let n: integer = match check(8) { Ok(x) => x, Err(e) => 0 - e }; print!("{} {}", m, n);
    let me: Meters = 4mtr; print!("{}", integer(me));
    let k: unsigned<4> = 0b1010; let k2: signed<8> = -100; print!("{} {} {} {}", k, k + 7, k2 / 7, k2 >> 2);
    print!("{} {} {}", k[3], unsigned<8>(200) + unsigned<8>(100), unsigned<8>(3) and 6);
    let f: float<16, 10> = float<16, 10>(1.5); let fx: ufixed<8, 4> = ufixed<8, 4>(2.25); let fy: sfixed<8, 4> = sfixed<8, 4>(-1.5); print!("{} {} {}", f + f, fx, fy);
    let ov: Option<unsigned<4>> = Some(k); print!("{}", match ov { Some(x) => integer(x), None => 0 });
    let i2: integer = r; print!("{}", i2);
    assert!(q == 12, "q {}", q); await clk.rising() for 2ns; print!("done");
  }
}
"##;

const PRINTED: &[&str] = &[
    "12 -6 '0' '1'",
    "'Z' 'U' 'U'",
    "5000000 1015000000 true",
    "4 15 1",
    "3000000 1",
    "1-2 3 true abc",
    "<3, 4> <5, 6> <1, 2> <6, 8> <-3, -4>",
    "false false true",
    "2 0",
    "4 -8",
    "8",
    "10 1 -14 -25",
    "'1' 44 2",
    "3 2.25 -1.5",
    "10",
    "202",
    "done",
];

/// `source` with each name in `names` spelled anew, outside comments,
/// strings, character literals and the `std::float` module path.
fn renamed(source: &str, names: &HashMap<&str, String>) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(first) = rest.chars().next() {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let quoted = |quote: char| {
            let mut escaped = false;
            rest[1..]
                .find(|c| {
                    let end = c == quote && !escaped;
                    escaped = c == '\\' && !escaped;
                    end
                })
                .map_or(rest.len(), |at| at + 2)
        };
        let length = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if first == '"' {
            quoted('"')
        } else if first == '\'' {
            quoted('\'')
        } else if word(first) {
            rest.find(|c| !word(c)).unwrap_or(rest.len())
        } else {
            first.len_utf8()
        };
        let (token, tail) = rest.split_at(length);
        match names.get(token) {
            Some(name) if !out.ends_with("std::") => out.push_str(name),
            _ => out.push_str(token),
        }
        rest = tail;
    }
    out
}

fn copy_std(from: &Path, to: &Path, names: &HashMap<&str, String>) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_std(&path, &target, names);
        } else {
            let text = std::fs::read_to_string(&path).unwrap();
            std::fs::write(target, renamed(&text, names)).unwrap();
        }
    }
}

/// Rename `hooks` in `core`, `std` and the program, and return what is wrong.
fn problem(hooks: &[&'static str]) -> Option<String> {
    let tag = |sum: &str| {
        let prefix = if hooks.contains(&sum) { "Renamed" } else { "" };
        format!("{prefix}{sum}__Tag")
    };
    let names: HashMap<&'static str, String> = hooks
        .iter()
        .map(|hook| (*hook, format!("Renamed{hook}")))
        // The tag enum `syntax::sum` names after a payload enum.
        .chain([
            ("Option__Tag", tag("Option")),
            ("Result__Tag", tag("Result")),
        ])
        .collect();
    let label = if hooks.len() == 1 { hooks[0] } else { "all" };
    let directory =
        std::env::temp_dir().join(format!("siox_lang_role_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    let library = directory.join("std");
    copy_std(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")),
        &library,
        &names,
    );
    let program = renamed(PROGRAM, &names);
    TEST_CORE.with(|edit| {
        *edit.borrow_mut() = Some(Box::new(move |source| renamed(source, &names).leak()));
    });
    let binary = directory.join("test.bin");
    // On this thread: `compile` would start one without the edited `core`.
    let compilation = Compiler::new(&library).compile_here(
        CompileRequest::new(
            SourceInput::memory(directory.join("input.siox"), program),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    TEST_CORE.with(|edit| *edit.borrow_mut() = None);
    let result = if compilation.succeeded() {
        let output = std::process::Command::new(&binary).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| {
                !line.is_empty() && !line.starts_with("running ") && !line.starts_with("test ")
            })
            .collect();
        (!output.status.success() || lines != PRINTED).then(|| format!("{label}: {text}"))
    } else {
        Some(format!(
            "{label}: {}\n{:?}",
            compilation.render_diagnostics(),
            compilation.failure
        ))
    };
    std::fs::remove_dir_all(directory).unwrap();
    result
}

/// Every hook on its own, then all of them. `BinaryOperator` and
/// `UnaryOperator` are not here: the parser reads the symbols their impls
/// declare before any name is resolved, so the two names are grammar.
#[test]
fn a_renamed_hook_keeps_its_role() {
    let hooks = [
        // std
        "time",
        "Vec",
        "String",
        "ULogic",
        "Logic",
        "Bit",
        "unsigned",
        "signed",
        "ufixed",
        "sfixed",
        "float", // core
        "Option",
        "Result",
        "Bool",
        "Default",
        "From",
        "Assign",
        "Eq",
        "Ord",
        "Display",
        "Formatter",
        "Add",
        "Sub",
        "Mul",
        "Div",
        "Rem",
        "Shl",
        "Shr",
        "And",
        "Or",
        "Not",
        "Neg",
        "Prefix",
        "Suffix",
        "Range",
        "Iterator",
        "IntoIterator",
        "Index",
        "IndexAssign",
        "Boolean",
        "Resolve",
        "LogicEncoding",
    ];
    let problems: Vec<String> = hooks.iter().filter_map(|hook| problem(&[hook])).collect();
    assert!(problems.is_empty(), "{}", problems.join("\n----\n"));
    assert_eq!(problem(&hooks), None);
}

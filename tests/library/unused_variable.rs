//! The `unused_variable` lint (W-P023), rustc's `unused_variables`.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use siox::diag::{lints::Level, Applicability, Diagnostic, Severity};

fn compile(source: &str, lints: Vec<(Level, String)>) -> Vec<Diagnostic> {
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(
            CompileRequest::new(
                SourceInput::memory("/virtual/m.siox", source.to_string()),
                Emit::Metadata,
            )
            .with_lint_levels(lints),
        )
        .diagnostics
        .diagnostics()
        .to_vec()
}

/// Every diagnostic's message, in order.
fn messages(source: &str) -> Vec<String> {
    compile(source, Vec::new())
        .into_iter()
        .map(|d| d.message)
        .collect()
}

fn unused(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| format!("unused variable: `{name}`"))
        .collect()
}

/// `source` with every machine-applicable edit made, last first.
fn fixed(source: &str) -> String {
    let mut edits: Vec<_> = compile(source, Vec::new())
        .into_iter()
        .flat_map(|d| d.suggestions)
        .inspect(|s| assert_eq!(s.applicability, Applicability::MachineApplicable))
        .flat_map(|s| s.edits)
        .collect();
    edits.sort_by_key(|edit| std::cmp::Reverse(edit.span.start));
    let mut text = source.to_string();
    for edit in edits {
        text.replace_range(
            edit.span.start as usize..edit.span.end as usize,
            &edit.replacement,
        );
    }
    text
}

const VARIABLES: &str = "module m;
enum Op { Nop, Write { addr: integer, data: integer }, Pair((integer, integer)), One(integer), Two(integer) }
fn both(a: integer, b: integer) -> integer {
    let d: integer = a + 1;
    let (q, r): (integer, integer) = (a, 2);
    for i in 0..3 {}
    return a + r;
}
fn pick(op: Op) -> integer {
    return match op {
        Op::Write { addr, data } => addr,
        Op::Pair((x, y)) => y,
        Op::One(n) | Op::Two(n) => 1,
        Op::Nop => 0,
    };
}
struct Holder { pub value: integer }
trait Reads { fn read(at: integer) -> integer; fn other(other_at: integer) -> integer { return 1; } }
impl Reads for Holder { fn read(place: integer) -> integer { return value; } }
#[test] entity Tb {}
impl Tb { process {
    let h: Holder = { .value = 1 };
    let t: integer = both(1, 2) + pick(Op::Nop);
    let shown: Option<integer> = Some(2);
    match shown { Some(inner) => {} None => {} }
    let nested: Option<Option<integer>> = Some(None);
    match nested { Some(None) => {} Some(Some(_)) => {} None => {} }
    print!(\"{}\", h.read(1) + h.other(1));
} }
";

#[test]
fn every_kind_of_variable_is_reported_where_it_is_declared() {
    assert_eq!(
        messages(VARIABLES),
        unused(&["b", "d", "q", "i", "data", "x", "n", "other_at", "place", "t", "inner"])
    );
}

#[test]
fn the_suggested_edits_silence_it() {
    let fixed = fixed(VARIABLES);
    assert!(fixed.contains("{ addr, data: _ }"), "{fixed}");
    assert!(fixed.contains("Op::One(_n) | Op::Two(_n)"), "{fixed}");
    assert!(fixed.contains("let (_q, r)"), "{fixed}");
    assert_eq!(messages(&fixed), Vec::<String>::new(), "{fixed}");
}

#[test]
fn a_hardware_process_has_variables_and_registers() {
    // `last` is read only above its assignment: in the next cycle.
    let source = "module m;
entity E { clk: Bit in, d: Bit in, q: Bit out, seen: Logic out }
impl E {
    process {
        static let last: Bit = '0';
        static let count: unsigned<4> = 0;
        static let lost: Bit = '0';
        if clk.rising() {
            let spare: Bit = d;
            q = last;
            last = d;
            count = count + 1;
            seen = count[0];
            lost = d;
        }
    }
}
";
    assert_eq!(
        messages(source),
        [
            "variable `lost` is assigned to, but never used".to_string(),
            "unused variable: `spare`".to_string(),
        ]
    );
}

#[test]
fn a_mention_anywhere_is_a_read() {
    let source = "module m;
macro twice($x: expr) { $x + $x }
fn width(shape: unsigned) -> integer { return shape::length; }
fn put(target: integer) { target = 3; }
fn nested(flag: Bool, limit: integer) -> integer {
    let total: integer = 0;
    let step: integer = 2;
    let slot: [integer; 2] = [0, 0];
    if flag { while total < limit { total = total + step; } }
    slot[0] = total;
    return twice!(step);
}
#[test] entity Tb {}
impl Tb { process {
    let bits: unsigned<8> = 0;
    let delay: time = 5ns;
    let shown: integer = 4;
    let low: integer = 1;
    let picked: integer = match shown { 0..3 => low, _ => 0 };
    let message: integer = 3;
    await delay;
    put(message);
    assert!(width(bits) == 8, \"no\");
    print!(\"{:>4} {}\", shown, nested(Bool::true, picked));
} }
";
    assert_eq!(messages(source), Vec::<String>::new());
}

#[test]
fn what_is_not_a_variable_is_not_reported() {
    let source = "module m;
extern \"C\" { fn putchar(c: integer) -> integer; }
trait Shape { fn area(scale: integer) -> integer; }
const LIMIT: integer = 3;
entity Inner { a: Bit in }
impl Inner { let kept: Bit = '0'; }
#[test] entity Tb {}
impl Tb {
    let a: Bit = '0';
    for k in 0..1 { let u: Inner = { .a = a }; }
    process { let _spare: integer = 1; for _ in 0..1 {} let (_, _b): (integer, integer) = (1, 2); }
}
";
    let variables: Vec<_> = compile(source, Vec::new())
        .into_iter()
        .filter(|d| d.code == Some("W-P023"))
        .map(|d| d.message)
        .collect();
    assert_eq!(variables, Vec::<String>::new());
}

#[test]
fn an_inner_name_shadows_an_outer_one() {
    let source = "module m;
fn f(x: integer) -> integer {
    if x == 1 { let y: integer = 1; return y; }
    let y: integer = 2;
    for x in 0..1 { let z: integer = x; }
    return 0;
}
";
    let found = messages(source);
    assert_eq!(found, unused(&["y", "z"]));
}

#[test]
fn a_macro_is_reported_once_and_only_in_its_own_module() {
    let source = "module m;
macro spare($v: expr) { let extra: integer = $v; }
fn f() { spare!(1); spare!(2); }
";
    assert_eq!(messages(source), unused(&["extra"]));
    // The user of another module's macro can't rename what is in it, only what
    // they gave it.
    let dir = std::env::temp_dir().join(format!("siox_unused_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let helper = "module helper;
pub macro spare($name: ident) { let $name: integer = 1; let extra: integer = 2; }
";
    std::fs::write(dir.join("helper.siox"), helper).unwrap();
    let user = "module user;
use helper::spare;
fn f() { spare!(mine); }
";
    let found =
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
            SourceInput::memory(dir.join("user.siox"), user.to_string()),
            Emit::Metadata,
        ));
    let found: Vec<_> = (found.diagnostics.diagnostics().iter())
        .map(|d| d.message.clone())
        .collect();
    assert_eq!(found, unused(&["mine"]));
}

#[test]
fn one_mistake_has_one_finding() {
    // Without the unused variable the second assignment is a dead one.
    let hardware = |read: &str| {
        format!(
            "module m;
entity E {{ a: Bit in, q: Bit out }}
impl E {{ process {{ let t: Bit; t = a; t = '0'; q = {read}; }} }}
"
        )
    };
    assert_eq!(
        messages(&hardware("a")),
        ["variable `t` is assigned to, but never used"]
    );
    let dead = messages(&hardware("t"));
    assert!(dead.len() == 1 && dead[0].contains("no effect"), "{dead:?}");
}

#[test]
fn an_error_is_not_joined_by_what_it_may_cause() {
    let source = "module m;
fn f() -> integer { let count: integer = 1; return coumt; }
";
    let found = compile(source, Vec::new());
    assert!(found.iter().all(|d| d.severity == Severity::Error));
    assert!(!found.is_empty());
}

#[test]
fn it_has_levels_like_any_lint() {
    let body = "fn f() { let a: integer = 1; #[allow(unused_variable)] let b: integer = 1; }\n";
    let source = format!("module m;\n{body}");
    assert_eq!(messages(&source), unused(&["a"]));
    let denied = compile(&source, vec![(Level::Deny, "unused_variable".to_string())]);
    assert_eq!(denied.len(), 1);
    assert_eq!(denied[0].severity, Severity::Error);
    assert_eq!(denied[0].code, Some("W-P023"));
    let allowed = format!("module m;\n#![allow(unused_variable)]\n{body}");
    assert_eq!(messages(&allowed), Vec::<String>::new());
    // Another denied lint is no reason to be silent.
    let two = format!("module m;\nfn g<T>() {{}}\n{body}");
    assert_eq!(
        compile(&two, vec![(Level::Deny, "warnings".to_string())]).len(),
        2
    );
}

/// From source, with a stored std and with a compiled library the program is
/// told the same, and never of the library's own code.
#[cfg(feature = "llvm")]
#[test]
fn a_compiled_library_changes_nothing() {
    let dir = std::env::temp_dir().join(format!("siox_unused_library_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base = "module base;
pub macro spare($name: ident) { let $name: integer = 1; let extra: integer = 2; }
pub enum Op { Nop, Add { by: integer } }
pub fn ignore<T>(value: T) -> integer { let own: integer = 1; return 0; }
";
    let app = "module app;
use base::{spare, ignore, Op};
fn f(op: Op, x: integer) -> integer {
    spare!(mine);
    let _kept: integer = ignore(1);
    return match op { Op::Add { by } => 1, Op::Nop => Some(2).unwrap() };
}
#[test] entity Tb {}
impl Tb { process { let last: integer = 0; last = f(Op::Nop, 3); } }
";
    std::fs::write(dir.join("base.siox"), base).unwrap();
    std::fs::write(dir.join("app.siox"), app).unwrap();
    let sioxc = |cache: &str, arguments: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(arguments)
            .args(["--emit", "metadata"])
            .env("SIOX_CACHE_DIR", cache)
            .current_dir(&dir)
            .output()
            .unwrap();
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        assert!(output.status.success(), "{text}");
        let start = text.find("warning[").unwrap_or(text.len());
        text[start..].to_string()
    };
    let read = sioxc("", &["app.siox", "--module", "base=base.siox"]);
    for name in ["mine", "by", "x", "last"] {
        assert!(read.contains(&format!("`{name}`")), "{name}: {read}");
    }
    assert_eq!(read.matches("warning[").count(), 4, "{read}");
    let own = sioxc("", &["base.siox", "-o", "base.smeta"]);
    assert_eq!(own.matches("warning[").count(), 2, "{own}");
    std::fs::remove_file(dir.join("base.siox")).unwrap();
    // The second build with a cache reads what the first one stored.
    for cache in ["", "cache", "cache"] {
        let compiled = sioxc(cache, &["app.siox", "--extern", "base=base.smeta"]);
        assert_eq!(compiled, read, "cache `{cache}`");
    }
}

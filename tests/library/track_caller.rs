//! `#[track_caller]`: a failure in the function is reported where it was
//! called, however the call is run, as Rust's `Location::caller()` has it.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use siox::ir::Calls;
use std::path::{Path, PathBuf};
use std::process::Command;

fn directory(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_track_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Stands before what a failure is reported at.
const HERE: &str = "/*!*/";

/// Each way of running a call: chosen, never expanded, always, for a debugger.
const WAYS: [(Calls, bool); 4] = [
    (Calls::Chosen, false),
    (Calls::Called, false),
    (Calls::InPlace, false),
    (Calls::Chosen, true),
];

/// Build the tests of `source`, `main.siox`, in `dir`.
fn build(dir: &Path, source: &str, (calls, debug): (Calls, bool)) -> PathBuf {
    let binary = dir.join("tests");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("main.siox"), source),
            Emit::TestExecutable,
        )
        .with_tests(true)
        .with_debug(debug)
        .with_calls(calls)
        .with_output(&binary),
    );
    let said = compilation.render_diagnostics();
    assert!(compilation.succeeded(), "{calls:?} {debug}: {said}");
    binary
}

/// What the test `name` of `binary` prints.
fn run(binary: &Path, name: &str) -> String {
    let output = Command::new(binary).arg(name).output().unwrap();
    String::from_utf8_lossy(&output.stdout).to_string() + &String::from_utf8_lossy(&output.stderr)
}

/// How the first [`HERE`] after `from` in `source` is reported.
fn place(source: &str, from: &str) -> String {
    let start = source.find(from).unwrap();
    let at = start + source[start..].find(HERE).unwrap() + HERE.len();
    let line = source[..at].matches('\n').count() + 1;
    let column = at - source[..at].rfind('\n').unwrap();
    format!("main.siox:{line}:{column}\n")
}

/// Build `declared` and a test entity for each `(name, statements, message)`,
/// and run each: it says the message and names the first [`HERE`] after its
/// `entity` line, in every one of [`WAYS`]. No name may be part of another.
fn check(program: &str, declared: &str, tests: &[(&str, &str, &str)]) {
    let mut source = format!(
        "module {program};\nuse std::sim::*;\nuse std::bits::*;\nuse std::fs;\n{declared}\n"
    );
    for (name, statements, _) in tests {
        source += &format!(
            "#[test] entity {name} {{}}\nimpl {name} {{ process {{\n{statements}\n}} }}\n"
        );
    }
    let dir = directory(program);
    let mut wrong = String::new();
    for way in WAYS {
        let binary = build(&dir, &source, way);
        for (name, _, message) in tests {
            let text = run(&binary, name);
            let place = place(&source, &format!("entity {name} "));
            if !text.contains(message) || !text.contains(&place) {
                wrong += &format!("{way:?} {name}: want {message} at {place}{text}\n");
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// Functions that fail in each way, tracked and not.
const FAILING: &str = r#"
pub struct Meters(integer);
impl Div<Meters, integer> for Meters {
    #[track_caller]
    fn div(rhs: Meters) -> integer { return integer(self) / integer(rhs); }
}
impl Neg<Meters> for Meters {
    #[track_caller]
    fn neg() -> Meters { return Meters(1 / integer(self)); }
}
impl Rem<Meters, integer> for Meters {
    #[track_caller]
    fn rem(rhs: Meters) -> integer {
        if integer(rhs) == 0 { error!("no meters"); }
        return integer(self) % integer(rhs);
    }
}
struct Ring { pub n: integer }
impl Rem<Ring, integer> for Ring {
    #[track_caller]
    fn rem(rhs: Ring) -> integer {
        if rhs.n == 0 { error!("no remainder"); }
        return n % rhs.n;
    }
}
struct Counter { pub n: integer }
impl Counter {
    #[track_caller]
    pub fn step(by: integer) { if by == 0 { error!("no step"); } n = n + by; }
    #[track_caller]
    pub fn share(of: integer) -> integer { return of / n; }
    #[track_caller]
    pub static fn new(n: integer) -> Counter { assert!(n > 0, "no counter"); return { .n = n }; }
}
#[track_caller] fn inverse(x: integer) -> integer { return 7 / x; }
#[track_caller] #[inline(never)]
fn kept(x: integer) -> integer { return 7 / x + x * 3 - x * x + 5 * x; }
#[track_caller] fn looped(x: integer) -> integer {
    let n: integer = 0;
    for i in 0..2 { n = n + i; if n > 90 { return n; } }
    return n + 7 / x;
}
#[track_caller] fn picked(i: integer) -> integer {
    let a: [integer; 3] = [1, 2, 3];
    let n: integer = 0;
    for k in 0..2 { n = n + k; if n > 90 { return n; } }
    return n + a[i];
}
#[track_caller] fn ranged(i: integer) -> integer {
    let d: integer<0..9> = 0;
    let n: integer = 0;
    for k in 0..2 { n = n + k; if n > 90 { return n; } }
    d = i;
    return n + d;
}
#[track_caller] fn digit(i: integer) -> integer<0..9> { return i; }
#[track_caller] fn whole(x: real) -> integer { return integer(x * x * x); }
#[track_caller] fn stored(n: integer) -> integer { let u: unsigned<4> = n; return integer(u); }
#[track_caller] fn returned(n: integer) -> unsigned<4> { return n; }
#[track_caller] fn number(u: unsigned<80>) -> integer { return integer(u); }
#[track_caller] fn save(text: String) { fs::write("no/such/directory", text); }
#[track_caller] fn load(path: String) -> integer { let text: String = read<String>(path); return text.len(); }
#[track_caller] fn element(v: Vec<integer>, i: integer) -> integer { return v[i]; }
#[track_caller] fn equal(a: integer, b: integer) -> integer { assert_eq!(a, b); return a; }
#[track_caller] fn never(x: integer) -> integer { if x == 0 { unreachable!(); } return x; }
#[track_caller] fn later(x: integer) -> integer { if x == 0 { todo!(); } return x; }
#[track_caller] fn warned(x: integer) -> integer { warn!(x != 0, "careful"); return x; }
#[track_caller] fn same<T: Eq<T>>(a: T, b: T) -> integer { if a != b { error!("not the same"); } return 1; }
#[track_caller] fn outer(x: integer) -> integer { return inverse(x) + 1; }
#[track_caller] fn outermost(x: integer) -> integer { let y: integer = looped(x); return outer(y - y); }
#[track_caller] fn first(v: Vec<integer>) -> integer { return v.first().unwrap(); }
#[track_caller] fn down(n: integer) -> integer { if n == 0 { return 1 / n; } return down(n - 1) + 1; }
#[track_caller] fn count(n: integer) -> integer {
    let t: integer = 0;
    for i in 0..1 { t = t + i; }
    if n == 0 { error!("reached 0"); }
    return count(n - 1) + t;
}
#[track_caller] fn deep(n: integer) -> integer {
    let t: integer = 0;
    for i in 0..1 { t = t + i; }
    if n < 3 { t = t + inverse(n); }
    return deep(n - 1) + t;
}
#[track_caller] fn deeper(n: integer) -> integer { if n < -3 { return 0; }
    if n < 3 { return deeper(n - 1 + inverse(n) * 0); }
    return deeper(n - 1);
}
#[track_caller] fn around(n: integer) -> integer;
fn between(n: integer) -> integer { let r: integer = /*!*/around(n - 1); return r + 1; }
#[track_caller] fn around(n: integer) -> integer {
    let t: integer = 0;
    for i in 0..1 { t = t + i; }
    if n == 0 { error!("came round"); }
    return between(n) + t;
}
"#;

const Z: &str = "let z: integer = 0;";

#[test]
fn a_failure_is_reported_at_the_call() {
    let tests = [
        (
            "Inverse",
            "print!(\"{}\", /*!*/inverse(z));",
            "division by zero",
        ),
        (
            "Kept",
            "print!(\"{} {}\", kept(1), 1 + /*!*/kept(z));",
            "division by zero",
        ),
        (
            "Looped",
            "print!(\"{}\", looped(1)); print!(\"{}\", /*!*/looped(z));",
            "division by zero",
        ),
        (
            "Picked",
            "print!(\"{}\", picked(1)); print!(\"{}\", /*!*/picked(z + 5));",
            "index 5 is outside declared range 0..2",
        ),
        (
            "Ranged",
            "print!(\"{}\", ranged(1)); print!(\"{}\", /*!*/ranged(z + 12));",
            "`d` left its range 0..9 (it was 12)",
        ),
        (
            "Digit",
            "print!(\"{}\", /*!*/digit(z + 12));",
            "value 12 is outside declared range 0..9",
        ),
        (
            "Whole",
            "let x: real = 1000000000000.0; print!(\"{}\", /*!*/whole(x));",
            "does not fit in 64 bits",
        ),
        ("Stored", "print!(\"{}\", stored(z + 15)); print!(\"{}\", /*!*/stored(z + 16));", "a number does not fit the vector"),
        ("Returned", "print!(\"{}\", /*!*/returned(z + 16));", "a number does not fit the vector"),
        ("Number", "let u: unsigned<80> = 1; print!(\"{}\", number(u)); print!(\"{}\", /*!*/number(u << 70));", "does not fit in 64 bits"),
        ("Saved", "/*!*/save(\"x\");", "no/such/directory"),
        ("Loaded", "print!(\"{}\", /*!*/load(\"no/such/file\"));", "no/such/file"),
        ("Element", "let v: Vec<integer>; v.push(1); print!(\"{}\", element(v, z)); print!(\"{}\", /*!*/element(v, z + 5));", "index 5"),
        (
            "Equal",
            "print!(\"{}\", equal(0, z)); print!(\"{}\", /*!*/equal(1, z));",
            "left: 1, right: 0",
        ),
        (
            "Never",
            "print!(\"{}\", /*!*/never(z));",
            "entered unreachable code",
        ),
        (
            "Later",
            "print!(\"{}\", /*!*/later(z));",
            "not yet implemented",
        ),
        ("Warned", "print!(\"{}\", /*!*/warned(z));", "careful"),
        (
            "SameInteger",
            "print!(\"{}\", same(z, 0)); print!(\"{}\", /*!*/same(z, 1));",
            "not the same",
        ),
        (
            "SameVector",
            "let u: unsigned<8> = 3; let w: unsigned<8> = 4; print!(\"{}\", /*!*/same(u, w));",
            "not the same",
        ),
    ]
    .map(|(name, body, message)| (name, format!("{Z} {body}"), message));
    let tests: Vec<_> = (tests.iter())
        .map(|(name, body, message)| (*name, body.as_str(), *message))
        .collect();
    check("places", FAILING, &tests);
}

/// An operator's call is where the kernel's own operator fails: at its left
/// operand. A method's is its name, which may be lines below its receiver.
#[test]
fn operators_and_methods_are_called_where_they_are_written() {
    check(
        "operators",
        FAILING,
        &[
            ("Kernel", "let z: integer = 0; let k: integer = 1 + /*!*/7 / z; print!(\"{}\", k);", "division by zero"),
            ("Quotient", "let m: Meters = Meters(7); let z: Meters = Meters(0); let k: integer = 1 + /*!*/m / z; print!(\"{}\", k);", "division by zero"),
            ("Bracketed", "let m: Meters = Meters(1); let z: Meters = Meters(0); let k: integer = 1 + /*!*/(-m) / z; print!(\"{}\", k);", "division by zero"),
            ("Remainder", "let m: Ring = { .n = 7 }; let z: Ring = { .n = 0 }; let k: integer = 1 + /*!*/m % z; print!(\"{}\", k);", "no remainder"),
            ("Negated", "let z: Meters = Meters(0); let k: Meters = /*!*/-z; print!(\"{}\", integer(k));", "division by zero"),
            ("Newtype", "let m: Meters = Meters(7); let z: Meters = Meters(0); let k: integer = 1 + /*!*/m % z; print!(\"{}\", k);", "no meters"),
            ("Stepped", "let c: Counter = { .n = 1 }; c.step(2); c.\n  /*!*/step(0);", "no step"),
            ("Shared", "let c: Counter = { .n = 0 };\n let k: integer = c\n  ./*!*/share(4); print!(\"{}\", k);", "division by zero"),
            ("Made", "let c: Counter = /*!*/Counter::new(0); print!(\"{}\", c.n);", "no counter"),
            ("Time", "let t: time = 5ns; let z: integer = 0; let u: time = /*!*/t / z; print!(\"{}\", integer(u));", "division by zero"),
            ("LongTime", "let t: time = 9000s; let u: time = /*!*/t + t; print!(\"{}\", integer(u));", "does not fit in 64 bits"),
            ("Ratio", "let t: time = 5ns; let z: time = 0ns; print!(\"{}\", /*!*/t / z);", "division by zero"),
        ],
    );
}

/// The caller of a function called by a tracked one is that one's caller.
#[test]
fn a_tracked_caller_passes_its_own_caller_on() {
    check(
        "chains",
        FAILING,
        &[
            (
                "Outer",
                "let z: integer = 0; print!(\"{}\", outer(1)); print!(\"{}\", /*!*/outer(z));",
                "division by zero",
            ),
            (
                "Most",
                "let o: integer = 1; print!(\"{}\", /*!*/outermost(o));",
                "division by zero",
            ),
            (
                "First",
                "let v: Vec<integer>; print!(\"{}\", /*!*/first(v));",
                "called `unwrap` on `None`",
            ),
            (
                "Down",
                "let n: integer = 3; print!(\"{}\", /*!*/down(n));",
                "division by zero",
            ),
            (
                "Count",
                "let n: integer = 3; print!(\"{}\", /*!*/count(n));",
                "reached 0",
            ),
            (
                "Deep",
                "let n: integer = 4; print!(\"{}\", /*!*/deep(n));",
                "division by zero",
            ),
            (
                "Sunk",
                "let n: integer = 9; print!(\"{}\", /*!*/deeper(n));",
                "division by zero",
            ),
            (
                "Around",
                "let n: integer = 0; print!(\"{}\", /*!*/around(n));",
                "came round",
            ),
        ],
    );
}

#[test]
fn a_function_without_the_directive_is_reported_itself() {
    let dir = directory("plain");
    let source = "module plain;\n\
        #[track_caller] fn inverse(x: integer) -> integer { return 7 / x; }\n\
        #[inline(never)] fn bare(x: integer) -> integer { return 7 / x; }\n\
        fn plain(x: integer) -> integer { return inverse(x); }\n\
        #[track_caller] fn through(x: integer) -> integer { return plain(x) + 1; }\n\
        #[track_caller] fn over(x: integer) -> integer { return bare(x) + 1; }\n\
        #[test] entity Through {}\n\
        impl Through { process { let z: integer = 0; print!(\"{}\", through(z)); } }\n\
        #[test] entity Over {}\n\
        impl Over { process { let z: integer = 0; print!(\"{}\", over(z)); } }\n";
    for way in WAYS {
        let binary = build(&dir, source, way);
        for (name, place) in [("Through", "main.siox:4:42"), ("Over", "main.siox:3:58")] {
            let text = run(&binary, name);
            assert!(text.contains(place), "{way:?} {name}: {text}");
        }
    }
}

/// One body, or frame, is called from two places: by the test and by a function
/// it calls that is not tracked.
#[test]
fn recursion_through_an_untracked_function_ends_the_chain() {
    let source = format!(
        "module mutual;\nuse std::fs;\n{FAILING}#[test] entity T {{}}\nimpl T {{ process {{ \
         let n: integer = 2; print!(\"{{}}\", around(n)); }} }}\n"
    );
    let dir = directory("mutual");
    for way in WAYS {
        let text = run(&build(&dir, &source, way), "T");
        let place = place(&source, "fn between(");
        assert!(
            text.contains("came round") && text.contains(&place),
            "{way:?} {place}{text}"
        );
    }
}

/// What fails in an argument is the caller's own, also where a function that
/// is tracked is given it; what fails in the function on it is the call's.
#[test]
fn an_argument_that_fails_is_reported_itself() {
    let declared = format!(
        "{FAILING}#[track_caller] fn lazy(u: integer, a: integer) -> integer {{\n\
         if u == 0 {{ return 1; }} return 7 / a; }}\n\
         #[track_caller] fn hands(u: integer, a: integer) -> integer {{ return lazy(u, 7 / a) + 1; }}\n"
    );
    check(
        "arguments",
        &declared,
        &[
            ("Given", "let u: integer = 1; let z: integer = 0; print!(\"{}\", lazy(u, /*!*/8 / z));", "division by zero"),
            ("Read", "let u: integer = 1; let z: integer = 0; print!(\"{}\", lazy(z, z)); print!(\"{}\", /*!*/lazy(u, z * 8));", "division by zero"),
            ("Handed", "let u: integer = 1; let z: integer = 0; print!(\"{}\", /*!*/hands(u, z));", "division by zero"),
            ("Wrapped", "let u: integer = 1; let z: integer = 0; print!(\"{}\", lazy(u, /*!*/inverse(z)));", "division by zero"),
            ("Overflown", "let m: integer = 9223372036854775807; let u: integer = 1; print!(\"{}\", lazy(u, /*!*/m + u));", "does not fit in 64 bits"),
        ],
    );
}

/// The vectors' and fixed point's division is std's, whose check is written
/// in the operator.
#[test]
fn a_vector_division_by_zero_is_reported_at_the_operator() {
    let declared = r#"
use std::fixed::*;
use std::math;
#[track_caller] fn wide<W: integer>(a: unsigned<W>, b: unsigned<W>) -> unsigned<W> { return a / b; }
#[track_caller] fn any<T: Div<T, T>>(a: T, b: T) -> T { return a / b; }
"#;
    let u = "let a: unsigned<8> = 7; let z: unsigned<8> = 0;";
    let s = "let a: signed<8> = -7; let z: signed<8> = 0;";
    let l = "let a: unsigned<200> = 7; let z: unsigned<200> = 0;";
    let i = "let a: integer = 7; let z: integer = 0;";
    let f = "let a: ufixed<8, 4> = ufixed<8, 4>(3.5); let z: ufixed<8, 4> = ufixed<8, 4>(0.0);";
    let g =
        "let a: sfixed<48, 24> = sfixed<48, 24>(3.5); let z: sfixed<48, 24> = sfixed<48, 24>(0.0);";
    let tests = [
        ("UnsignedDiv", u, "print!(\"{}\", 1 + /*!*/a / z);"),
        ("UnsignedRem", u, "print!(\"{}\", 1 + /*!*/a % z);"),
        ("SignedDiv", s, "print!(\"{}\", 1 + /*!*/a / z);"),
        ("SignedRem", s, "print!(\"{}\", 1 + /*!*/a % z);"),
        ("Bracketed", s, "print!(\"{}\", /*!*/(a + 1) / z);"),
        (
            "Long",
            l,
            "let q: unsigned<200> = /*!*/a / z; print!(\"{}\", q);",
        ),
        (
            "Assigned",
            u,
            "print!(\"{}\", a); /*!*/a /= z; print!(\"{}\", a);",
        ),
        (
            "AssigningRem",
            s,
            "print!(\"{}\", a); /*!*/a %= z; print!(\"{}\", a);",
        ),
        ("Condition", u, "if /*!*/a / z == 0 { print!(\"0\"); }"),
        ("Generic", u, "print!(\"{}\", /*!*/wide(a, z));"),
        ("AnyType", s, "print!(\"{}\", /*!*/any(a, z));"),
        ("MathRem", s, "print!(\"{}\", /*!*/math::rem(a, z));"),
        ("MathMod", s, "print!(\"{}\", /*!*/math::mod(a, z));"),
        ("IntegerMod", i, "print!(\"{}\", /*!*/math::mod(a, z));"),
        ("Ufixed", f, "print!(\"{}\", /*!*/a / z);"),
        ("Sfixed", g, "print!(\"{}\", /*!*/a / z);"),
    ]
    .map(|(name, lets, body)| (name, format!("{lets} {body}")));
    let tests: Vec<_> = (tests.iter())
        .map(|(name, body)| (*name, body.as_str(), "division by zero"))
        .collect();
    check("vectors", declared, &tests);
}

/// The same in a design, and in a function that is not tracked.
#[test]
fn a_design_reports_its_own_vector_division() {
    let functions = "
fn half(a: unsigned<8>, b: unsigned<8>) -> unsigned<8> { return /*!*/a / b; }
#[track_caller] fn quarter(a: unsigned<8>, b: unsigned<8>) -> unsigned<8> { return a / b; }
";
    let bodies = [
        ("Connected", "unsigned<8>", "q = /*!*/a / b;"),
        ("Remainder", "signed<8>", "q = 1 + /*!*/a % b;"),
        ("Combined", "signed<8>", "process { q = /*!*/a / b; }"),
        (
            "Clocked",
            "unsigned<8>",
            "process { if clk.rising() { q = 1 + /*!*/a / b; } }",
        ),
        (
            "Assigning",
            "unsigned<8>",
            "process { let t: unsigned<8> = a; /*!*/t /= b; q = t; }",
        ),
        ("Called", "unsigned<8>", "q = half(a, b);"),
        ("Tracked", "unsigned<8>", "q = /*!*/quarter(a, b);"),
    ];
    let dir = directory("division");
    for (entity, ty, body) in bodies {
        let source = format!(
            "module division;\nuse std::logic::*;\nuse std::bits::*;\n{functions}\
             entity {entity} {{ clk: Bit in, a: {ty} in, b: {ty} in, q: {ty} out }}\n\
             impl {entity} {{ {body} }}\n\
             #[test] entity T {{}}\nimpl T {{\n\
             let clk: Bit; let a: {ty} = 12; let b: {ty} = 4; let q: {ty};\n\
             let dut: {entity} = {{ .clk = clk, .a = a, .b = b, .q = q }};\n\
             process {{ await 1ns; b = 0; await 1ns; clk = '1'; await 1ns; print!(\"after\"); }} }}\n"
        );
        let blamed = match entity {
            "Called" => "fn half(".to_string(),
            _ => format!("impl {entity} "),
        };
        let place = place(&source, &blamed);
        for way in WAYS {
            let text = run(&build(&dir, &source, way), "T");
            assert!(
                text.contains("division by zero") && text.contains(&place),
                "{entity} {way:?}: want {place}{text}"
            );
            assert!(!text.contains("after"), "{entity} {way:?}: {text}");
        }
    }
}

/// An index that a method or an operator of std is given.
#[test]
fn an_index_of_a_collection_is_the_callers() {
    let v = "let i: integer = 7; let v: Vec<integer>; v.push(1); v.push(2); v.push(3);";
    let m = "let i: integer = 7; let m: Vector<integer, 3> = [1, 2, 3];";
    let tests = [
        ("Insert", v, "v./*!*/insert(i, 4); print!(\"{}\", v.len());"),
        ("Remove", v, "print!(\"{}\", v./*!*/remove(i));"),
        ("TakeLast", v, "print!(\"{}\", v./*!*/swap_remove(i));"),
        ("Exchange", v, "v./*!*/swap(0, i); print!(\"{}\", v.len());"),
        ("Element", m, "print!(\"{}\", /*!*/m[i]);"),
    ]
    .map(|(name, lets, body)| (name, format!("{lets} {body}")));
    let tests: Vec<_> = (tests.iter())
        .map(|(name, body)| (*name, body.as_str(), "index 7"))
        .collect();
    check("indices", "use std::linalg::*;", &tests);
}

/// core's and std's own.
#[test]
fn the_library_reports_the_line_that_misuses_it() {
    check(
        "library",
        "",
        &[
            ("OptionUnwrap", "let o: Option<integer>;\n let k: integer = o./*!*/unwrap(); print!(\"{}\", k);", "called `unwrap` on `None`"),
            ("OptionExpect", "let o: Option<integer>;\n let k: integer = o./*!*/expect(\"a number\"); print!(\"{}\", k);", "a number"),
            ("OkUnwrap", "let r: Result<integer, integer> = Err(4);\n let k: integer = r./*!*/unwrap(); print!(\"{}\", k);", "called `unwrap` on an `Err`"),
            ("OkExpect", "let r: Result<integer, integer> = Err(4);\n let k: integer = r./*!*/expect(\"fine\"); print!(\"{}\", k);", "fine: 4"),
            ("ErrUnwrap", "let r: Result<integer, integer> = Ok(4);\n let k: integer = r./*!*/unwrap_err(); print!(\"{}\", k);", "called `unwrap_err` on an `Ok`"),
            ("ErrExpect", "let r: Result<integer, integer> = Ok(4);\n let k: integer = r./*!*/expect_err(\"bad\"); print!(\"{}\", k);", "bad: 4"),
            ("RadixInteger", "let s: String = \"12\"; let r: integer = 99;\n let k: integer = /*!*/integer::from_str_radix(s, r).unwrap(); print!(\"{}\", k);", "radix must lie in the range 2..36"),
            ("RadixUnsigned", "let s: String = \"12\"; let r: integer = 99;\n let k: unsigned<8> = /*!*/unsigned<8>::from_str_radix(s, r).unwrap(); print!(\"{}\", k);", "radix must lie in the range 2..36"),
            ("RadixSigned", "let s: String = \"12\"; let r: integer = 99;\n let k: signed<8> = /*!*/signed<8>::from_str_radix(s, r).unwrap(); print!(\"{}\", k);", "radix must lie in the range 2..36"),
        ],
    );
}

/// In a design: a process, an assignment and a function either calls.
#[test]
fn a_design_reports_its_own_line() {
    let declared = r#"
#[track_caller] fn inverse(x: integer) -> integer { return 7 / x; }
#[track_caller] #[inline(never)]
fn kept(x: integer) -> integer { return 7 / x + x * 3 - x * x + 5 * x; }
entity Assigned { x: integer in, y: integer out }
impl Assigned { y = 1 + /*!*/inverse(x); }
entity Processed { x: integer in, y: integer out }
impl Processed { process { if x == 5 { y = kept(6); } else { y = 1 + /*!*/kept(x); } } }
#[track_caller] fn entry(a: [integer; 3], i: integer) -> integer { return a[i]; }
entity Indexed { x: integer in, y: integer out }
impl Indexed { let a: [integer; 3] = [1, 2, 3]; process { y = /*!*/entry(a, x); } }
"#;
    let source = |entity: &str, bad: i32| {
        format!(
            "module design;\nuse std::sim::*;\n{declared}\n#[test] entity T {{}}\nimpl T {{\n\
             let x: integer = 1; let y: integer;\n\
             let dut: {entity} = {{ .x = x, .y = y }};\n\
             process {{ await 1ns; x = {bad}; await 1ns; }} }}\n"
        )
    };
    let dir = directory("design");
    for (entity, bad, message) in [
        ("Assigned", 0, "division by zero"),
        ("Processed", 0, "division by zero"),
        ("Indexed", 3, "index 3 is outside declared range 0..2"),
    ] {
        let source = source(entity, bad);
        let place = place(&source, &format!("impl {entity} "));
        for way in WAYS {
            let text = run(&build(&dir, &source, way), "T");
            assert!(
                text.contains(message) && text.contains(&place),
                "{entity} {way:?}: want {place}{text}"
            );
        }
    }
}

/// The functions come from a compiled library whose source is gone.
#[test]
fn a_function_of_a_compiled_library_reports_the_consumer() {
    let dir = directory("compiled");
    std::fs::write(
        dir.join("base.siox"),
        "module base;\nuse std::bits::unsigned;\n\
         #[track_caller] pub fn inverse(x: integer) -> integer { return 7 / x; }\n\
         #[track_caller] pub fn below(x: integer) -> integer {\n\
         let t: integer = 0; for i in 0..1 { t = t + i; }\n\
         if x > 3 { error!(\"too much\"); } return x + t; }\n\
         #[track_caller] pub fn over<W: integer>(a: unsigned<W>, b: unsigned<W>) -> unsigned<W> { return a / b; }\n\
         pub fn plain(x: integer) -> integer { return 1 + inverse(x); }\n",
    )
    .unwrap();
    let source = "module app;\nuse base::*;\nuse std::bits::unsigned;\n\
        #[test] entity Value {}\nimpl Value { process { let z: integer = 0; print!(\"{}\", /*!*/inverse(z)); } }\n\
        #[test] entity Body {}\nimpl Body { process { let z: integer = 4; print!(\"{}\", /*!*/below(z)); } }\n\
        #[test] entity Generic {}\nimpl Generic { process { let a: unsigned<8> = 7; let z: unsigned<8> = 0;\n\
        print!(\"{}\", /*!*/over(a, z)); } }\n\
        #[test] entity Inside {}\nimpl Inside { process { let z: integer = 0; print!(\"{}\", plain(z)); } }\n";
    std::fs::write(dir.join("main.siox"), source).unwrap();
    let sioxc = |arguments: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(arguments)
            .current_dir(&dir)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{arguments:?}: {said}");
    };
    let names = ["Value", "Body", "Generic", "Inside"];
    let runs = |library: &[&str]| {
        let ways = [&[][..], &["-g"]].map(|debug| {
            sioxc(&[&["main.siox", "--test", "-o", "tests"], library, debug].concat());
            names.map(|name| run(&dir.join("tests"), name))
        });
        ways.concat()
    };
    let from_source = runs(&["--module", "base=base.siox"]);
    sioxc(&["base.siox", "--emit", "metadata", "-o", "base.smeta"]);
    std::fs::remove_file(dir.join("base.siox")).unwrap();
    let compiled = runs(&["--extern", "base=base.smeta"]);
    assert_eq!(from_source, compiled);
    for (name, text) in names.iter().cycle().zip(&compiled) {
        let place = match *name {
            "Inside" => "base.siox:8:".to_string(),
            _ => place(source, &format!("entity {name} ")),
        };
        assert!(text.contains(&place), "{name}: want {place}{text}");
    }
}

/// std is checked once and read from where that is kept.
#[test]
fn a_stored_std_reports_the_program() {
    let dir = directory("stored");
    let source = "module app;\nuse std::bits::unsigned;\n#[test] entity T {}\n\
        impl T { process { let a: unsigned<8> = 7; let z: unsigned<8> = 0;\n\
        print!(\"{}\", 1 + /*!*/a / z); } }\n";
    std::fs::write(dir.join("main.siox"), source).unwrap();
    let place = place(source, "entity T ");
    for debug in [&[][..], &["-g"]] {
        for stored in [false, true] {
            let kept =
                std::fs::read_dir(dir.join("cache")).is_ok_and(|mut kept| kept.next().is_some());
            assert!(kept || !stored, "nothing was stored");
            let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
                .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
                .args(["main.siox", "--test", "-o", "tests"])
                .args(debug)
                .env("SIOX_CACHE_DIR", dir.join("cache"))
                .current_dir(&dir)
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{said}");
            let text = run(&dir.join("tests"), "T");
            assert!(
                text.contains(&place),
                "{debug:?} {stored}: want {place}{text}"
            );
        }
    }
}

fn diagnostics(source: &str) -> String {
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory("main.siox", source), Emit::Ast),
    );
    compilation.render_diagnostics().to_string()
}

#[test]
fn the_directive_is_checked_like_inline() {
    for (source, message) in [
        (
            "module m;\n#[track_caller] struct S { x: integer }\n",
            "`#[track_caller]` applies to functions",
        ),
        (
            "module m;\n#[track_caller] entity E {}\n",
            "`#[track_caller]` applies to functions",
        ),
        (
            "module m;\nentity E {}\nimpl E { #[track_caller] let x: integer = 0; }\n",
            "`#[track_caller]` applies to functions",
        ),
        (
            "module m;\n#[track_caller(always)] fn f() -> integer { return 1; }\n",
            "`#[track_caller]` takes no arguments",
        ),
        (
            "module m;\n#[track_caller] #[track_caller] fn f() -> integer { return 1; }\n",
            "a function takes one `#[track_caller]` directive",
        ),
    ] {
        let said = diagnostics(source);
        assert!(said.contains(message), "{source}: {said}");
    }
    let said = diagnostics(
        "module m;\n#[track_caller] #[inline(never)] pub fn f() -> integer { return 1; }\n",
    );
    assert!(!said.contains("error"), "{said}");
}

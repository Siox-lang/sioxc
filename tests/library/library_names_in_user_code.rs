#![cfg(feature = "llvm")]

//! A user declaration that shares its name with a library or runtime one is
//! only what the program declares: the compiler picks its own operations,
//! types and traits by declaration, never by spelling.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;

/// Compile `source` beside the sibling module `files`, run it, and return
/// what it prints (without the runner's own lines).
fn printed(name: &str, files: &[(&str, &str)], source: &str) -> Vec<String> {
    let directory =
        std::env::temp_dir().join(format!("siox_library_names_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    for (file, text) in files {
        std::fs::write(directory.join(file), text).unwrap();
    }
    let binary = directory.join("test.bin");
    let compilation = Compiler::new(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/std")))
        .compile(
            CompileRequest::new(
                SourceInput::memory(directory.join("input.siox"), source),
                Emit::TestExecutable,
            )
            .with_output(&binary),
        );
    assert!(
        compilation.succeeded(),
        "{name}: {}\n{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{name}: {text}");
    std::fs::remove_dir_all(directory).unwrap();
    text.lines()
        .filter(|line| {
            !line.is_empty() && !line.starts_with("running ") && !line.starts_with("test ")
        })
        .map(str::to_string)
        .collect()
}

/// Free functions named after library hooks and macros.
#[test]
fn functions_named_after_hooks() {
    assert_eq!(
        printed(
            "functions_named_after_hooks",
            &[],
            r##"module input;
use std::bits::unsigned;
fn resize(x: unsigned<8>, n: integer) -> unsigned<8> { return x + 1; }
fn format(s: String, n: integer) -> integer { return n * 2; }
fn write(s: String, n: integer) -> integer { return n * 3; }
fn new(n: integer) -> integer { return n * 5; }
fn push(n: integer) -> integer { return n * 7; }
fn from(n: integer) -> integer { return n * 11; }
fn into(n: integer) -> integer { return n * 13; }
fn default() -> integer { return 17; }
fn suffix(n: integer) -> integer { return n * 19; }
fn finish(n: integer) -> integer { return n * 23; }
fn length(n: integer) -> integer { return n * 29; }
fn matches(n: integer) -> integer { return n * 31; }
fn index(n: integer) -> integer { return n * 37; }
#[test]
entity T {}
impl T { process { await 1ns;
  let v: unsigned<8> = 7;
  print!("{} {} {}", resize(v, 4), format("a {} {} {}", 1), write("{} {}", 1));
  print!("{} {} {} {} {}", new(1), push(1), from(1), into(1), default());
  print!("{} {} {} {} {}", suffix(1), finish(1), length(1), matches(1), index(1));
} }
"##,
        ),
        ["8 2 3", "5 7 11 13 17", "19 23 29 31 37",]
    );
}

/// Methods and static functions named after library hooks.
#[test]
fn methods_named_after_hooks() {
    assert_eq!(
        printed(
            "methods_named_after_hooks",
            &[],
            r##"module input;
pub struct S { pub n: integer }
impl S {
  pub fn push(x: integer) -> integer { return self.n + x; }
  pub fn resize(x: integer) -> integer { return self.n * x; }
  pub fn write(x: integer) -> integer { return self.n - x; }
  pub fn index(x: integer) -> integer { return self.n + 100 * x; }
  pub fn finish() -> integer { return 5; }
  pub fn stop() -> integer { return 6; }
  pub fn print() -> integer { return 7; }
  pub fn assert(x: integer) -> integer { return 8 + x; }
  pub fn warn() -> integer { return 9; }
  pub fn len() -> integer { return 10; }
  pub fn next() -> integer { return 11; }
  pub fn rising() -> integer { return 12; }
  pub fn into() -> integer { return 13; }
  pub fn from(x: integer) -> integer { return 14 + x; }
  pub fn as_text() -> integer { return 15; }
  pub static fn new(x: integer) -> S { return { .n = x }; }
  pub static fn default() -> S { return { .n = 77 }; }
  pub static fn suffix(x: integer) -> S { return { .n = x + 1000 }; }
}
#[test]
entity T {}
impl T { process { await 1ns;
  let s: S = S::new(40);
  print!("{} {} {} {}", s.push(1), s.resize(2), s.write(3), s.index(4));
  print!("{} {} {} {} {} {}", s.finish(), s.stop(), s.print(), s.assert(1), s.warn(), s.len());
  print!("{} {} {} {}", s.next(), s.into(), s.from(1), s.as_text());
  let d: S = S::default(); let e: S = S::suffix(1);
  print!("{} {}", d.n, e.n);
} }
"##,
        ),
        ["41 80 37 440", "5 6 7 9 9 10", "11 13 15 15", "77 1001",]
    );
}

/// Types named after the library's own.
#[test]
fn types_named_after_std() {
    assert_eq!(
        printed(
            "types_named_after_std",
            &[],
            r##"module input;
pub struct Vec<T> { pub n: integer, pub t: T }
impl<T> Vec<T> { pub fn push(x: integer) -> integer { return self.n + x; } pub fn len() -> integer { return 99; } }
pub struct String { pub n: integer }
impl String { pub fn len() -> integer { return 98; } }
pub struct time(integer);
pub enum Logic { L, H }
pub struct unsigned(integer);
pub enum Ordering { Up, Down }
#[test]
entity T {}
impl T { process { await 1ns;
  let v: Vec<integer> = { .n = 4, .t = 1 };
  let s: String = { .n = 5 };
  let t: time = time(6);
  let l: Logic = Logic::H;
  let u: unsigned = unsigned(300);
  let o: Ordering = Ordering::Down;
  print!("{} {} {} {}", v.push(1), v.len(), s.len(), integer(t));
  print!("{} {} {}", l, integer(u), o);
} }
"##,
        ),
        ["5 99 98 6", "H 300 Down",]
    );
}

/// `Option` and `Result` without payloads.
#[test]
fn plain_option_and_result() {
    assert_eq!(
        printed(
            "plain_option_and_result",
            &[],
            r##"module input;
pub enum Option { A, B }
pub enum Result { X, Y }
fn f(o: Option) -> integer { return match o { Option::A => 1, Option::B => 2 }; }
#[test]
entity T {}
impl T { process { await 1ns;
  print!("{} {}", f(Option::B), Result::Y);
} }
"##,
        ),
        ["2 Y",]
    );
}

/// A generic `Option` with other variants.
#[test]
fn generic_option() {
    assert_eq!(
        printed(
            "generic_option",
            &[],
            r##"module input;
pub enum Option<T> { Empty, Full(T) }
fn g(o: Option<integer>) -> integer { match o { Option::Empty => { return 0; } Option::Full(x) => { return x; } } }
#[test]
entity T {}
impl T { process { await 1ns;
  let o: Option<integer> = Option::Full(3);
  print!("{}", g(o));
} }
"##,
        ),
        ["3",]
    );
}

/// Bare `Some`/`None` are core's beside a user `Option`.
#[test]
fn bare_some_beside_a_user_option() {
    assert_eq!(
        printed(
            "bare_some_beside_a_user_option",
            &[],
            r##"module input;
pub enum Option { A, B }
fn h(x: integer) -> core::option::Option<integer> { if x > 0 { return Some(x); } return None; }
#[test]
entity T {}
impl T { process { await 1ns;
  let s: integer = match h(3) { Some(v) => v, None => 0 };
  print!("{} {}", s, Option::B);
} }
"##,
        ),
        ["3 B",]
    );
}

/// The qualified core variants beside a user `Option`.
#[test]
fn qualified_some_beside_a_user_option() {
    assert_eq!(
        printed(
            "qualified_some_beside_a_user_option",
            &[],
            r##"module input;
pub enum Option { A, B }
fn h(x: integer) -> core::option::Option<integer> { if x > 0 { return core::option::Option::Some(x); } return core::option::Option::None; }
#[test]
entity T {}
impl T { process { await 1ns;
  let s: integer = match h(3) { core::option::Option::Some(v) => v, core::option::Option::None => 0 };
  print!("{} {}", s, Option::B);
} }
"##,
        ),
        ["3 B",]
    );
}

/// Traits named after core's select nothing: the default stays zero and
/// printing keeps the built-in form.
#[test]
fn traits_named_after_core() {
    assert_eq!(
        printed(
            "traits_named_after_core",
            &[],
            r##"module input;
pub trait Default { static fn default() -> Self; }
pub trait From<T> { static fn from(x: T) -> Self; }
pub trait Add<R, O> { fn add(rhs: R) -> O; }
pub trait Display { fn fmt() -> integer; }
pub trait Iterator { fn next() -> integer; }
pub struct S { pub n: integer }
impl Default for S { static fn default() -> S { return { .n = 5 }; } }
impl From<integer> for S { static fn from(x: integer) -> S { return { .n = x }; } }
impl Display for S { fn fmt() -> integer { return 44; } }
impl Iterator for S { fn next() -> integer { return 45; } }
#[test]
entity T {}
impl T { process { await 1ns;
  let s: S; let d: S = S::default(); let f: S = S::from(6);
  print!("{} {} {} {} {}", s.n, d.n, f.n, d.fmt(), d.next());
  print!("{}", s);
} }
"##,
        ),
        ["0 5 6 44 45", "S { n: 0 }",]
    );
}

/// A qualified runtime function is not the module's namesake.
#[test]
fn qualified_runtime_functions_beside_namesakes() {
    assert_eq!(
        printed(
            "qualified_runtime_functions_beside_namesakes",
            &[],
            r##"module input;
use std::bits::unsigned;
fn resize(x: unsigned<8>, n: integer) -> unsigned<8> { return x + 1; }
fn read(n: integer) -> integer { return n + 5; }
fn exists(n: integer) -> integer { return n + 6; }
fn rand() -> integer { return 4; }
fn seed(n: integer) -> integer { return n + 9; }
#[test]
entity T {}
impl T { process { await 1ns;
  let v: unsigned<8> = 7;
  let w: unsigned<16> = std::bits::resize(v, 16);
  print!("{} {}", w, resize(v, 1));
  print!("{} {} {} {}", read(1), exists(1), rand(), seed(1));
  print!("{} {}", std::fs::exists("/nonexistent"), std::rand::randint(3, 3));
} }
"##,
        ),
        ["7 8", "6 7 4 10", "false 3",]
    );
}

/// `derive` compares a user `Logic` through its own impls.
#[test]
fn derive_over_a_user_logic() {
    assert_eq!(
        printed(
            "derive_over_a_user_logic",
            &[],
            r##"module input;
pub enum Logic { L, M, H }
#[derive(Eq)]
#[derive(Ord)]
pub struct S { pub a: Logic, pub n: integer }
impl Ord<Logic> for Logic { fn lt(rhs: Logic) -> Bool { return integer(self) < integer(rhs); } fn le(rhs: Logic) -> Bool { return integer(self) <= integer(rhs); } }
#[test]
entity T {}
impl T { process { await 1ns;
  let a: S = { .a = Logic::L, .n = 2 }; let b: S = { .a = Logic::H, .n = 1 };
  print!("{} {}", a < b, a == b);
} }
"##,
        ),
        ["true false",]
    );
}

/// A user `rising` is no clock edge.
#[test]
fn user_rising_in_hardware() {
    assert_eq!(
        printed(
            "user_rising_in_hardware",
            &[],
            r##"module input;
pub struct Btn { pub n: integer }
impl Btn { pub fn rising() -> Bool { return self.n > 3; } pub fn edge() -> integer { return self.n; } pub fn event() -> integer { return self.n + 1; } }
entity E { b: Btn in, o: integer out, clk: Bit in, q: integer out }
impl E { if b.rising() { o = 1; } else { o = 2; }
  process { if clk.rising() { if b.rising() { q = 1; } else { q = 2; } } } }
#[test]
entity T {}
impl T { let b: Btn = { .n = 9 }; let o: integer; let clk: Bit; let q: integer; let e: E = { .b = b, .o = o, .clk = clk, .q = q };
 process { await 1ns; clk = '1'; await 1ns;
  print!("{} {}", o, q);  b = { .n = 1 }; await 1ns; clk = '0'; await 1ns; clk = '1'; await 1ns; print!("{} {}", o, q);
} }
"##,
        ),
        ["1 1", "2 2",]
    );
}

/// A constant and a signal initialized by a user `read`.
#[test]
fn user_read_initializes() {
    assert_eq!(
        printed(
            "user_read_initializes",
            &[],
            r##"module input;
use std::bits::unsigned;
const A: [unsigned<8>; 3] = read(3);
fn read(n: integer) -> [unsigned<8>; 3] { return [1, 2, 3]; }
entity E { a: integer in, o: unsigned<8> out }
impl E { let rom: [unsigned<8>; 3] = read(3); o = rom[a]; }
#[test]
entity T {}
impl T { let a: integer = 1; let o: unsigned<8>; let e: E = { .a = a, .o = o }; process { await 1ns; print!("{} {}", A[2], o); } }
"##,
        ),
        ["3 2",]
    );
}

/// A user trait's `push`/`resize`/`len` on an array family.
#[test]
fn user_push_on_a_family() {
    assert_eq!(
        printed(
            "user_push_on_a_family",
            &[],
            r##"module input;
use std::bits::unsigned;
use std::alloc::vec::Vec;
pub struct Stack(integer);
impl Stack { pub fn push(x: integer) -> integer { return x * 2; } pub fn len() -> integer { return 41; } }
pub trait Tally { fn push(x: integer) -> integer; fn resize(n: integer) -> integer; fn len() -> integer; }
impl Tally for unsigned<8> { fn push(x: integer) -> integer { return x + 1; } fn resize(n: integer) -> integer { return n + 2; } fn len() -> integer { return 3; } }
#[test]
entity T {}
impl T { process { await 1ns;
  let v: unsigned<8> = 7;
  print!("{} {} {}", v.push(1), v.resize(1), v.len());
  let s: Stack = Stack(3);
  print!("{} {}", s.push(4), s.len());
} }
"##,
        ),
        ["2 3 3", "8 41",]
    );
}

/// Functions named after the simulation operations, as values.
#[test]
fn functions_named_after_simulation() {
    assert_eq!(
        printed(
            "functions_named_after_simulation",
            &[],
            r##"module input;
use std::sim::time;
fn print(n: integer) -> integer { return n + 1; }
fn assert(n: integer) -> integer { return n + 2; }
fn warn(n: integer) -> integer { return n + 3; }
fn error(n: integer) -> integer { return n + 4; }
fn stop(n: integer) -> integer { return n + 5; }
fn now(n: integer) -> integer { return n + 6; }
fn env(n: integer) -> integer { return n + 7; }
fn argument(n: integer) -> integer { return n + 8; }
fn display(n: integer) -> integer { return n + 9; }
fn to_bits(n: integer) -> integer { return n + 10; }
fn uniform(n: integer) -> integer { return n + 11; }
fn write_bytes(n: integer) -> integer { return n + 12; }
fn args(n: integer) -> integer { return n + 13; }
#[test]
entity T {}
impl T { process { await 1ns;
  let q: integer = print(0); assert(1); stop(1); warn(2);
  print!("{} {} {} {} {} {}", print(1), assert(1), warn(1), error(1), stop(1), now(1));
  print!("{} {} {} {} {} {} {}", env(1), argument(1), display(1), to_bits(1), uniform(1), write_bytes(1), args(1));
} }
"##,
        ),
        ["2 3 4 5 6 7", "8 9 10 11 12 13 14",]
    );
}

/// The same as statements beside the real macros.
#[test]
fn statements_named_after_simulation() {
    assert_eq!(
        printed(
            "statements_named_after_simulation",
            &[],
            r##"module input;
fn stop(n: integer) -> integer { return n + 5; }
fn finish() { print!("mine"); }
fn assert(b: Bool) { print!("asserted {}", b); }
fn warn(b: integer) { print!("warned {}", b); }
fn print(b: integer) { print!("printed {}", b); }
fn format(b: integer) -> integer { return b; }
#[test]
entity T {}
impl T { process { await 1ns;
  stop(1); finish(); assert(false); warn(3); print(4);
  assert!(true, "x {}", 1); warn!(true, "y"); let s: String = format!("{}", 5);
  print!("{} {} {}", s, format(6), stop(2)); await 1ns; print!("end");
} }
"##,
        ),
        [
            "mine",
            "asserted false",
            "warned 3",
            "printed 4",
            "5 6 7",
            "end",
        ]
    );
}

/// Awaiting a user `rising` awaits its value. As `wait until` in VHDL, the
/// wait needs an event on what the condition reads, so `b` changes at 4 ns:
/// its `rising()` is true before and after, which an edge would not take.
#[test]
fn await_a_user_rising() {
    assert_eq!(
        printed(
            "await_a_user_rising",
            &[],
            r##"module input;
pub struct Btn { pub n: integer }
impl Btn { pub fn rising() -> Bool { return self.n > 3; } pub fn falling() -> Bool { return self.n < 0; } }
#[test]
entity T {}
impl T { let b: Btn = { .n = 9 }; let clk: Bit; let step: integer = 0;
 process { await 4ns; b.n = 8; await 6ns; step = 1; await 10ns; step = 2; }
 process { await 1ns; let c: Btn = { .n = 5 };
  print!("{}", c.rising());
  await b.rising() for 15ns; print!("{}", step);
  clk = '1'; await clk.rising(); print!("{}", step);
  await clk.rising() for 15ns; print!("{}", step);
 } }
"##,
        ),
        ["true", "0", "0", "1",]
    );
}

/// Hardware calls user functions named after testbench operations, and a
/// user trait's `index`/`next` on an array family are its methods.
#[test]
fn hardware_calls_namesakes() {
    assert_eq!(
        printed(
            "hardware_calls_namesakes",
            &[],
            r##"module input;
use std::bits::unsigned;
use std::alloc::vec::Vec;
fn rand() -> integer { return 4; }
fn seed(n: integer) -> integer { return n + 9; }
fn read(n: integer) -> integer { return n + 1; }
fn resize(n: integer, m: integer) -> integer { return n + m; }
fn stop(n: integer) -> integer { return n + 1; }
fn assert(n: integer) -> integer { return n * 2; }
const K: integer = read(4) + rand() + resize(1, -5);
entity E { clk: Bit in, a: integer in, o: integer out, p: integer out, q: integer out }
impl E {
  let r: integer = read(7);
  o = seed(a) + rand() + resize(a, 0 - 5);
  process { let s: integer = read(2) + seed(1); if clk.rising() { r = r + assert(a); } }
  p = r; q = K;
}
pub trait Tally { fn push(x: integer) -> integer; fn index(x: integer) -> integer; fn next() -> integer; }
impl Tally for unsigned<8> { fn push(x: integer) -> integer { return x + 1; } fn index(x: integer) -> integer { return x + 2; } fn next() -> integer { return 3; } }
#[test]
entity T {}
impl T { let clk: Bit; let a: integer = 1; let o: integer; let p: integer; let q: integer; let e: E = { .clk = clk, .a = a, .o = o, .p = p, .q = q };
 process { await 1ns; print!("{} {} {}", o, p, q); clk = '1'; await 1ns; print!("{}", p);
  let v: unsigned<8> = 5; print!("{} {} {}", v.push(1), v.index(1), v.next());
  let w: Vec<integer>; w.push(3); w.push(4); print!("{} {}", w.len(), w[1]);
  stop(3); print!("{}", stop(3));
 } }
"##,
        ),
        ["10 8 5", "10", "2 3 3", "2 4", "4",]
    );
}

/// Generic structs named `unsigned` and `signed` take the arguments they
/// declare, not a vector's bounds.
#[test]
fn generics_named_after_the_vector_families() {
    assert_eq!(
        printed(
            "generics_named_after_the_vector_families",
            &[],
            r##"module input;
pub struct unsigned<K: integer> { pub n: integer }
impl<K: integer> unsigned<K> { pub fn get() -> integer { return self.n * K; } pub static fn make(n: integer) -> unsigned<K> { return { .n = n }; } }
pub struct signed<T, U> { pub a: T, pub b: U }
fn wrap(x: unsigned<3>) -> integer { return x.get(); }
#[test]
entity T {}
impl T { process { await 1ns;
  let a: unsigned<3> = { .n = 5 }; let b: signed<integer, Bool> = { .a = 4, .b = true };
  print!("{} {} {}", a.get(), wrap(a), b.a);
  let d: unsigned<3> = unsigned<3> { .n = 2 }; print!("{}", d.get());
} }
"##,
        ),
        ["15 15 4", "6",]
    );
}

/// `derive` writes core's traits and `Bool` beside the module's own.
#[test]
fn derive_beside_a_user_eq_and_bool() {
    assert_eq!(
        printed(
            "derive_beside_a_user_eq_and_bool",
            &[],
            r##"module input;
pub trait Eq { fn eq(n: integer) -> integer; }
pub enum Bool { No, Yes }
#[derive(Eq)]
#[derive(Ord)]
pub struct P { pub a: integer, pub b: integer }
impl Eq for P { fn eq(n: integer) -> integer { return n + self.a; } }
#[derive(Eq)]
pub struct G<T> { pub t: T }
#[test]
entity T {}
impl T { process { await 1ns;
  let a: P = { .a = 1, .b = 2 }; let b: P = { .a = 1, .b = 3 };
  if a == b { print!("same"); } else { print!("other"); }
  if a < b { print!("less"); }
  let g: G<integer> = { .t = 4 }; let h: G<integer> = { .t = 4 }; if g == h { print!("equal {}", Bool::Yes); }
} }
"##,
        ),
        ["other", "less", "equal Yes",]
    );
}

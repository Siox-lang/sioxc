#![cfg(feature = "llvm")]

//! Two modules declare the same names with other meanings, and one program
//! uses both by path: every table that holds a declaration keeps them apart.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;

/// Compile `source` beside the sibling module `files`, run it, and return
/// what it prints (without the runner's own lines).
fn printed(name: &str, files: &[(&str, &str)], source: &str) -> Vec<String> {
    let directory =
        std::env::temp_dir().join(format!("siox_twin_modules_{name}_{}", std::process::id()));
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

/// One module of the pair: a constant, enum, structs, alias, trait with a
/// default body, inherent and static functions, defaults, conversions,
/// operators, formatting, indexing, a suffix, functions and a generic entity.
const TWIN: &str = r##"module @M;
use std::bits::unsigned;
pub const SIZE: integer = @K;
pub enum Kind { A = @K, B = @L }
pub struct Item { pub n: integer, pub k: Kind }
pub struct Wrap(integer);
pub struct Grid { pub v: [integer; SIZE] }
pub type Word = unsigned<(SIZE * 2)>;
pub trait Shape { fn area() -> integer; fn twice() -> integer { return self.area() * @K; } }
impl Shape for Item { fn area() -> integer { return self.n * @K; } }
impl Item { pub fn get() -> integer { return self.n + @K; } pub static fn make(n: integer) -> Item { return { .n = n + @K, .k = Kind::B }; } }
impl Default for Item { static fn default() -> Item { return { .n = @K, .k = Kind::A }; } }
impl Default for Kind { static fn default() -> Kind { return Kind::B; } }
impl From<integer> for Item { static fn from(n: integer) -> Item { return { .n = n * @K, .k = Kind::A }; } }
impl Add<Item, Item> for Item { fn add(rhs: Item) -> Item { return { .n = self.n + rhs.n + @K, .k = self.k }; } }
impl Neg<Item> for Item { fn neg() -> Item { return { .n = 0 - self.n - @K, .k = self.k }; } }
impl Eq<Item> for Item { fn eq(rhs: Item) -> Bool { return self.n + @K == rhs.n; } }
impl Ord<Item> for Item { fn lt(rhs: Item) -> Bool { return self.n + @K < rhs.n; } fn le(rhs: Item) -> Bool { return self.n + @K <= rhs.n; } }
impl Display for Item { fn fmt(f: Formatter) { write!(f, "@M {}", self.n); } }
impl Index<integer, integer> for Grid { fn index(i: integer) -> integer { return self.v[i] + @K; } }
impl Suffix<"u@M", integer> for Wrap { static fn suffix(v: integer) -> Wrap { return Wrap(v * @K); } }
pub fn calc(n: integer) -> integer { return n * SIZE; }
pub fn pick<T>(a: T) -> integer { return @K; }
pub entity Cell<W: integer> { a: integer in, o: integer out }
impl<W: integer> Cell<W> { const BIAS: integer = @K; o = a * W + BIAS + calc(1); }
pub fn only_@M() -> integer { return 1; }
"##;

fn twin(module: &str, scale: &str, last: &str) -> String {
    TWIN.replace("@M", module)
        .replace("@K", scale)
        .replace("@L", last)
}

const PROGRAM: &str = r##"#[test]
entity T {}
impl T {
  let a: integer = 2; let lo: integer; let ro: integer;
  let lc: left::Cell<2> = { .a = a, .o = lo };
  let rc: right::Cell<2> = { .a = a, .o = ro };
  process { await 1ns;
    print!("{} {} {} {}", left::SIZE, right::SIZE, left::calc(1), right::calc(1));
    print!("{} {} {} {}", integer(left::Kind::A), integer(right::Kind::A), integer(left::Kind::B), integer(right::Kind::B));
    let l: left::Item; let r: right::Item;
    print!("{} {} {} {}", l, r, l.get(), r.get());
    print!("{} {} {} {}", l.area(), r.area(), l.twice(), r.twice());
    let lm: left::Item = left::Item::make(1); let rm: right::Item = right::Item::make(1);
    print!("{} {}", lm, rm);
    let lf: left::Item = left::Item(2); let rf: right::Item = right::Item(2);
    print!("{} {} {} {} {} {}", lf, rf, lf + lm, rf + rm, -lf, -rf);
    print!("{} {} {} {}", l == lf, r == rf, l < lf, r < rf);
    let lk: left::Kind; let rk: right::Kind;
    print!("{} {} {} {}", integer(lk), integer(rk), integer(l.k), integer(rm.k));
    let lg: left::Grid = { .v = [1, 2, 3] }; let rg: right::Grid = { .v = [1, 2, 3, 4, 5] };
    print!("{} {} {} {}", lg[1], rg[1], lg.v::length, rg.v::length);
    let lw: left::Word = 0 - 1; let rw: right::Word = 0 - 1;
    let ls: left::Wrap = 2uleft; let rs: right::Wrap = 2uright;
    print!("{} {} {} {}", integer(ls), integer(rs), left::pick(1), right::pick(1));
    print!("{} {} {}", lo, ro, only_left() + only_right());
  }
}
"##;

/// In either order of the imports.
#[test]
fn equal_names_in_two_modules_keep_their_own_meaning() {
    let left = twin("left", "3", "8");
    let right = twin("right", "5", "9");
    let files = [("left.siox", left.as_str()), ("right.siox", right.as_str())];
    for (name, imports) in [
        (
            "left_first",
            "use left::only_left;\nuse right::only_right;\n",
        ),
        (
            "right_first",
            "use right::only_right;\nuse left::only_left;\n",
        ),
    ] {
        assert_eq!(
            printed(name, &files, &format!("module input;\n{imports}{PROGRAM}")),
            [
                "3 5 3 5",
                "3 5 8 9",
                "left 3 right 5 6 10",
                "9 25 27 125",
                "left 4 right 6",
                "left 6 right 10 left 13 right 21 left -9 right -15",
                "true true false false",
                "8 9 3 9",
                "5 7 3 5",
                "6 10 3 5",
                "10 14 2",
            ]
        );
    }
}

/// A generate block's struct named like another module's entity is a signal,
/// a `derive` reads its own module's constant, and a function that shares
/// its name with one that writes its parameter may read a register.
#[test]
fn source_passes_read_names_in_their_own_module() {
    let other = r##"module other;
pub entity Pair { o: integer out }
impl Pair { o = 3; }
pub fn bump(a: integer) -> integer { return a; }
pub fn note(a: integer) { a = a + 1; }
pub const N: integer = 2;
"##;
    assert_eq!(
        printed(
            "passes",
            &[("other.siox", other)],
            r##"module input;
use other::bump;
pub struct Pair { pub a: integer, pub b: integer }
entity E { o: [integer; 0..2] out }
impl E { for i in 0..2 { let p: Pair; p.a = i; p.b = 10; o[i] = p.a + p.b; } }
const N: integer = 3;
#[derive(Eq)]
pub struct S([Bit; N]);
fn note(a: integer) -> integer { return a; }
entity C { clk: Bit in, q: integer out }
impl C { process { static let n: integer = 0; q = note(n); if clk.rising() { n = n + 1; } } }
#[test]
entity T {}
impl T { let o: [integer; 0..2]; let e: E = { .o = o }; let clk: Bit; let q: integer; let c: C = { .clk = clk, .q = q };
 process { await 1ns; print!("{} {} {}", o[0], o[2], other::N); clk = '1'; await 1ns; print!("{}", q);
  let a: S = S("101"); let b: S = S("100"); let c: S = S("101"); print!("{} {}", a == b, a == c); } }
"##,
        ),
        ["10 12 2", "1", "false true"]
    );
}

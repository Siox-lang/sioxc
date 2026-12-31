//! An `impl` belongs to the package of its trait or of its type (E-P026).
//! `impl Add<integer, integer> for integer` in a program made `1 + 1` what it
//! said, and two libraries with one operator word changed each other.
#![cfg(feature = "llvm")]

use std::path::PathBuf;
use std::process::Command;

struct Package(PathBuf);

impl Drop for Package {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Package {
    fn new(name: &str, files: &[(&str, String)]) -> Self {
        let directory =
            std::env::temp_dir().join(format!("siox_orphan_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        for (file, text) in files {
            std::fs::write(directory.join(file), text).unwrap();
        }
        Self(directory)
    }

    fn sioxc(&self, arguments: &[&str]) -> (bool, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(arguments)
            .current_dir(&self.0)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.success(), said)
    }

    fn runs(&self, options: &[&str]) -> String {
        let arguments = [&["app.siox", "--test", "-o", "app"], options].concat();
        let (built, said) = self.sioxc(&arguments);
        assert!(built, "{said}");
        let output = Command::new(self.0.join("app")).output().unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
}

/// `items`, with types of the program's own to use.
fn program(items: &str) -> String {
    format!(
        "module app; use std::bits::*; use std::logic::*;
#[derive(Eq)] struct Own(integer);
enum Flip {{ Yes, No }}
struct Box<T> {{ pub v: T }}
type Alias = Own;
trait Named {{ fn name() -> integer; }}
{items}
#[test] entity T {{}} impl T {{ process {{ print!(\"built\"); }} }}
"
    )
}

#[test]
fn an_impl_of_two_others() {
    for (at, (items, said)) in [
        (
            "impl Add<integer, integer> for integer { fn add(rhs: integer) -> integer { return 42; } }",
            "`Add`, a trait of `core`, for `integer`",
        ),
        (
            "impl Eq<Bit> for Bit { fn eq(rhs: Bit) -> Bool { return true; } }",
            "`Eq`, a trait of `core`, for `Bit`",
        ),
        // The result is no place for one's own type: it is no part of the choice.
        (
            "impl Add<integer, Own> for integer { fn add(rhs: integer) -> Own { return Own(1); } }",
            "`Add`, a trait of `core`, for `integer`",
        ),
        (
            "impl BinaryOperator<\"xor\", unsigned, unsigned> for unsigned { attr precedence = 35;
                fn apply(rhs: unsigned) -> unsigned { return self; } }",
            "`BinaryOperator<\"xor\">`, a trait of `core`, for `unsigned`",
        ),
        (
            "impl From<[Own; 2]> for integer { static fn from(v: [Own; 2]) -> integer { return 1; } }",
            "`From`, a trait of `core`, for `integer`",
        ),
        (
            "impl<T> Match<Own> for T { fn matches(p: Own) -> Bool { return true; } fn unknown() -> Bool { return false; } }",
            "`Match`, a trait of `core`, for every type `T`",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let package = Package::new(&format!("others_{at}"), &[("app.siox", program(items))]);
        let (built, error) = package.sioxc(&["app.siox", "--test", "-o", "app"]);
        assert!(!built, "{items}");
        assert!(error.contains(&format!("error[E-P026]: cannot implement {said}")), "{error}");
        assert_eq!(error.matches("error[").count(), 1, "{error}");
        assert!(error.contains("app.siox:7:"), "{error}");
    }
}

/// Who has the impl already is shown.
#[test]
fn the_package_that_has_it_is_named() {
    let items = "impl Ord<signed> for signed { fn lt(rhs: signed) -> Bool { return true; } fn le(rhs: signed) -> Bool { return true; } }";
    let package = Package::new("named", &[("app.siox", program(items))]);
    let (_, error) = package.sioxc(&["app.siox", "--test", "-o", "app"]);
    assert!(error.contains("`std::bits` implements it here"), "{error}");
}

#[test]
fn an_impl_with_something_of_its_own() {
    let items = "
impl Add<Own, Own> for Own { fn add(rhs: Own) -> Own { return Own(integer(self) + integer(rhs)); } }
impl Mul<integer, Own> for Own { fn mul(rhs: integer) -> Own { return Own(integer(self) * rhs); } }
impl Mul<Own, Own> for integer { fn mul(rhs: Own) -> Own { return Own(self * integer(rhs)); } }
impl From<Flip> for integer { static fn from(v: Flip) -> integer { return 5; } }
impl<T> Assign<Box<T>> for T { static fn assign(v: Box<T>) -> T { return v.v; } }
impl From<Alias> for real { static fn from(v: Alias) -> real { return 1.5; } }
impl And<Flip, Logic> for Logic { fn and(rhs: Flip) -> Logic { return self; } }
impl Named for integer { fn name() -> integer { return 7; } }
impl BinaryOperator<\"nxor\", unsigned, unsigned> for unsigned { attr precedence = 35;
    fn apply(rhs: unsigned) -> unsigned { return not (self xor rhs); } }
impl Suffix<\"dozen\", integer> for integer { static fn suffix(v: integer) -> integer { return v * 12; } }";
    let package = Package::new("own", &[("app.siox", program(items))]);
    assert!(package.runs(&[]).contains("built\n"));
}

/// Each library alone means what it says; together, `b` computed with `a`'s
/// operator.
#[test]
fn two_libraries_with_one_operator() {
    let library = |name: &str, more: u32, operand: &str| {
        format!(
            "module {name}; use std::bits::*;
impl BinaryOperator<\"mix\", {operand}, {operand}> for {operand} {{ attr precedence = 35;
    fn apply(rhs: {operand}) -> {operand} {{ return self + rhs + {more}; }} }}
pub fn f{name}(x: {operand}<8>) -> {operand}<8> {{ return x mix x; }}
"
        )
    };
    let app = "module app; use std::bits::*;
use a::fa;
use b::fb;
#[test] entity T {} impl T { process { print!(\"{} {}\", fa(10), fb(10)); } }
";
    for (way, other) in [("same", "unsigned"), ("apart", "signed")] {
        let package = Package::new(
            &format!("two_{way}"),
            &[
                ("a.siox", library("a", 1, "unsigned")),
                ("b.siox", library("b", 2, other)),
                ("app.siox", app.to_string()),
            ],
        );
        for name in ["a", "b"] {
            let (source, out) = (format!("{name}.siox"), format!("{name}.smeta"));
            let (built, said) = package.sioxc(&[&source, "--emit", "metadata", "-o", &out]);
            assert!(built, "{said}");
        }
        for options in [
            ["--module", "a=a.siox", "--module", "b=b.siox"],
            ["--extern", "a=a.smeta", "--extern", "b=b.smeta"],
        ] {
            if way == "apart" {
                assert!(package.runs(&options).contains("21 22\n"), "{options:?}");
                continue;
            }
            let arguments = [&["app.siox", "--test", "-o", "app"][..], &options].concat();
            let (built, said) = package.sioxc(&arguments);
            assert!(!built, "{options:?}");
            let error = "error[E-P026]: `a` and `b` both implement `BinaryOperator<\"mix\">` for `unsigned`";
            assert!(said.contains(error), "{said}");
            assert!(said.contains("app.siox:3:"), "{said}");
            assert_eq!(said.matches("error[").count(), 1, "{said}");
        }
    }
}

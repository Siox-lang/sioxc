//! What checking a library's bodies by themselves recorded
//! ([`Typed::outside_instantiations`]) does not depend on the program that
//! uses the library; what its instantiations found is merged over it.

use super::*;
use crate::compiler::{CompileRequest, Compiler, Emit, ModuleSource, SourceInput};
use std::collections::BTreeSet;

/// Generic functions and entities over type and value parameters: attribute
/// reads, tuple matches, mixed numbers, conversions, literals, slices, a
/// function's instantiation inside another's, and ordinary bodies using them.
const LIBRARY: &str = r#"module lib;
use std::bits::{unsigned, signed};
use std::logic::Logic;
pub struct Pair<T, U> { pub a: T, pub b: U }
impl<T, U> Pair<T, U> {
    pub fn first() -> T { return self.a; }
    pub fn both(other: T) -> Pair<T, T> { return { .a = self.a, .b = other }; }
}
pub fn larger<T: Ord>(a: T, b: T) -> T { return if a < b { b } else { a }; }
pub fn largest<T: Ord>(a: T, b: T, c: T) -> T { return larger(larger(a, b), c); }
pub fn width<T>(x: T) -> integer { return x::length; }
pub fn both<T: Eq, U: Eq>(a: T, b: T, c: U, d: U) -> integer {
    return match (a == b, c == d) { (true, true) => 3, (true, false) => 2, (false, true) => 1, (false, false) => 0 };
}
pub fn sum<T: Add<T, T>>(a: T, b: T) -> T { let s: T = a + b; return s; }
pub fn mean(a: integer, b: real) -> real { return (a + b) / 2; }
pub fn fixed(a: integer) -> integer { return larger(a, 4) + width(unsigned<8>(a)); }
pub entity Hold<W: integer> { clk: Bit in, d: unsigned<W> in, q: unsigned<W> out, top: Logic out, low: unsigned<2> out }
impl<W: integer> Hold<W> {
    let r: unsigned<W> = 5;
    process { if clk.rising() { r = r + d + 1; } }
    q = r; top = r[W - 1]; low = r[1..0];
}
pub entity Pass<T> { d: T in, q: T out }
impl<T> Pass<T> { let s: T; s = d; q = s; }
"#;

const FIRST: &str = r#"module input;
use lib::{Pair, larger, largest, width, both, sum, mean, fixed, Hold, Pass};
use std::bits::{unsigned, signed};
use std::logic::Logic;
#[test]
entity T {}
impl T {
    let clk: Bit; let d: unsigned<4> = 9; let q: unsigned<4>; let top: Logic; let low: unsigned<2>;
    let h: Hold<4> = { .clk = clk, .d = d, .q = q, .top = top, .low = low };
    let p: unsigned<4>; let pass: Pass<unsigned<4>> = { .d = d, .q = p };
    process {
        await 1ns; clk = '1'; await 1ns;
        let pair: Pair<integer, Bool> = { .a = 3, .b = true };
        print!("{} {} {}", q, p, pair.first() + pair.both(4).b);
        print!("{} {} {}", largest(1, 5, 2), width(d), both(1, 1, d, d));
        print!("{} {} {}", sum(1, 2), mean(1, 2.0), fixed(3));
    }
}
"#;

const SECOND: &str = r#"module input;
use lib::{Pair, larger, largest, width, both, sum, mean, fixed, Hold, Pass};
use std::bits::{unsigned, signed};
use std::logic::Logic;
pub struct Own { pub n: integer }
#[test]
entity T {}
impl T {
    let clk: Bit; let d: unsigned<6> = 9; let q: unsigned<6>; let top: Logic; let low: unsigned<2>;
    let h: Hold<6> = { .clk = clk, .d = d, .q = q, .top = top, .low = low };
    let e: signed<5> = -3; let p: signed<5>; let pass: Pass<signed<5>> = { .d = e, .q = p };
    process {
        await 1ns; clk = '1'; await 1ns;
        let pair: Pair<signed<5>, Own> = { .a = e, .b = { .n = 1 } };
        print!("{} {} {}", q, p, pair.first() + pair.both(e).b);
        print!("{} {} {}", largest(1.5, 0.5, 2.5), width(e), both('1', '0', 1.5, 1.5));
        print!("{} {} {}", sum(e, e), sum(1.5, 1.0), larger(d, 3));
    }
}
"#;

/// Every fact about a file other than the entry, by the file's name and the
/// byte range, with the definitions in it by name.
fn library_facts(program: &str, outside: bool) -> BTreeSet<String> {
    let directory = std::env::temp_dir();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(directory.join("input.siox"), program),
            Emit::Ir,
        )
        .with_tests(true)
        .with_module_sources([ModuleSource::new(
            "lib",
            SourceInput::memory(directory.join("lib.siox"), LIBRARY),
        )]),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let resolved = compilation.resolved.as_ref().unwrap();
    let typed = compilation.typed.as_ref().unwrap();
    let typed = if outside {
        typed.outside_instantiations()
    } else {
        typed.clone()
    };
    let mut facts = BTreeSet::new();
    let mut add = |table: &str, span: &Span, value: String| {
        let file = &compilation.sources.get(span.file).unwrap().name;
        if Some(span.file) == compilation.entry_file
            || file.starts_with('<') && !file.starts_with("<core>")
        {
            return;
        }
        // `DefId(12)` is this session's number of a declaration.
        let mut parts = value.split("DefId(");
        let mut text = parts.next().unwrap_or_default().to_string();
        for part in parts {
            let (number, rest) = part.split_once(')').unwrap();
            let id = DefId(number.parse().unwrap());
            let name = resolved.qualified_name(id);
            let name = name.unwrap_or_else(|| resolved.def(id).unwrap().name.clone());
            text += &format!("`{name}`{rest}");
        }
        facts.insert(format!(
            "{file}:{}..{} {table} {text}",
            span.start, span.end
        ));
    };
    macro_rules! debug_tables {
        ($($table:ident)*) => {$(
            for (span, value) in &typed.$table {
                add(stringify!($table), span, format!("{value:?}"));
            }
        )*};
    }
    debug_tables!(expr_types literal_elements metadata_constants promotions conversions
        array_from_calls specialized_calls partial_ranges slice_constants);
    for (table, reads) in [
        ("type_attr_reads", &typed.type_attr_reads),
        ("constructor_formats", &typed.constructor_formats),
    ] {
        for (span, value) in reads {
            add(table, span, crate::syntax::pretty::expr_string(value));
        }
    }
    for (table, spans) in [
        ("covered_tuple_matches", &typed.covered_tuple_matches),
        ("stored_numbers", &typed.stored_numbers),
        ("change_reads", &typed.change_reads),
        ("packed_slices", &typed.packed_slices),
    ] {
        for span in spans {
            add(table, span, String::new());
        }
    }
    facts
}

#[test]
fn a_librarys_own_facts_do_not_depend_on_the_program() {
    let first = library_facts(FIRST, true);
    let second = library_facts(SECOND, true);
    let differing: Vec<_> = first.symmetric_difference(&second).collect();
    assert!(differing.is_empty(), "{differing:#?}");
    assert!(first.iter().any(|fact| fact.contains("lib.siox")));

    // The merged tables do: the programs instantiate it differently.
    let merged = library_facts(FIRST, false);
    assert_ne!(merged, first);
    assert_ne!(merged, library_facts(SECOND, false));
}

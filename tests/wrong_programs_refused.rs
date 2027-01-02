//! Wrong programs that were accepted, or failed with a message of the
//! compiler's own: each has its errors, with code, message and place, and no
//! other.

use std::process::Command;

/// The errors of a program, as `CODE line:column message`.
fn errors(name: &str, source: &str) -> Vec<String> {
    let directory =
        std::env::temp_dir().join(format!("siox_refused_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join("m.siox");
    std::fs::write(&file, source).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
    command.args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")]);
    if source.contains("#[test]") {
        command.arg("--test");
    }
    let output = command
        .arg(&file)
        .arg("-o")
        .arg(directory.join("m"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr).into_owned()
        + &String::from_utf8_lossy(&output.stdout);
    assert!(!output.status.success(), "{name} was accepted:\n{source}");
    let lines: Vec<&str> = said.lines().collect();
    let found: Vec<String> = (lines.iter().enumerate())
        .filter_map(|(at, line)| {
            let (code, message) = line.strip_prefix("error[")?.split_once("]: ")?;
            let place = lines[at + 1]
                .rsplit_once("m.siox:")
                .map_or("", |(_, at)| at);
            Some(format!("{code} {place} {message}"))
        })
        .collect();
    assert!(
        !found.is_empty(),
        "{name} has no error with a code:\n{said}"
    );
    found
}

/// Each program after `module m;` on the first line, with its errors.
fn refused(programs: &[(&str, &str, &[&str])]) {
    for (name, source, expected) in programs {
        let source = format!("module m; use std::logic::*; use std::bits::*;\n{source}\n");
        assert_eq!(errors(name, &source), *expected, "{name}:\n{source}");
    }
}

/// A generic function was checked at its calls alone, so one that nothing
/// called could hold anything.
#[test]
fn a_generic_function_nothing_calls() {
    refused(&[
        (
            "generic_names",
            "fn f<T>(a: T) -> integer { let z: Bit = 5; return undefined_name; }",
            &[
                "E-P003 2:41 cannot initialize Bit with integer without an explicit conversion",
                "E-P001 2:51 unknown value `undefined_name`",
            ],
        ),
        (
            "generic_result",
            "fn f<T>(a: T) -> integer { return '1'; }",
            &["E-P003 2:35 cannot return Char from a function declared to return integer"],
        ),
        // Called too, what is wrong is said once.
        (
            "generic_called",
            "fn g(a: integer) -> integer { return a; } fn f<T>(a: T) -> integer { return g(a, 1, 2); }
             #[test] entity T {} impl T { process { print!(\"{} {}\", f(1), f('1')); } }",
            &["E-P003 2:77 `g` takes 1 argument(s) but 3 were given"],
        ),
    ]);
}

#[test]
fn two_parameters_of_one_name() {
    refused(&[
        (
            "repeated_value",
            "fn f(a: integer, a: Bit) -> integer { return 1; }",
            &["E-P002 2:18 duplicate parameter `a`"],
        ),
        (
            "repeated_method",
            "struct P { pub a: integer } impl P { pub fn g(k: integer, k: integer) -> integer { return 1; } }",
            &["E-P002 2:59 duplicate parameter `k`"],
        ),
        (
            "repeated_type",
            "fn f<T, T>(a: T) -> T { return a; }",
            &["E-P002 2:9 duplicate parameter `T`"],
        ),
        (
            "repeated_entity",
            "entity S<W: integer, W: integer> { q: integer out }",
            &["E-P002 2:22 duplicate parameter `W`"],
        ),
    ]);
}

/// Every way to drive an `in` port from inside, not only `a = ..;`.
#[test]
fn a_write_to_an_input() {
    refused(&[
        (
            "input_concat",
            "entity E { a: Bit in, y: Bit out, c: unsigned<2> in } impl E { { a, y } = c; }",
            &["E-P004 2:66 cannot assign to input port `a`"],
        ),
        (
            "input_concat_process",
            "entity E { a: Bit in, y: Bit out, c: unsigned<2> in } impl E { process { { a, y } = c; } }",
            &["E-P004 2:76 cannot assign to input port `a`"],
        ),
        (
            "input_output",
            "entity S { q: Bit out } impl S { q = '1'; }
             entity E { a: Bit in, y: Bit out } impl E { let s: S = { .q = a }; y = a; }",
            &["E-P004 3:76 cannot assign to input port `a`"],
        ),
        (
            "input_output_field",
            "struct P { pub u: Bit } entity S { q: Bit out } impl S { q = '1'; }
             entity E { a: P in, y: Bit out } impl E { let s: S = { .q = a.u }; y = a.u; }",
            &["E-P004 3:74 cannot assign to input port `a`"],
        ),
    ]);
}

/// The name of an item is no storage: these ended in "cannot generate native
/// code" without a place.
#[test]
fn a_write_to_an_item() {
    refused(&[
        (
            "write_parameter",
            "entity S<W: integer> { q: integer out } impl<W: integer> S<W> { process { W = 3; } q = W; }",
            &["E-P018 2:75 cannot assign to `W`, which is a generic parameter"],
        ),
        (
            "write_function",
            "fn f() -> integer { return 1; } #[test] entity T {} impl T { process { f = 3; } }",
            &["E-P003 2:72 `f` is a function, not a value"],
        ),
        (
            "write_type",
            "#[test] entity T {} impl T { process { integer = 3; } }",
            &["E-P003 2:40 `integer` is a type, not a value"],
        ),
    ]);
}

#[test]
fn an_argument_outside_its_parameters_range() {
    refused(&[
        (
            "range_struct",
            "struct B<N: integer<1..4>> { pub v: [Bit; N] }
             #[test] entity T {} impl T { process { let b: B<9>; print!(\"{}\", b.v::length); } }",
            &["E-P003 3:60 `N` of `B` takes 1..4, not 9"],
        ),
        (
            "range_entity",
            "entity S<W: integer<1..4>> { q: integer out } impl<W: integer<1..4>> S<W> { q = W; }
             entity E { y: integer out } impl E { let s: S<9> = { .q = y }; }",
            &["E-P003 3:58 `W` of `S` takes 1..4, not 9"],
        ),
    ]);
}

#[test]
fn an_entity_that_contains_itself() {
    refused(&[(
        "recursive_entity",
        "entity R { a: Bit in, y: Bit out } impl R { let r: R = { .a = a, .y = y }; }",
        &["E-P002 2:8 cyclic instantiation of entity `R`"],
    )]);
}

/// What a pattern's names stand for: with one twice, missing or of another
/// type in an alternative, a value of another field was read.
#[test]
fn a_patterns_names() {
    let program = |arm: &str| {
        format!(
            "enum S {{ A(integer), B(Bit), C {{ v: integer, w: Bit }}, D(integer, integer) }}\n\
             #[test] entity T {{}} impl T {{ process {{ let s: S = S::A(5); let o: Option<Bit> = None;\n\
             match (s, o) {{ {arm} _ => {{}} }}\n}} }}"
        )
    };
    for (name, arm, expected) in [
        (
            "alternatives",
            "(S::A(x) | S::B(_), _) => { print!(\"{}\", x); }",
            "E-P009 4:22 `x` is not bound in every alternative of this pattern",
        ),
        (
            "alternative_types",
            "(S::A(x) | S::B(x), _) => { print!(\"{}\", x); }",
            "E-P003 4:32 `x` is `Bit` in this alternative and `integer` in another",
        ),
        (
            "alternative_positions",
            "(S::A(x), None) | (_, Some(x)) => { print!(\"{}\", x); }",
            "E-P003 4:43 `if` branches yield incompatible types: integer and Bit",
        ),
        (
            "bound_twice",
            "(S::D(x, x), _) => { print!(\"{}\", x); }",
            "E-P002 4:25 `x` is bound twice in this pattern",
        ),
        (
            "too_many",
            "(S::A(x, y), _) => { print!(\"{} {}\", x, y); }",
            "E-P003 4:17 `A` carries 1 value(s), not 2",
        ),
        (
            "left_out",
            "(S::C { v }, _) => { print!(\"{}\", v); }",
            "E-P003 4:17 this pattern of `C` leaves out `w`",
        ),
    ] {
        let source = format!("module m;\n{}", program(arm));
        assert_eq!(errors(name, &source)[0], expected, "{source}");
    }
}

#[test]
fn a_name_that_is_no_type() {
    refused(&[
        (
            "type_trait",
            "trait Sh { fn a() -> integer; } fn f(x: Sh) -> integer { return 1; }",
            &["E-P003 2:41 `Sh` is a trait, not a type"],
        ),
        (
            "type_entity",
            "entity E { a: Bit in } struct P { pub e: E }",
            &["E-P003 2:42 `E` is an entity, not a type"],
        ),
        (
            "type_function",
            "fn f() {} #[test] entity T {} impl T { process { let x: f; } }",
            &["E-P003 2:57 `f` is a function, not a type"],
        ),
        (
            "type_constant",
            "const K: integer = 3; #[test] entity T {} impl T { process { let x: [K; 2]; } }",
            &["E-P003 2:70 `K` is a constant, not a type"],
        ),
    ]);
}

#[test]
fn a_port_without_a_direction() {
    refused(&[(
        "no_direction",
        "entity E { a: Bit, y: Bit out } impl E { y = a; }",
        &["E-P003 2:12 port `a` has no direction"],
    )]);
}

#[test]
fn arguments_of_one_length() {
    refused(&[(
        "two_lengths",
        "fn f<N: integer>(a: [Bit; N], b: [Bit; N]) -> integer { return N; }
         #[test] entity T {} impl T { process { let c: [Bit; 3]; let b: [Bit; 4]; print!(\"{}\", f(b, c)); } }",
        &["E-P003 3:101 `N` is 4 from an argument before, and 3 here"],
    )]);
}

/// What the backend cannot build is an error with a code at its place, not a
/// message about a process and a block.
#[test]
fn what_cannot_be_built_yet() {
    refused(&[
        (
            "print_vector",
            "struct P { pub a: integer }
             #[test] entity T {} impl T { process { let v: Vec<P>; print!(\"{:?}\", v); } }",
            &["E-P017 3:83 this value cannot be printed yet"],
        ),
        (
            "print_constructor",
            "#[test] entity T {} impl T { process { print!(\"{:?}\", None); } }",
            &["E-P017 2:55 this value cannot be printed yet"],
        ),
    ]);
}

/// A member named like a port or a parameter: only a `let` was refused.
#[test]
fn a_member_named_like_a_port() {
    let program = |member: &str| {
        format!("entity E<W: integer> {{ a: Bit in, y: Bit out }} impl<W: integer> E<W> {{ {member} y = a; }}")
    };
    for (name, member, expected) in [
        (
            "port_constant",
            "const a: Bit = '1';",
            "E-P002 2:78 `a` is already a port of this entity",
        ),
        (
            "port_method",
            "fn a() -> Bit { return '1'; }",
            "E-P002 2:75 `a` is already a port of this entity",
        ),
        (
            "parameter_signal",
            "let W: integer;",
            "E-P002 2:76 `W` is already a parameter of this entity",
        ),
    ] {
        let source = format!("module m;\n{}\n", program(member));
        let found = errors(name, &source);
        assert!(found.iter().any(|it| it == expected), "{found:?}: {source}");
    }
}

#[test]
fn a_loop_over_a_type() {
    refused(&[(
        "loop_type",
        "enum S { A, B } #[test] entity T {} impl T { process { for _s in S { print!(\"x\"); } } }",
        &["E-P003 2:66 `S` is a type, not a value"],
    )]);
}

/// `-` belongs to numbers: of a `Bit`, a `Char` or an array it was garbage.
#[test]
fn an_operator_on_what_has_none() {
    for (name, declared, value, expected) in [
        ("negated_bit", "let a: Bit = '1';", "-a", "no unary `-` for `Bit`"),
        ("negated_array", "let a: [integer; 2] = [1, 2];", "-a", "no unary `-` for `[integer; 2]`"),
        ("negated_natural", "let a: natural = 3;", "-a", "no unary `-` for `natural`"),
        ("negated_text", "", "-\"ab\"", "no unary `-` for `[Char; 2]`"),
        (
            "not_array",
            "let a: [integer; 2] = [1, 2];",
            "not a",
            "`not` is a per-bit operator; `[integer; 2]` is not a bit-derived type",
        ),
        (
            "two_literals",
            "",
            "1 and 2",
            "`and` needs bit-derived operands (Bit/Logic/Bool/unsigned/signed); `integer` is a number",
        ),
        (
            "real_shift",
            "let a: unsigned<4> = 3;",
            "a << 1.5",
            "a shift's count is a whole number, not a `real`",
        ),
        ("text_number", "", "integer(\"12\")", "no conversion from a text to `integer`"),
        ("tuple_number", "", "integer((1, 2))", "no conversion from a tuple to `integer`"),
        ("function_value", "let a: integer = main;", "a", "`main` is a function, not a value"),
        ("type_value", "let a: integer = integer;", "a", "`integer` is a type, not a value"),
        ("entity_value", "let a: integer = T;", "a", "`T` is an entity, not a value"),
        ("number_joined", "let a: unsigned<4> = { 1, 0 };", "a", "`1` has no length to join by"),
    ] {
        let source = format!(
            "module m; use std::logic::*; use std::bits::*;\nfn main() -> integer {{ return 1; }} \
             #[test] entity T {{}} impl T {{ process {{ {declared} print!(\"{{:?}}\", {value}); }} }}\n"
        );
        let found = errors(name, &source);
        assert!(found[0].contains(expected), "{found:?}:\n{source}");
    }
}

/// A constructor with too few or too many values, and a match on bits that
/// leaves values to its last arm.
#[test]
fn a_variant_and_its_values() {
    let program = |body: &str| {
        format!("module m; use std::bits::*;\nenum S {{ A(integer), B }} #[test] entity T {{}} impl T {{ process {{ {body} }} }}\n")
    };
    for (name, body, expected) in [
        ("no_value", "let _s: S = S::A;", "`m::S::A` takes 1 argument(s) but 0 were given"),
        ("a_value", "let _s: S = S::B(3);", "`B` carries no value"),
        (
            "bits_left",
            "let u: unsigned<3> = 3; print!(\"{}\", match u { \"0--\" => 1, \"1-0\" => 2 });",
            "non-exhaustive match: `\"1-1\"` is not covered; a `match` expression needs a value for every case",
        ),
    ] {
        let source = program(body);
        let found = errors(name, &source);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].ends_with(expected), "{found:?}:\n{source}");
    }
}

/// A call writes the argument whose parameter its function assigns.
#[test]
fn a_call_that_writes_an_input() {
    refused(&[
        (
            "input_argument",
            "fn deep(y: Bit) { y = '1'; } fn set(x: Bit) { deep(x); }
             entity E { a: Bit in, y: Bit out } impl E { process { set(a); y = a; } }",
            &["E-P004 3:72 cannot assign to input port `a`"],
        ),
        (
            "input_receiver",
            "struct P { pub u: Bit } impl P { pub fn set() { u = '1'; } }
             entity E { a: P in, y: Bit out } impl E { process { a.set(); y = a.u; } }",
            &["E-P004 3:66 cannot assign to input port `a`"],
        ),
    ]);
}

/// An operator trait that no `use` names is `core`'s all the same.
#[test]
fn an_operator_that_returns_another_type() {
    refused(&[(
        "negation_result",
        "struct P { pub a: integer } impl Neg<P> for P { fn neg() -> Bit { return '1'; } }",
        &["E-P003 2:61 `neg` returns `P` in `Neg`, not `Bit`"],
    )]);
}

/// A mismatch names two types, not one twice.
#[test]
fn two_types_of_one_name() {
    for (name, value, expected) in [
        (
            "array_element",
            "let a: [integer; 2] = [1, '1'];",
            "E-P003 2:80 this element is Char, and the array holds integer",
        ),
        (
            "option_of",
            "let b: Option<Bit> = Some('1'); let a: Option<integer> = b;",
            "E-P003 2:111 Option<integer> is wanted here, and this is Option<Bit>",
        ),
    ] {
        let source = format!(
            "module m; use std::logic::*;\n#[test] entity T {{}} impl T {{ process {{               {value} print!(\"{{:?}}\", a); }} }}\n"
        );
        assert_eq!(errors(name, &source)[0], expected, "{source}");
    }
}

/// A constant outside the range of where it goes: a `let` was refused, and a
/// field, an element, an argument, a result and a port stopped the test.
#[test]
fn a_constant_outside_its_range() {
    for (name, items, body) in [
        (
            "range_field",
            "struct P { pub a: R }",
            "let p: P = P { .a = 11 }; print!(\"{}\", p.a);",
        ),
        (
            "range_element",
            "",
            "let a: [R; 2] = [1, 11]; print!(\"{}\", a[1]);",
        ),
        (
            "range_position",
            "",
            "let a: (R, Bit) = (11, '1'); print!(\"{:?}\", a);",
        ),
        (
            "range_argument",
            "fn f(a: R) -> integer { return a; }",
            "print!(\"{}\", f(11));",
        ),
        (
            "range_result",
            "fn f() -> R { return 11; }",
            "print!(\"{}\", f());",
        ),
    ] {
        let source = format!(
            "module m; use std::logic::*; type R = integer<0..9>;\n{items} #[test] entity T {{}} \
             impl T {{ process {{ {body} }} }}\n"
        );
        let found = errors(name, &source);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].ends_with("value 11 is outside the range 0..9"),
            "{found:?}:\n{source}"
        );
    }
    refused(&[(
        "range_port",
        "entity E { a: integer<0..9> in, y: integer out } impl E { y = a; }
         entity F { y: integer out } impl F { let e: E = { .a = 11, .y = y }; }",
        &["E-P003 3:65 value 11 is outside the range 0..9"],
    )]);
}

/// Bits combined one by one are as many on both sides, of vectors as of plain
/// arrays, also where a generic body leaves the lengths open.
#[test]
fn bitwise_operands_of_two_lengths() {
    for operator in ["and", "or", "xor", "nand", "nor", "xnor"] {
        for (name, ty) in [
            ("unsigned", "unsigned<{}>"),
            ("signed", "signed<{}>"),
            ("plain", "[Bit; {}]"),
        ] {
            let of = |length: &str| ty.replace("{}", length);
            let said = format!("`{operator}` takes bits of one length, found 5 and 3");
            let known = format!(
                "module m; use std::bits::*; use std::logic::*;\nentity E {{ a: {} in, b: {} in, y: {} out }} \
                 impl E {{ y = a {operator} b; }}\n",
                of("5"),
                of("3"),
                of("5")
            );
            let open = format!(
                "module m; use std::bits::*; use std::logic::*;\nfn f<N: integer, M: integer>(a: {}, b: {}) -> {} \
                 {{ return a {operator} b; }}\n#[test] entity T {{}}\nimpl T {{ process {{ let a: {}; let b: {}; \
                 print!(\"{{:?}}\", f(a, b)); }} }}\n",
                of("N"),
                of("M"),
                of("N"),
                of("5"),
                of("3")
            );
            for (at, source) in [known, open].iter().enumerate() {
                let found = errors(&format!("{operator}_{name}_{at}"), source);
                assert_eq!(found.len(), 1, "{found:?}:\n{source}");
                assert!(
                    found[0].starts_with("E-P003 2:") && found[0].ends_with(&said),
                    "{found:?}:\n{source}"
                );
            }
        }
    }
}

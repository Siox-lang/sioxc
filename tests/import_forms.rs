//! The Rust import forms: nested groups, `self`, module aliases, globs,
//! `self::`/`super::` paths, block-level `use`, generic `type` aliases and
//! enum variant imports.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

/// Auxiliary modules, loaded on demand; recursive declarations are negative fixtures.
const SHAPES: &[(&str, &str)] = &[
    (
        "shapes/geometry.siox",
        "module shapes::geometry;\n\
         pub enum Corner { NorthEast, SouthWest }\n\
         pub struct Packet<T> { pub valid: Bit, pub data: T }\n\
         pub type Pair<T> = Packet<T>;\n\
         pub type Hue = super::colors::Color;\n\
         pub type ChainedWord = WordAlias;\n\
         pub type WordAlias = WordBase;\n\
         pub type WordBase = unsigned<6..4>;\n\
         pub fn double(x: integer) -> integer { return x * 2; }\n\
         pub const SIDES: integer = 4;\n",
    ),
    (
        "shapes/recursive.siox",
        "module shapes::recursive;\n\
         pub type Recursive<T> = (T, Recursive<(T, T)>);\n",
    ),
    (
        "shapes/colors.siox",
        "module shapes::colors;\n\
         pub enum Color { Red, Green }\n\
         pub fn double(x: integer) -> integer { return x + x; }\n\
         pub const HUES: integer = 3;\n",
    ),
    (
        "shapes/facade.siox",
        "module shapes::facade;\npub use std::math;\npub use super::geometry::*;\n",
    ),
];

#[test]
fn block_type_imports_qualify_enum_members_through_aliases() {
    let (rendered, ok) = compile(
        "block_type_prefix",
        "module main; use shapes::colors;
         fn f(value: shapes::colors::Color) -> integer {
             use Local = shapes::geometry::Hue;
             return match value { Local::Red => 1, Local::Green => 2 };
         }",
    );
    assert!(ok, "qualified block imports retain their owner: {rendered}");
}

#[test]
fn qualified_block_patterns_still_require_the_scrutinees_enum_owner() {
    let (rendered, ok) = compile(
        "wrong_block_type_prefix",
        "module main; use shapes::colors;
         fn f(value: shapes::colors::Color) -> integer {
             use Local = shapes::geometry::Corner;
             return match value { Local::NorthEast => 1, _ => 2 };
         }",
    );
    assert!(!ok, "an unrelated enum must not match: {rendered}");
    assert!(rendered.contains("belongs to enum"), "{rendered}");
    assert!(!rendered.contains("error[E-P009]"), "{rendered}");
}

#[test]
fn a_local_value_shadows_a_block_import_used_as_a_prefix() {
    let (rendered, ok) = compile(
        "shadowed_block_type_prefix",
        "module main; use shapes::colors;
         fn f() -> integer {
             use Local = shapes::geometry::Hue;
             let Local: integer = 3;
             return integer(Local::Red);
         }",
    );
    assert!(
        !ok,
        "a local value must not name the imported type: {rendered}"
    );
}

#[test]
fn chained_alias_constructors_keep_their_declaration_scope() {
    let (rendered, ok) = compile(
        "chained_constructor",
        "module main;\n\
         use shapes::geometry::ChainedWord;\n\
         use shapes::colors;\n\
         type WordBase = unsigned<8>;\n\
         fn f() -> unsigned<3> { return ChainedWord(1); }\n",
    );
    assert!(
        ok,
        "constructor follows the alias's home scope:\n{rendered}"
    );
}

#[test]
fn cyclic_alias_constructors_report_an_error_without_expanding_forever() {
    let (rendered, ok) = compile(
        "cyclic_constructor",
        "module main;\ntype A = B;\ntype B = A;\n\
         fn f() -> integer { return integer(A(1)); }\n",
    );
    assert!(!ok, "a cyclic constructor must be rejected");
    assert!(rendered.contains("error[E-P002]"), "{rendered}");
    assert!(
        rendered.contains("is defined in terms of itself"),
        "{rendered}"
    );
}

#[test]
fn recursive_generic_aliases_report_an_error_without_expanding_forever() {
    for (name, source) in [
        (
            "generic_direct_cycle",
            "module main; type Tree<T> = Tree<T>; entity Top { x: Tree<integer> in }",
        ),
        (
            "generic_unused_cycle",
            "module main; type Tree<T> = (T, Tree<(T, T)>); fn valid() -> integer { return 1; }",
        ),
        (
            "generic_growing_cycle",
            "module main; type Tree<T> = (T, Tree<(T, T)>); entity Top { x: Tree<integer> in }",
        ),
        (
            "generic_mutual_cycle",
            "module main; type A<T> = B<(T, T)>; type B<T> = A<(T, T)>; entity Top { x: A<integer> in }",
        ),
        (
            "generic_imported_cycle",
            "module main; use shapes::recursive::Recursive; entity Top { x: Recursive<integer> in }",
        ),
        (
            "generic_constructor_cycle",
            "module main; type Tree<T> = (T, Tree<(T, T)>); fn f() -> integer { return integer(Tree<integer>(1)); }",
        ),
    ] {
        let (rendered, ok) = compile(name, source);
        assert!(!ok, "{name}: a recursive alias must be rejected");
        assert!(rendered.contains("error[E-P002]"), "{name}: {rendered}");
        assert!(
            rendered.contains("is defined in terms of itself"),
            "{name}: {rendered}"
        );
    }
}

#[test]
fn finite_nested_and_repeated_generic_aliases_still_expand() {
    let (rendered, ok) = compile(
        "generic_finite_nesting",
        "module main;\n\
         use shapes::geometry::Pair;\n\
         use shapes::colors;\n\
         type Identity<T> = T;\n\
         type Twice<T> = (Identity<T>, Identity<T>);\n\
         fn f(x: Twice<Identity<Identity<integer>>>, y: Twice<real>,\n\
              p: Pair<Pair<unsigned<8>>>) -> integer { return x.0 + x.1; }\n",
    );
    assert!(
        ok,
        "finite alias applications must remain valid:\n{rendered}"
    );
}

/// Compile `main` beside the shapes modules; the rendered diagnostics, and
/// whether the compilation succeeded.
fn compile(name: &str, main: &str) -> (String, bool) {
    let dir = std::env::temp_dir().join(format!("siox_import_forms_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("shapes")).unwrap();
    for (path, source) in SHAPES {
        std::fs::write(dir.join(path), source).unwrap();
    }
    let entry = dir.join("main.siox");
    std::fs::write(&entry, main).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::path(&entry), Emit::Metadata),
    );
    let _ = std::fs::remove_dir_all(dir);
    (compilation.render_diagnostics(), compilation.succeeded())
}

#[test]
fn cyclic_metadata_defaults_remain_invalid() {
    let (rendered, ok) = compile(
        "metadata_cycle",
        "module main; attr tag: integer for entity = VALUE;\n\
         const VALUE: integer = Device::tag; entity Device {}",
    );
    assert!(!ok, "metadata must not hide a constant cycle: {rendered}");
    assert!(rendered.contains("expects an integer value"), "{rendered}");
}

#[test]
fn receiver_attributes_do_not_become_module_paths() {
    let (rendered, ok) = compile(
        "receiver_attributes",
        r#"module main;
        const LIMIT: integer = 4;
        const width: integer = 2;
        fn helper() -> integer { return 1; }
        fn relative() -> integer { return self::LIMIT + self::width; }
        #[vector] struct Samples([Bit; 4]);
        impl Samples {
            pub attr width: integer = self::length;
            pub fn size() -> integer { return self::length + self::width + main::LIMIT + self::helper(); }
        }
        fn length(geometry: [integer; 4]) -> integer {
            return geometry::length;
        }
        "#,
    );
    assert!(
        ok,
        "receiver and module qualification remain distinct:\n{rendered}"
    );
}

#[test]
fn every_import_form_resolves() {
    let (rendered, ok) = compile(
        "all",
        "module main;\n\
         use std::{math::{self, PI}, numeric::{Word8 = Byte}};\n\
         use shapes::geometry::*;\n\
         use shapes::colors::{self, Color::{self, Red}};\n\
         use self::Mode::{Fast, Slow};\n\
         use shapes::facade;\n\
         pub use shapes::colors::HUES;\n\
         enum Mode { Fast, Slow }\n\
         fn f(m: Mode, k: Corner) -> integer {\n\
             use shapes::colors::double;\n\
             use shapes::geometry::Corner::*;\n\
             let _p: Pair<unsigned<8>> = Pair<unsigned<8>> { .valid = '1', .data = 9 };\n\
             let _w: Word8 = 200;\n\
             let _r: real = PI;\n\
             let _c: Color = Red;\n\
             match k { NorthEast => { return 0; } SouthWest => {} }\n\
             match m {\n\
                 Fast => { return double(SIDES) + colors::HUES + math::max(1, 2); }\n\
                 Slow => { return facade::math::max(1, 2); }\n\
             }\n\
         }\n",
    );
    assert!(ok, "every form resolves:\n{rendered}");
    assert!(
        !rendered.contains("unused"),
        "no import is reported unused:\n{rendered}"
    );
}

/// Two globs bringing the same name are fine until the name is used, and the
/// use reports the ambiguity once, without a cascade.
#[test]
fn a_name_from_two_globs_is_ambiguous_only_where_used() {
    let header = "module main;\nuse shapes::geometry::*;\nuse shapes::colors::*;\n";
    let (rendered, ok) = compile(
        "unused_ambiguity",
        &format!("{header}fn f() -> integer {{ return SIDES + HUES; }}\n"),
    );
    assert!(ok, "an unused ambiguity is not an error:\n{rendered}");

    let (rendered, ok) = compile(
        "ambiguity",
        &format!("{header}fn f() -> integer {{ return double(2); }}\n"),
    );
    assert!(!ok);
    assert!(rendered.contains("`double` is ambiguous"), "{rendered}");
    assert!(
        !rendered.contains("unknown function"),
        "no cascade:\n{rendered}"
    );

    // An explicit import is stronger than both globs.
    let (rendered, ok) = compile(
        "explicit_wins",
        &format!(
            "{header}use shapes::colors::double;\nfn f() -> integer {{ return double(2); }}\n"
        ),
    );
    assert!(ok, "{rendered}");
}

#[test]
fn an_import_cannot_pass_through_a_type_alias() {
    let (rendered, ok) = compile(
        "through_alias",
        "module main;\nuse shapes::geometry::Hue::Red;\n",
    );
    assert!(!ok);
    assert!(
        rendered.contains("cannot pass through the type alias `Hue`"),
        "{rendered}"
    );
}

/// The variant's module is loaded even when nothing else imports it, and a
/// name the enum does not have is reported as such.
#[test]
fn a_variant_import_loads_its_module_and_checks_the_variant() {
    let (rendered, ok) = compile(
        "variant_only",
        "module main;\nuse shapes::colors::Color::Red;\n",
    );
    assert!(ok, "{rendered}");

    let (rendered, ok) = compile(
        "bad_variant",
        "module main;\nuse shapes::colors::Color::Blue;\n",
    );
    assert!(!ok);
    assert!(
        rendered.contains("`Blue` is not a variant of enum `Color`"),
        "{rendered}"
    );
}

#[test]
fn self_names_a_module_or_an_enum() {
    let (rendered, ok) = compile(
        "bad_self",
        "module main;\nuse shapes::colors::double::{self};\n",
    );
    assert!(!ok);
    assert!(rendered.contains("names a module or an enum"), "{rendered}");
}

/// Explicit names conflict loudly; a local declaration silently beats a glob.
#[test]
fn explicit_names_conflict_and_locals_beat_globs() {
    let (rendered, ok) = compile(
        "two_explicit",
        "module main;\nuse shapes::colors::double;\nuse shapes::geometry::double;\n",
    );
    assert!(
        !ok,
        "two explicit imports of one name conflict:\n{rendered}"
    );

    let (rendered, ok) = compile(
        "explicit_and_local",
        "module main;\nuse shapes::colors::double;\nfn double(x: integer) -> integer { return x; }\n",
    );
    assert!(
        !ok,
        "an explicit import conflicts with a local declaration:\n{rendered}"
    );

    let (rendered, ok) = compile(
        "local_beats_glob",
        "module main;\nuse shapes::colors::*;\n\
         fn double(x: integer) -> integer { return x; }\n\
         fn f() -> integer { return double(HUES); }\n",
    );
    assert!(ok, "a local declaration shadows a glob:\n{rendered}");
}

#[test]
/// A struct whose parameters shape its base's index range is that family
/// over the range: `F<8, 4>` is `[F; 3..-4]`, in a type, a constructor and
/// through an alias; the range written by hand is an error naming the
/// parameter form.
fn a_format_struct_is_its_family_over_the_range() {
    let format = "#[vector] struct F<W: integer, R: integer>([Logic; W - R - 1 .. 0 - R]);\n";
    let (rendered, ok) = compile(
        "format_struct",
        &format!(
            "module main;\n{format}type Q = F<8, 4>;\n\
             #[test] entity T {{}}\n\
             impl T {{\n  let a: F<8, 4>;\n  let b: Q;\n\
             check: process {{ assert!(a::high == 3 and a::low == 0 - 4 and b::length == 8, \"F<8, 4>\"); }}\n}}\n"
        ),
    );
    assert!(ok, "{rendered}");
    let (rendered, ok) = compile(
        "format_struct_range",
        &format!("module main;\n{format}entity E {{ a: [F; 3..-4] in }}\nimpl E {{}}\n"),
    );
    assert!(
        !ok && rendered.contains("`F` takes its format as parameters"),
        "{rendered}"
    );
}

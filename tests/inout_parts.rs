//! An `inout` port on a part of a signal drives that part. It only read it
//! before, so what the port drove was lost without a word; what agrees with
//! VHDL is in `tests/mirror/logic_inout_part*.siox`.

use std::process::Command;

fn run(name: &str, source: &str) -> (bool, String) {
    let dir = std::env::temp_dir().join(format!("siox_inout_parts_{}_{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.siox");
    let binary = dir.join("m");
    std::fs::write(&file, source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["-A", "warnings", "--test"])
        .arg(&file)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&output.stderr).into_owned();
    let built = output.status.success();
    if built {
        let output = Command::new(&binary).output().unwrap();
        text = String::from_utf8_lossy(&output.stdout).into_owned();
    }
    std::fs::remove_dir_all(&dir).unwrap();
    (built, text)
}

/// Struct ports on an element of an array and on a name of the test, and a
/// port with a generic length on a slice.
#[test]
fn structs_and_slices_drive() {
    let (built, text) = run(
        "structs",
        r#"module m;
use std::logic::Logic;
struct Two { pub a: Logic, pub b: [Logic; 2] }
entity S { p: Two inout, en: Logic in, v: Logic in }
impl S { p.a = if en == '1' { v } else { 'Z' }; p.b = if en == '1' { "10" } else { "ZZ" }; }
entity N<W: integer> { p: [Logic; W] inout, en: Logic in }
impl<W: integer> N<W> { p[0] = if en == '1' { '1' } else { 'Z' }; }
entity In { arr: [Two; 2] out, n: [Logic; 6] out, en: Logic in, e2: Logic in }
impl In {
    let x: [Two; 2]; let y: [Logic; 6];
    let s0: S = { .p = x[0], .en = en, .v = '1' };
    let s1: S = { .p = x[0], .en = e2, .v = '0' };
    let m: N<3> = { .p = y[1..3], .en = en };
    arr = x; n = y;
}
#[test] entity T {}
impl T {
    let en: Logic = '1'; let e2: Logic = '0'; let t: Two; let arr: [Two; 2]; let n: [Logic; 6];
    let s0: S = { .p = t, .en = en, .v = '1' };
    let s1: S = { .p = t, .en = e2, .v = '0' };
    let i: In = { .arr = arr, .n = n, .en = en, .e2 = e2 };
    process {
        await 1ns; print!("|{} {} {} {} {}", t.a, t.b, arr[0].a, arr[0].b, n);
        e2 = '1'; await 1ns; print!("|{} {} {} {} {}", t.a, t.b, arr[0].a, arr[0].b, n);
        en = '0'; await 1ns; print!("|{} {} {} {} {}", t.a, t.b, arr[0].a, arr[0].b, n);
    }
}
"#,
    );
    assert!(built, "{text}");
    for line in [
        "|'1' 10 '1' 10 U1UUUU",
        "|'X' 10 'X' 10 U1UUUU",
        "|'0' 10 '0' 10 UZUUUU",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
}

/// A process that assigns a struct, which is several signals, has no driver of
/// its own for it yet.
#[test]
fn a_struct_that_the_test_writes_is_refused() {
    let (built, text) = run(
        "refused",
        "module m;\nuse std::logic::Logic;\nstruct Two { pub a: Logic, pub b: Logic }\n\
         entity D { p: Two inout }\nimpl D { p.a = '1'; p.b = '1'; }\n\
         #[test] entity T {}\nimpl T { let t: Two; let d: D = { .p = t };\n\
         process { t.a = '0'; await 1ns; } }\n",
    );
    assert!(!built, "{text}");
    assert!(
        text.contains("error[E-P008]: `t` is on an `inout` port"),
        "{text}"
    );
}

/// Two sources of one element of a type without `Resolve` are an error, as in
/// an entity, and of different elements are none.
#[test]
fn an_element_has_one_source_without_resolve() {
    let source = |element: usize| {
        format!(
            "module m;\nuse std::logic::Bit;\n#[test] entity T {{}}\nimpl T {{ let b: [Bit; 4];\n\
             process {{ b[1] = '0'; }}\n\
             process {{ b[{element}] = '1'; await 1ns; print!(\"b {{}}\", b); }} }}\n"
        )
    };
    let (built, text) = run("shared", &source(1));
    assert!(!built, "{text}");
    assert!(
        text.contains("error[E-P014]: `T.b[1]` is driven by 2 conflicting sources"),
        "{text}"
    );
    let (built, text) = run("apart", &source(2));
    assert!(built && text.contains("b 0010"), "{text}");
}

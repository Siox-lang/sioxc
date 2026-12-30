//! #779: generic arguments. A generic `Assign` converted to any target when
//! its two sides' arguments differed, `Assign<Pair<A, B>>` (a nested generic
//! of two arguments) was never collected, and value arguments were erased:
//! a `SrcPkt<16>` assigned, converted and connected as a `SrcPkt<8>`.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

#[test]
fn a_generic_into_converts_only_to_what_its_parameters_spell() {
    let path = std::env::temp_dir().join("siox_issue_779.siox");
    let text = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory(path, REFUSED),
            Emit::Metadata,
        ))
        .render_diagnostics();
    assert_eq!(
        text.matches("cannot initialize Target with Source without an explicit conversion")
            .count(),
        1,
        "{text}"
    );
    // The issue's hardware `p8 = p16` is a mismatch of value arguments.
    assert!(
        text.contains("cannot assign SrcPkt<16> to SrcPkt<8>"),
        "{text}"
    );
    // So is its connection, reported beside it.
    assert!(
        text.contains("the port is `SrcPkt<16>` but `p8` is `SrcPkt<8>`"),
        "{text}"
    );
    assert_eq!(text.matches("error[").count(), 3, "{text}");
}

#[test]
fn value_arguments_tell_instances_apart() {
    let path = std::env::temp_dir().join("siox_issue_779_values.siox");
    let text = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory(path, VALUES),
            Emit::Metadata,
        ))
        .render_diagnostics();
    for message in [
        "cannot assign SrcPkt<16> to SrcPkt<8>",
        "cannot initialize SrcPkt<8> with SrcPkt<16>",
        "cannot initialize DstPkt<8> with SrcPkt<16>",
    ] {
        assert_eq!(text.matches(message).count(), 1, "`{message}`:\n{text}");
    }
    // `SrcPkt<N>` of `N = 16` is `SrcPkt<16>`, and `DstPkt<16>` converts.
    assert_eq!(text.matches("error[").count(), 3, "{text}");
}

#[cfg(feature = "llvm")]
fn build(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_issue_779_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .arg(&file)
        .arg("-o")
        .arg(dir.join("t.bin"))
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).to_string(),
        dir,
    )
}

#[cfg(feature = "llvm")]
#[test]
fn generic_conversions_bind_their_parameters() {
    let (ok, text, dir) = build("convert", CONVERT);
    assert!(ok, "{text}");
    let run = std::process::Command::new(dir.join("t.bin"))
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "{out}");
    assert!(out.contains("t=7 sw=1 2.5 dp=1000"), "{out}");
}

#[cfg(feature = "llvm")]
#[test]
fn a_port_of_another_value_argument_is_reported() {
    let (ok, text, _) = build("port", PORT);
    assert!(!ok, "{text}");
    assert!(
        text.contains("the port is `SrcPkt<16>` but `p8` is `SrcPkt<8>`"),
        "{text}"
    );
    // `Ok<16>`'s `SrcPkt<W>` port takes a `SrcPkt<16>`.
    assert_eq!(text.matches("error[").count(), 1, "{text}");
}

const REFUSED: &str = r#"module test_into_type_arg_bugs;

use std::bits::unsigned;

struct Source<T> { pub val: T }
struct Target<T> { pub val: T }

struct Pair<A, B> { pub a: A, pub b: B }
struct Swapped<A, B> { pub a: B, pub b: A }

impl<A, B> Assign<Pair<A, B>> for Swapped<B, A> {
    static fn assign(value: Pair<A, B>) -> Swapped<B, A> {
        return Swapped<B, A> { .a = value.a, .b = value.b };
    }
}

impl<T> Assign<Source<T>> for Target<integer> {
    static fn assign(value: Source<T>) -> Target<integer> {
        return Target<integer> { .val = 0 };
    }
}

struct SrcPkt<W: integer> { pub val: unsigned<W> }
struct DstPkt<W: integer> { pub val: unsigned<W> }

impl<W: integer> Assign<SrcPkt<W>> for DstPkt<W> {
    static fn assign(value: SrcPkt<W>) -> DstPkt<W> {
        return DstPkt<W> { .val = value.val };
    }
}

entity Hw {
    p16: SrcPkt<16> in,
    p8: SrcPkt<8> out,
}

impl Hw {
    p8 = p16; // Bug 3a: passes Stage 4 and silently truncates 16 bits to 8 bits
}

#[test]
entity Tb {}
impl Tb {
    let p16: SrcPkt<16> = SrcPkt<16> { .val = 1000 };
    let p8: SrcPkt<8>;
    // Bug 3b: SrcPkt<8> wired to SrcPkt<16> port passes Stage 4 and Stage 5!
    let dut_bad: Hw = {
        .p16 = p8,
        .p8 = p8,
    };

    process {
        // Bug 1: Source<integer> converts to Target<[Char; 3]> via Into<Target<integer>>!
        let s: Source<integer> = Source<integer> { .val = 42 };
        let t_str: Target<[Char; 3]> = s;

        // Bug 2: Valid Swapped<real, integer> = Pair<integer, real> is rejected!
        let p: Pair<integer, real> = Pair<integer, real> { .a = 1, .b = 2.5 };
        let sw: Swapped<real, integer> = p;

    }
}
"#;

const CONVERT: &str = r#"module i779b;
use std::bits::unsigned;
struct Source<T> { pub val: T }
struct Target<T> { pub val: T }
struct Pair<A, B> { pub a: A, pub b: B }
struct Swapped<A, B> { pub a: B, pub b: A }
impl<A, B> Assign<Pair<A, B>> for Swapped<B, A> {
    static fn assign(value: Pair<A, B>) -> Swapped<B, A> { return Swapped<B, A> { .a = value.a, .b = value.b }; }
}
impl<T> Assign<Source<T>> for Target<integer> {
    static fn assign(value: Source<T>) -> Target<integer> { return Target<integer> { .val = 7 }; }
}
struct SrcPkt<W: integer> { pub val: unsigned<W> }
struct DstPkt<W: integer> { pub val: unsigned<W> }
impl<W: integer> Assign<SrcPkt<W>> for DstPkt<W> {
    static fn assign(value: SrcPkt<W>) -> DstPkt<W> { return DstPkt<W> { .val = value.val }; }
}
#[test] entity Tb {}
impl Tb {
    process {
        let s: Source<integer> = Source<integer> { .val = 42 };
        let t: Target<integer> = s;
        let p: Pair<integer, real> = Pair<integer, real> { .a = 1, .b = 2.5 };
        let sw: Swapped<real, integer> = p;
        let p16: SrcPkt<16> = SrcPkt<16> { .val = 1000 };
        let dp: DstPkt<16> = p16;
        print!("t={} sw={} {} dp={}\n", t.val, sw.a, sw.b, dp.val);
    }
}
"#;

const PORT: &str = r#"module i779c;
use std::bits::unsigned;
struct SrcPkt<W: integer> { pub val: unsigned<W> }
entity Hw { p16: SrcPkt<16> in, o: unsigned<16> out }
impl Hw { o = p16.val; }
entity Ok<W: integer> { p: SrcPkt<W> in, o: unsigned<W> out }
impl<W: integer> Ok<W> { o = p.val; }
#[test] entity Tb {}
impl Tb {
    let p8: SrcPkt<8>; let p16: SrcPkt<16>; let o: unsigned<16>; let o2: unsigned<16>;
    let bad: Hw = { .p16 = p8, .o = o };
    let good: Ok<16> = { .p = p16, .o = o2 };
    process { await 1ns; }
}
"#;

const VALUES: &str = r#"module i779d;
use std::bits::unsigned;
const N: integer = 16;
struct SrcPkt<W: integer> { pub val: unsigned<W> }
struct DstPkt<W: integer> { pub val: unsigned<W> }
impl<W: integer> Assign<SrcPkt<W>> for DstPkt<W> {
    static fn assign(value: SrcPkt<W>) -> DstPkt<W> { return DstPkt<W> { .val = value.val }; }
}
entity Hw { p16: SrcPkt<16> in, p8: SrcPkt<8> out, pn: SrcPkt<N> out }
impl Hw {
    p8 = p16;
    pn = p16;
}
#[test] entity Tb {}
impl Tb {
    process {
        let p16: SrcPkt<16> = SrcPkt<16> { .val = 1000 };
        let sp8: SrcPkt<8> = p16;
        let dp8: DstPkt<8> = p16;
        let dp16: DstPkt<16> = p16;
        let spn: SrcPkt<N> = p16;
    }
}
"#;

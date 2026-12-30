//! #776: port connection checks. Arrays of the same length and depth passed
//! whatever their elements (`[Pt; 8]` into `unsigned<8>`), and a struct
//! field whose width names a module constant checked as no width at all.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn metadata(name: &str, source: &str) -> String {
    let path = std::env::temp_dir().join(format!("siox_issue_776_{name}.siox"));
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory(path, source),
            Emit::Metadata,
        ))
        .render_diagnostics()
}

#[test]
fn mismatched_array_elements_and_field_widths_are_reported() {
    let text = metadata("issue", ISSUE);
    for message in [
        "the port is `unsigned<8>` but `pts8` is `[Pt; 8]`",
        "the port is `unsigned<8>` but `ints8` is `[integer; 8]`",
        "the port is `[Pt; 2]` but `others2` is `[Other; 2]`",
        "the port is `[Color; 2]` but `states2` is `[State; 2]`",
        "width mismatch on port `x`: the port is `unsigned<8>` but `pkt.a` is `unsigned<16>`",
    ] {
        assert_eq!(text.matches(message).count(), 1, "`{message}`:\n{text}");
    }
}

#[test]
fn logic_vectors_and_families_connect_where_converted() {
    let text = metadata("bits", BITS);
    assert!(!text.contains("error["), "{text}");
    for (written, value, ty, help) in [
        ("unsigned<8>(l)", "l", "[Logic; 8]", "`unsigned<8>(l)`"),
        (
            "unsigned([Logic](b))",
            "b",
            "[Bit; 8]",
            "`unsigned<8>([Logic](b))`",
        ),
        ("unsigned<8>(s)", "s", "signed<8>", "`unsigned<8>(s)`"),
    ] {
        let text = metadata("signs", &BITS.replace(written, value));
        let wanted = format!("the port is `unsigned<8>` but `{value}` is `{ty}`");
        assert_eq!(text.matches(&wanted).count(), 1, "{text}");
        assert_eq!(text.matches("error[").count(), 1, "{text}");
        assert!(text.contains(help), "{text}");
    }
}

const ISSUE: &str = r#"module test_elab_719_followup;

use std::bits::unsigned;

const W: integer = 16;

struct Pt {
    pub x: unsigned<8>,
    pub y: unsigned<8>,
}

struct Other {
    pub a: unsigned<8>,
    pub b: unsigned<8>,
}

struct PktConst {
    pub a: unsigned<W>,
}

enum Color { R, G, B }
enum State { Idle, Run }

entity SubVec8 {
    x: unsigned<8> in,
    y: unsigned<8> out,
}
impl SubVec8 { y = x; }

entity SubPtArr {
    arr: [Pt; 2] in,
    y: unsigned<8> out,
}
impl SubPtArr { y = arr[0].x; }

entity SubColorArr {
    arr: [Color; 2] in,
    y: unsigned<8> out,
}
impl SubColorArr { y = 1; }

entity Hw {
    o1: unsigned<8> out,
    o2: unsigned<8> out,
    o3: unsigned<8> out,
    o4: unsigned<8> out,
    o5: unsigned<8> out,
}

impl Hw {
    let pts8: [Pt; 8];
    let u1: SubVec8 = { .x = pts8, .y = o1 };

    let ints8: [integer; 8];
    let u2: SubVec8 = { .x = ints8, .y = o2 };

    let others2: [Other; 2];
    let u3: SubPtArr = { .arr = others2, .y = o3 };

    let states2: [State; 2];
    let u4: SubColorArr = { .arr = states2, .y = o4 };

    let pkt: PktConst;
    let u5: SubVec8 = { .x = pkt.a, .y = o5 };
}
"#;

const BITS: &str = r#"module i776a;
use std::bits::{unsigned, signed};
use std::logic::{Bit, Logic};
entity Sub { x: unsigned<8> in, y: unsigned<8> out }
impl Sub { y = x; }
#[test] entity Tb {}
impl Tb {
    let l: [Logic; 8]; let b: [Bit; 8]; let s: signed<8>;
    let y1: unsigned<8>; let y2: unsigned<8>; let y3: unsigned<8>;
    let a: Sub = { .x = unsigned<8>(l), .y = y1 };
    let c: Sub = { .x = unsigned([Logic](b)), .y = y2 };
    let d: Sub = { .x = unsigned<8>(s), .y = y3 };
    process { await 1ns; }
}
"#;

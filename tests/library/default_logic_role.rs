#![cfg(feature = "llvm")]

//! The compiler finds std's default logic type and a payload enum's tag by
//! declaration, never by name: a user `ULogic` does not become the type an
//! untyped logic literal takes, and a user enum spelled `..__Tag` does not
//! turn a plain struct into a payload-enum overlay.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;

/// Build `input` (with sibling module files) as a test executable, run it,
/// and return its standard output.
fn run(name: &str, files: &[(&str, &str)], input: &str) -> String {
    let directory = std::env::temp_dir().join(format!(
        "siox_default_logic_role_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    for (file, text) in files {
        std::fs::write(directory.join(file), text).unwrap();
    }
    let binary = directory.join("test.bin");
    let compilation = Compiler::new(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/std")))
        .compile(
            CompileRequest::new(
                SourceInput::memory(directory.join("input.siox"), input),
                Emit::TestExecutable,
            )
            .with_output(&binary),
        );
    assert!(
        compilation.succeeded(),
        "{}\n{:?}\nretained artifact: {}",
        compilation.render_diagnostics(),
        compilation.failure,
        directory.display()
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{stdout}\n{}\nretained artifact: {}",
        String::from_utf8_lossy(&output.stderr),
        directory.display()
    );
    std::fs::remove_dir_all(directory).unwrap();
    stdout
}

/// Untyped bit-string literals in hardware and a testbench, read back
/// element by element through `Logic`.
const LITERALS: &str = r#"
entity Dut { en: Bit in, bus: unsigned<4> out }
impl Dut {
    bus = "ZZZZ";
    if en { bus = "1X0Z"; } else { bus = "ZZZZ"; }
}
#[test] entity T {}
impl T {
    let en: Bit = '0';
    let bus: unsigned<4>;
    let d: Dut = { .en = en, .bus = bus };
    process {
        await 1ns;
        assert!(bus[3] == 'Z' and bus[0] == 'Z', "idle bus is Z");
        print!("idle {:?}", bus);
        en = '1';
        await 1ns;
        assert!(bus[3] == '1' and bus[2] == 'X' and bus[1] == '0' and bus[0] == 'Z',
            "hardware literal");
        print!("driven {:?}", bus);
        let local: unsigned<4> = "Z01X";
        assert!(local[3] == 'Z' and local[2] == '0' and local[1] == '1' and local[0] == 'X',
            "testbench literal");
        print!("local {:?}", local);
    }
}
"#;

/// A user `ULogic` with other discriminants, beside std's and imported
/// where the literals are written, leaves the default logic type std's.
#[test]
fn a_user_ulogic_does_not_become_the_default_logic_type() {
    let plain = run("plain", &[], &format!("module probe;\n{LITERALS}"));
    let user = "module u;\npub enum ULogic { 'X' = 0, 'Z' = 1, '1' = 2, '0' = 3 }\n";
    let shadowed = run(
        "shadowed",
        &[("u.siox", user)],
        &format!(
            "module probe;\nuse u::ULogic;\n{LITERALS}\n\
             #[test] entity Own {{}}\nimpl Own {{ process {{\n\
             let mine: ULogic = 'Z';\nassert!(mine == 'Z', \"user ULogic\");\n}} }}\n"
        ),
    );
    let values = |out: &str| {
        out.lines()
            .filter(|line| {
                ["idle", "driven", "local"]
                    .iter()
                    .any(|p| line.starts_with(p))
            })
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        values(&plain),
        ["idle ZZZZ", "driven 1X0Z", "local Z01X"],
        "{plain}"
    );
    assert_eq!(values(&plain), values(&shadowed), "{shadowed}");
    assert!(shadowed.contains("probe::Own ... ok"), "{shadowed}");
}

/// A user struct whose first field `tag` has a user enum spelled `..__Tag`
/// is an ordinary struct: every field has its own storage, in hardware and
/// in a testbench. A real payload enum beside it still overlays its variants.
#[test]
fn a_user_tag_spelled_enum_is_not_a_payload_enum() {
    let out = run(
        "tag",
        &[],
        r#"module probe;
pub enum Mode__Tag { A, B }
pub struct Rec { pub tag: Mode__Tag, pub x: unsigned<8>, pub y: unsigned<8> }
pub enum Msg { Empty, Word(unsigned<8>), Pair(unsigned<8>, unsigned<8>) }
entity Dut { r: Rec in, sum: unsigned<8> out }
impl Dut {
    sum = r.x + r.y;
}
#[test] entity T {}
impl T {
    let r: Rec = { .tag = Mode__Tag::B, .x = 3, .y = 40 };
    let sum: unsigned<8>;
    let d: Dut = { .r = r, .sum = sum };
    process {
        await 1ns;
        assert!(sum == 43, "hardware fields are separate");
        let local: Rec = { .tag = Mode__Tag::A, .x = 5, .y = 6 };
        assert!(local.x == 5 and local.y == 6, "testbench fields are separate");
        print!("rec {:?}", local);
        let m: Msg = Msg::Pair(1, 2);
        print!("msg {:?}", m);
        let w: Msg = Msg::Word(7);
        print!("word {:?}", w);
    }
}
"#,
    );
    assert!(out.contains("msg Pair(1, 2)"), "{out}");
    assert!(out.contains("word Word(7)"), "{out}");
    assert!(!out.contains("rec A"), "{out}");
}

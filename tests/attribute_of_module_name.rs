//! `m::event` in `module m;`: a port or a field named as the module is the
//! nearer name, as a local is, and its attribute is read. A member of the
//! module is still reached through the same name.

#![cfg(feature = "llvm")]

use std::process::Command;

const SOURCE: &str = r#"module m;
const LIMIT: integer = 3;

struct Row { pub m: [integer; 4] }
impl Row {
    pub fn count() -> integer { return m::length; }             // the field
    pub fn limit() -> integer { return m::LIMIT; }              // the module's constant
}

entity Changes { m: integer in, n: integer out, was: integer out, top: integer out }
impl Changes {
    let c: integer = 0;
    process { if m::event { c = c + 1; was = m::old; } }        // the port
    n = c;
    top = m::LIMIT;                                             // the module's constant
}

#[test] entity Reads {}
impl Reads {
    let m: integer = 0; let n: integer = 0; let was: integer = 0; let top: integer = 0;
    let u: Changes = { .m = m, .n = n, .was = was, .top = top };
    process {
        await 1ns; m = 4; await 1ns; m = 6; await 1ns;
        let row: Row = Row { .m = [1, 2, 3, 4] };
        print!("changes {} was {} top {} count {} limit {}", n, was, top, row.count(), row.limit());
    }
}
"#;

#[test]
fn a_port_and_a_field_win_over_the_module_of_their_name() {
    let dir = std::env::temp_dir().join(format!("siox_attr_module_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.siox");
    std::fs::write(&file, SOURCE).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "-o", "m.bin"])
        .arg(&file)
        .current_dir(&dir)
        .output()
        .unwrap();
    let text = |output: &std::process::Output| {
        String::from_utf8_lossy(&output.stdout).to_string()
            + &String::from_utf8_lossy(&output.stderr)
    };
    assert!(built.status.success(), "{}", text(&built));
    let run = Command::new(dir.join("m.bin")).output().unwrap();
    assert!(run.status.success(), "{}", text(&run));
    assert!(
        text(&run).contains("changes 2 was 4 top 3 count 4 limit 3"),
        "{}",
        text(&run)
    );
    let _ = std::fs::remove_dir_all(dir);
}

//! A testbench array literal with runtime elements on a composite port
//! (`.a = [x, 2, 3]`) was dropped: the port has no root signal, so the
//! connection found nothing to write and the DUT read zero. Each element
//! now writes its leaf, as a scalar expression connection does once.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn runtime_array_literals_drive_composite_ports() {
    let dir =
        std::env::temp_dir().join(format!("siox_runtime_port_literal_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("rl");
    let source = r#"module rl;
use std::linalg::Vector;
entity Sub { a: [integer; 3] in, s: integer out }
impl Sub { s = a[0] * 100 + a[1] * 10 + a[2]; }
entity VSub { a: Vector<integer, 3> in, s: integer out }
impl VSub { s = a[0] * 100 + a[1] * 10 + a[2]; }
entity BSub { b: [Bit; 4] in, o: Bit out, f: Bit out }
impl BSub { o = b[0]; f = b[3]; }
#[test]
entity Tb {}
impl Tb {
    let x: integer = 7;
    let one: Bit = '1';
    let s: integer;
    let v: integer;
    let o: Bit;
    let f: Bit;
    let d: Sub = Sub { .a = [x, 2, x + 1], .s = s };
    let e: VSub = VSub { .a = [3, x, 4], .s = v };
    let g: BSub = BSub { .b = [one, '0', '0', '0'], .o = o, .f = f };
    process {
        await 1ns;
        print!("<s={} v={} o={} f={}>\n", s, v, o, f);
    }
}
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("rl.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = Command::new(&binary).output().unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(out.contains("<s=728 v=374 o='1' f='0'>"), "{out}");
}

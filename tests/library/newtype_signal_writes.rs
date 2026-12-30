//! A number written whole to a signal keeps its sign and its size, whatever
//! number type the two have: `2ns` needs 21 bits, the highest of them set.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn literals_and_negative_numbers_arrive_as_they_are() {
    let source = r#"module m;
struct Steps(integer);
entity E {
    a: integer in, sel: Bit in,
    t: time out, u: time out, s: Steps out, n: integer out, w: integer out, x: integer<-1000..1000> out
}
impl E {
    let narrow: integer<-100..100>;
    narrow = a;
    n = narrow;
    w = if sel == '1' { narrow } else { 200 };
    x = narrow;
    t = 2ns;
    u = 0ns - 2ns;
    s = Steps(-3);
}
#[test] entity Tb {}
impl Tb {
    let a: integer = -4; let sel: Bit = '1';
    let t: time; let u: time; let s: Steps; let n: integer; let w: integer; let x: integer<-1000..1000>;
    let e: E = { .a = a, .sel = sel, .t = t, .u = u, .s = s, .n = n, .w = w, .x = x };
    process {
        await 1ns;
        assert!(t == 2ns);
        assert!(u == 0ns - 2ns);
        print!("{} {} {} {}", integer(s), n, w, x);
        a = -100; sel = '0';
        await 1ns;
        print!("{} {} {}", n, w, x);
    }
}
"#;
    let dir = std::env::temp_dir().join(format!("siox_newtype_writes_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("m.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(dir.join("m")),
    );
    let said = compilation.render_diagnostics();
    assert!(compilation.succeeded(), "{said} {:?}", compilation.failure);
    let output = Command::new(dir.join("m")).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("-3 -4 -4 -4\n-100 200 -100\n"), "{text}");
}

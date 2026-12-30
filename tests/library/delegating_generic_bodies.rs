//! A generic impl body that delegates to another generic operation on
//! `self` (a method calling an operator, an operator calling a method, and
//! two levels of that) keeps its shape in hardware, as it does in a
//! testbench. Lane values checked against hand-computed results.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_delegating_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = Command::new(&binary).output().expect("run the test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{name}: native test exited {}\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    stdout.replace('\n', "")
}

const PAIR: &str = r#"module m;
use std::bits::unsigned;
use std::ops::Mul;
pub struct Pair<T>([T; 2]);
impl<T> Pair<T> {
    pub fn dot(rhs: Pair<T>) -> T { return self.0[0] * rhs.0[0] + self.0[1] * rhs.0[1]; }
    // A method calling an operator on `self`.
    pub fn scale(s: T) -> Pair<T> { return self * s; }
    // Method -> operator -> method.
    pub fn norm2() -> T { return self * self; }
    // Method -> method -> operator, with an operator -> method argument.
    pub fn project(rhs: Pair<T>) -> Pair<T> { return self.scale(self * rhs); }
}
impl<T> Mul<T, Pair<T>> for Pair<T> {
    fn mul(rhs: T) -> Pair<T> {
        let r: Pair<T> = self;
        r.0[0] = self.0[0] * rhs;
        r.0[1] = self.0[1] * rhs;
        return r;
    }
}
// An operator calling a method on `self`.
impl<T> Mul<Pair<T>, T> for Pair<T> {
    fn mul(rhs: Pair<T>) -> T { return self.dot(rhs); }
}
"#;

#[test]
fn delegating_generic_bodies_in_hardware_and_a_testbench() {
    let source = format!(
        "{PAIR}{}",
        r#"pub entity Dut {
    a: Pair<unsigned<8>> in,
    b: Pair<unsigned<8>> in,
    s: unsigned<8> in,
    d: unsigned<8> out,
    k: Pair<unsigned<8>> out,
    n: unsigned<8> out,
    p: Pair<unsigned<8>> out,
}
impl Dut {
    d = a * b;
    k = a.scale(s);
    n = a.norm2();
    p = a.project(b);
}
#[test] entity Tb {}
impl Tb {
    let a: Pair<unsigned<8>> = Pair { [2, 3] };
    let b: Pair<unsigned<8>> = Pair { [4, 5] };
    let s: unsigned<8> = 3;
    let d: unsigned<8>;
    let k: Pair<unsigned<8>>;
    let n: unsigned<8>;
    let p: Pair<unsigned<8>>;
    let dut: Dut = Dut { .a = a, .b = b, .s = s, .d = d, .k = k, .n = n, .p = p };
    process {
        await 1ns;
        print!("hw <{} {} {} {} {} {} {}>\n", d, k.0[0], k.0[1], n, p.0[0], p.0[1], s);
        let td: unsigned<8> = a * b;
        let tk: Pair<unsigned<8>> = a.scale(s);
        let tn: unsigned<8> = a.norm2();
        let tp: Pair<unsigned<8>> = a.project(b);
        print!("tb <{} {} {} {} {} {} {}>\n", td, tk.0[0], tk.0[1], tn, tp.0[0], tp.0[1], s);
    }
}
"#
    );
    let out = run("pair", &source);
    // a = (2, 3), b = (4, 5): a * b = 23, a * 3 = (6, 9), |a|^2 = 13,
    // a * (a * b) = (46, 69).
    for expected in ["hw <23 6 9 13 46 69 3>", "tb <23 6 9 13 46 69 3>"] {
        assert!(out.contains(expected), "missing `{expected}` in {out}");
    }
}

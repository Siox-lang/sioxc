//! A method on a call result in hardware: the receiver's layout is the
//! generic impl's return type with its parameters bound
//! (`a.transpose()` is a `Matrix<unsigned<8>, 3, 2>`), so `self` indexes in
//! the inlined body. Non-square chains, hardware and process consumers, and
//! lane values checked against hand-computed products.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_linalg_receivers_{}", std::process::id()));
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
    let output = Command::new(&binary)
        .output()
        .expect("run the emitted linalg test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{name}: native test exited {}\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    stdout.replace('\n', "")
}

#[test]
fn methods_on_call_results_in_hardware() {
    let out = run(
        "chain",
        r#"module chain;
use std::bits::unsigned;
use std::linalg::{Vector, Matrix};
pub entity Sink {
    x: Vector<unsigned<8>, 3> in,
    y: Vector<unsigned<8>, 3> out,
}
impl Sink {
    y = x;
}
pub entity Chain {
    v: Vector<unsigned<8>, 3> in,
    a: Matrix<unsigned<8>, 2, 3> in,
    x: Vector<unsigned<8>, 2> in,
    r: Matrix<unsigned<8>, 2, 2> out,
    t: Matrix<unsigned<8>, 3, 2> out,
    w: Vector<unsigned<8>, 2> out,
    z: Vector<unsigned<8>, 3> out,
    c: Matrix<unsigned<8>, 2, 3> out,
    p: Vector<unsigned<8>, 2> out,
    s: Vector<unsigned<8>, 3> out,
}
impl Chain {
    let b: Matrix<unsigned<8>, 3, 2> = [[1, 0], [0, 1], [1, 1]];
    r = a * b;
    t = a.transpose();
    w = a.apply(v);
    z = a.transpose().apply(a.apply(v));
    c = a * b * a;
    p = (a * b).apply(x);
    let sink: Sink = Sink { .x = a.transpose().apply(x), .y = s };
}
#[test] entity Tb {}
impl Tb {
    let v: Vector<unsigned<8>, 3> = [1, 2, 3];
    let a: Matrix<unsigned<8>, 2, 3> = [[1, 2, 0], [0, 1, 3]];
    let x: Vector<unsigned<8>, 2> = [1, 2];
    let r: Matrix<unsigned<8>, 2, 2>;
    let t: Matrix<unsigned<8>, 3, 2>;
    let w: Vector<unsigned<8>, 2>;
    let z: Vector<unsigned<8>, 3>;
    let c: Matrix<unsigned<8>, 2, 3>;
    let p: Vector<unsigned<8>, 2>;
    let s: Vector<unsigned<8>, 3>;
    let dut: Chain = Chain { .v = v, .a = a, .x = x, .r = r, .t = t, .w = w, .z = z, .c = c, .p = p, .s = s };
    process {
        await 1ns;
        print!("hw r <{} {} {} {}>\n", r.0[0][0], r.0[0][1], r.0[1][0], r.0[1][1]);
        print!("hw t <{} {} {} {} {} {}>\n", t.0[0][0], t.0[0][1], t.0[1][0], t.0[1][1], t.0[2][0], t.0[2][1]);
        print!("hw w <{} {}> z <{} {} {}>\n", w.0[0], w.0[1], z.0[0], z.0[1], z.0[2]);
        print!("hw c <{} {} {} {} {} {}>\n", c.0[0][0], c.0[0][1], c.0[0][2], c.0[1][0], c.0[1][1], c.0[1][2]);
        print!("hw p <{} {}> s <{} {} {}>\n", p.0[0], p.0[1], s.0[0], s.0[1], s.0[2]);
        let b: Matrix<unsigned<8>, 3, 2> = [[1, 0], [0, 1], [1, 1]];
        let pz: Vector<unsigned<8>, 3> = a.transpose().apply(a.apply(v));
        let pc: Matrix<unsigned<8>, 2, 3> = a * b * a;
        let pp: Vector<unsigned<8>, 2> = (a * b).apply(x);
        print!("tb z <{} {} {}>\n", pz.0[0], pz.0[1], pz.0[2]);
        print!("tb c <{} {} {} {} {} {}>\n", pc.0[0][0], pc.0[0][1], pc.0[0][2], pc.0[1][0], pc.0[1][1], pc.0[1][2]);
        print!("tb p <{} {}>\n", pp.0[0], pp.0[1]);
    }
}
"#,
    );
    for expected in [
        "hw r <1 2 3 4>",
        "hw t <1 0 2 1 0 3>",
        "hw w <5 11> z <5 21 33>",
        "hw c <1 4 6 3 10 12>",
        "hw p <5 11> s <1 4 6>",
        "tb z <5 21 33>",
        "tb c <1 4 6 3 10 12>",
        "tb p <5 11>",
    ] {
        assert!(out.contains(expected), "missing `{expected}` in {out}");
    }
}

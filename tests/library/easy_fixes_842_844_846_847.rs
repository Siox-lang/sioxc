//! Regression tests for issues #842, #844, #846, and #847.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_fixes_842_{}", std::process::id()));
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
    let output = Command::new(&binary).output().unwrap();
    assert!(
        output.status.success(),
        "test binary failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).replace('\n', "")
}

#[test]
fn vec_eq_empty_and_truncate_negative() {
    let out = run(
        "vec_842",
        r#"module vec_842;

#[test]
entity Tb {}
impl Tb {
    process {
        let a: Vec<integer> = [];
        let b: Vec<integer> = [];
        assert!(a == b);

        let v: Vec<integer> = [1, 2, 3];
        v.truncate(-1);
        assert!(v.is_empty());
        assert!(v == a);
        print!("ok842");
    }
}
"#,
    );
    assert!(out.contains("ok842"), "{out}");
}

#[test]
fn assoc_types_construct_callee_chain_and_local_collision() {
    let out = run(
        "assoc_844",
        r#"module assoc_844;

use std::bits::unsigned;

struct Wrap { pub v: integer }

trait Maker {
    type Out;
    fn make() -> Self::Out;
}

impl Maker for integer {
    type Out = Wrap;
    fn make() -> Self::Out {
        return Self::Out { .v = self + 1 };
    }
}

trait Conv {
    type Target;
    fn conv() -> Self::Target;
}

impl Conv for integer {
    type Target = unsigned<8>;
    fn conv() -> Self::Target {
        return Self::Target(self);
    }
}

trait Chain {
    type A;
    type B;
    fn id(x: Self::A) -> Self::B;
}

impl Chain for integer {
    type A = integer;
    type B = Self::A;
    fn id(x: Self::A) -> Self::B {
        let tmp: Self::B = x;
        return tmp;
    }
}

trait Iterator {
    fn step() -> integer;
}

struct LocalCounter { pub n: integer }

impl Iterator for LocalCounter {
    fn step() -> integer {
        return self.n + 1;
    }
}

#[test]
entity Tb {}
impl Tb {
    process {
        let base: integer = 5;
        let w: Wrap = base.make();
        let u: unsigned<8> = base.conv();
        let c: integer = base.id(12);
        let lc: LocalCounter = LocalCounter { .n = 7 };
        assert!(w.v == 6);
        assert!(u == 5);
        assert!(c == 12);
        assert!(lc.step() == 8);
        print!("ok844");
    }
}
"#,
    );
    assert!(out.contains("ok844"), "{out}");
}

#[test]
fn generate_signal_shadowing_in_processes() {
    let out = run(
        "gen_846",
        r#"module gen_846;

use std::bits::unsigned;

entity GenShadowDut {
    a: [unsigned<8>; 2] in,
    y: [unsigned<8>; 2] out,
    z: [unsigned<8>; 2] out,
    loop_y: [unsigned<8>; 2] out,
}

impl GenShadowDut {
    for k in 0..1 {
        let s: unsigned<8> = a[k] + 1;
        y[k] = s;
        process {
            let s: unsigned<8> = 99;
            z[k] = s;
        }
    }

    stages: for k in 0..1 {
        let r: unsigned<8>;
        process {
            r = a[k];
            let acc: unsigned<8> = 0;
            for r in 0..2 {
                acc = acc + unsigned<8>(r);
            }
            loop_y[k] = acc;
        }
    }
}

#[test]
entity Tb {}
impl Tb {
    let a: [unsigned<8>; 2] = [10, 20];
    let y: [unsigned<8>; 2] = [0, 0];
    let z: [unsigned<8>; 2] = [0, 0];
    let loop_y: [unsigned<8>; 2] = [0, 0];
    let dut: GenShadowDut = GenShadowDut { .a = a, .y = y, .z = z, .loop_y = loop_y };

    process {
        await 1ns;
        assert!(y[0] == 11 and y[1] == 21);
        assert!(z[0] == 99 and z[1] == 99);
        assert!(loop_y[0] == 3 and loop_y[1] == 3);
        print!("ok846");
    }
}
"#,
    );
    assert!(out.contains("ok846"), "{out}");
}

#[test]
fn syntax_pass_order_try_assoc_block_match_and_block_gen() {
    let out = run(
        "pass_order_847",
        r#"module pass_order_847;

use std::bits::unsigned;

trait Fallible {
    type Out;
    fn run(x: Option<integer>) -> Self::Out;
}

impl Fallible for integer {
    type Out = Option<integer>;
    fn run(x: Option<integer>) -> Self::Out {
        let v: integer = x?;
        return Some(v + self);
    }
}

entity BlkMatchDut {
    a: unsigned<8> in,
    y: unsigned<8> out,
}

impl BlkMatchDut {
    blk: {
        let x: unsigned<8>;
        process {
            x = 99;
            let o: Option<unsigned<8>> = Some(a);
            match o {
                Some(x) => { y = x; }
                None => { y = 0; }
            }
        }
    }
}

entity BlkGenRegDut {
    clk: Bit in,
    rst: Bit in,
    y: [unsigned<8>; 2] out,
}

impl BlkGenRegDut {
    blk: {
        for k in 0..1 {
            let r: unsigned<8>;
            process {
                if clk::event and clk == '1' {
                    if rst == '1' { r = 0; } else { r = r + unsigned<8>(k + 1); }
                }
            }
            y[k] = r;
        }
    }
}

#[test]
entity Tb {}
impl Tb {
    let ma: unsigned<8> = 42;
    let my: unsigned<8> = 0;
    let d1: BlkMatchDut = BlkMatchDut { .a = ma, .y = my };

    let clk: Bit = '0';
    let rst: Bit = '1';
    let reg_y: [unsigned<8>; 2] = [0, 0];
    let d2: BlkGenRegDut = BlkGenRegDut { .clk = clk, .rst = rst, .y = reg_y };

    process {
        let base: integer = 5;
        let some10: Option<integer> = Some(10);
        let none_i: Option<integer> = None;
        assert!(base.run(some10).unwrap() == 15);
        assert!(base.run(none_i).is_none());

        clk = '0'; await 1ns;
        clk = '1'; await 1ns;
        rst = '0';
        clk = '0'; await 1ns;
        clk = '1'; await 1ns;
        clk = '0'; await 1ns;
        clk = '1'; await 1ns;
        assert!(my == 42);
        assert!(reg_y[0] == 2 and reg_y[1] == 4);
        print!("ok847");
    }
}
"#,
    );
    assert!(out.contains("ok847"), "{out}");
}

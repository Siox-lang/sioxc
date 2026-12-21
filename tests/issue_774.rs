//! #774: a family literal, `States([..])` over a plain enum or `Bits([..])`
//! over `Bit`, is its array everywhere: hardware initializers and
//! assignments, testbench expressions (comparisons, arguments, struct
//! fields, a function's `return`), negative ranges and indexed unsized
//! families (`Loose<3>([..])`).

#![cfg(feature = "llvm")]

use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_issue_774_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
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
    let stderr = String::from_utf8_lossy(&build.stderr).to_string();
    assert!(build.status.success(), "{name}: {stderr}");
    let run = Command::new(dir.join("t.bin")).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout).to_string();
    assert!(run.status.success(), "{name}: {stdout}");
    stdout
}

#[test]
fn the_issue_program_runs() {
    let out = run("issue", ISSUE);
    assert!(
        out.contains("init=true assign=true eq=true sn=true"),
        "{out}"
    );
}

#[test]
fn hardware_and_statement_literals_cover_ranges_and_indexed_families() {
    let out = run("statements", STATEMENTS);
    assert!(
        out.contains("init=true assign=true n=true sn=true true l=true"),
        "{out}"
    );
}

#[test]
fn literals_in_expressions_are_their_arrays() {
    let out = run("expressions", EXPRESSIONS);
    assert!(
        out.contains("eq=true ne=false mid=true make=true holder=true b='1' beq=true"),
        "{out}"
    );
}

#[test]
fn a_bit_family_literal_initializes_hardware() {
    let out = run("bits", BITS);
    assert!(out.contains("init='1' assign='1' eq=true"), "{out}");
}

const ISSUE: &str = r#"module i774b;
enum State { Idle, Run, Done }
#[vector] struct StatesNeg([State; -2..-1]);
#[derive(Eq)]
#[vector] struct States([State; 3]);
entity Hw { o_init: State out, o_assign: State out }
impl Hw {
    let s1: States = States([State::Idle, State::Run, State::Done]);
    o_init = s1[2];
    let s2: States;
    s2 = States([State::Idle, State::Run, State::Done]);
    o_assign = s2[1];
}
#[test] entity Tb {}
impl Tb {
    let o_init: State; let o_assign: State;
    let dut: Hw = { .o_init = o_init, .o_assign = o_assign };
    process {
        let sn: StatesNeg;
        sn = StatesNeg([State::Run, State::Done]);
        let s: States = States([State::Idle, State::Run, State::Done]);
        let eq: Bool = (s == States([State::Idle, State::Run, State::Done]));
        await 1ns;
        print!("init={} assign={} eq={} sn={}\n", o_init == State::Done, o_assign == State::Run, eq, sn[-1] == State::Done);
    }
}
"#;

const STATEMENTS: &str = r#"module i774d;
enum State { Idle, Run, Done }
#[vector] struct StatesNeg([State; -2..-1]);
#[vector] struct States([State; 3]);
#[vector] struct Loose([State]);
entity Hw { o_init: State out, o_assign: State out, n_assign: State out }
impl Hw {
    let s1: States = States([State::Idle, State::Run, State::Done]);
    o_init = s1[2];
    let s2: States;
    s2 = States([State::Idle, State::Done, State::Run]);
    o_assign = s2[1];
    let n: StatesNeg;
    n = StatesNeg([State::Done, State::Run]);
    n_assign = n[-2];
}
#[test] entity Tb {}
impl Tb {
    let o_init: State; let o_assign: State; let n_assign: State;
    let dut: Hw = { .o_init = o_init, .o_assign = o_assign, .n_assign = n_assign };
    process {
        let sn: StatesNeg;
        sn = StatesNeg([State::Run, State::Done]);
        let l: Loose<3> = Loose<3>([State::Done, State::Idle, State::Run]);
        await 1ns;
        print!("init={} assign={} n={} sn={} {} l={}\n", o_init == State::Done, o_assign == State::Done, n_assign == State::Done, sn[-2] == State::Run, sn[-1] == State::Done, l[0] == State::Done);
    }
}
"#;

const EXPRESSIONS: &str = r#"module i774e;
enum State { Idle, Run, Done }
#[derive(Eq)]
#[vector] struct States([State; 3]);
#[vector] struct Bits([Bit; 3]);
struct Holder { pub s: States }
fn mid(s: States) -> State { return s[1]; }
fn make() -> States { return States([State::Run, State::Run, State::Done]); }
#[test] entity Tb {}
impl Tb {
    process {
        let s: States = States([State::Idle, State::Run, State::Done]);
        let eq: Bool = (s == States([State::Idle, State::Run, State::Done]));
        let ne: Bool = (s == States([State::Idle, State::Done, State::Done]));
        let m: State = mid(States([State::Done, State::Idle, State::Run]));
        let k: States = make();
        let h: Holder = { .s = States([State::Done, State::Done, State::Idle]) };
        let b: Bits = Bits(['1', '0', '1']);
        let beq: Bool = (b == Bits(['1', '0', '1']));
        print!("eq={} ne={} mid={} make={} holder={} b={} beq={}\n", eq, ne, m == State::Idle, k[2] == State::Done, h.s[2] == State::Idle, b[0], beq);
    }
}
"#;

const BITS: &str = r#"module i774a;
#[vector] struct Bits([Bit; 3]);
entity Hw { o_init: Bit out, o_assign: Bit out }
impl Hw {
    let s1: Bits = Bits(['1', '0', '1']);
    o_init = s1[2];
    let s2: Bits;
    s2 = Bits(['0', '1', '1']);
    o_assign = s2[1];
}
#[test] entity Tb {}
impl Tb {
    let o_init: Bit; let o_assign: Bit;
    let dut: Hw = { .o_init = o_init, .o_assign = o_assign };
    process {
        let s: Bits = Bits(['1', '0', '1']);
        let eq: Bool = (s == Bits(['1', '0', '1']));
        await 1ns;
        print!("init={} assign={} eq={}\n", o_init, o_assign, eq);
    }
}
"#;

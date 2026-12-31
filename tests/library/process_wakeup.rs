//! A delta cycle costs what changes in it, not what the design holds.
//!
//! The runtime asked every process after every commit whether something in its
//! sensitivity list had changed, and the commit asked every signal whether it
//! was written. A test of 1,024 registers whose clock never moved took 10 s
//! beside one counter. The commit now lists what changed, the object lists who
//! waits for it, and a block of signals that nothing wrote is skipped whole.
#![cfg(feature = "llvm")]

use std::process::Command;

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

/// Two clocks, `stages` registers in a row on the second, and a counter on
/// the first. The registers take several blocks of signals.
fn design(stages: usize) -> String {
    let mut source = String::from(
        "module m;\n\
         use std::logic::Bit;\n\
         use std::bits::unsigned;\n\
         entity R { clk: Bit in, d: unsigned<8> in, q: unsigned<8> out }\n\
         impl R { process { if clk.rising() { q = d; } } }\n\
         entity Count { clk: Bit in, q: unsigned<8> out }\n\
         impl Count { let n: unsigned<8> = 0; process { if clk.rising() { n = n + 1; } } q = n; }\n\
         entity Top { clk: Bit in, slow: Bit in, c: unsigned<8> out, o: unsigned<8> out }\n\
         impl Top {\n\
         let n: unsigned<8>; let count: Count = { .clk = clk, .q = n }; c = n;\n",
    );
    for stage in 0..stages {
        let input = match stage {
            0 => "n".to_string(),
            _ => format!("w{}", stage - 1),
        };
        source += &format!(
            "let w{stage}: unsigned<8>; \
             let r{stage}: R = {{ .clk = slow, .d = {input}, .q = w{stage} }};\n"
        );
    }
    source + &format!("o = w{};\n}}\n", stages - 1)
}

/// Compile and run the `#[test]` entities of `source`; give what they print.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_wakeup_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let bin = dir.join(format!("{name}.bin"));
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .arg(&file)
        .arg("-o")
        .arg(&bin)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = Command::new(&bin).output().unwrap();
    let printed = String::from_utf8_lossy(&ran.stdout).to_string();
    assert!(
        ran.status.success(),
        "{printed}{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    printed
}

/// Registers in every block hold while only the other clock runs, and all of
/// them take their input at one edge of their own.
#[test]
fn only_the_registers_of_a_clock_wake_with_it() {
    let source = design(150)
        + "#[test] entity T {}\n\
           impl T {\n\
           let clk: Bit = '0'; let slow: Bit = '0'; let c: unsigned<8>; let o: unsigned<8>;\n\
           let t: Top = { .clk = clk, .slow = slow, .c = c, .o = o };\n\
           process {\n\
           for i in 1..7 { clk = '1'; await 1ns; clk = '0'; await 1ns; }\n\
           print!(\"held {} {}\", c, o);\n\
           for i in 1..149 { slow = '1'; await 1ns; slow = '0'; await 1ns; }\n\
           print!(\"before {} {}\", c, o);\n\
           slow = '1'; await 1ns;\n\
           print!(\"after {} {}\", c, o);\n\
           }\n}\n";
    let printed = run("clocks", &source);
    for line in ["held 7 UUUUUUUU", "before 7 UUUUUUUU", "after 7 7"] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
}

/// A clock wakes 64 processes at a time: every register of the test counts each
/// edge once, wherever in a word its process is and whichever test ran before.
#[test]
fn a_clock_wakes_every_register_of_its_test() {
    let test = |name: &str, count: usize| {
        format!(
            "#[test] entity {name} {{}}\n\
             impl {name} {{\n\
             let clk: Bit = '0'; let q: [unsigned<8>; {count}]; let seen: integer = 0;\n\
             for i in 0..{last} {{ let s: Step = {{ .clk = clk, .q = q[i] }}; }}\n\
             process {{ seen = seen + 1; await clk.rising(); await 3ns; }}\n\
             process {{\n\
             for i in 1..4 {{ clk = '1'; await 1ns; clk = '0'; await 1ns; }}\n\
             let sum: integer = 0;\n\
             for i in 0..{last} {{ sum = sum + integer(q[i]); }}\n\
             print!(\"{name} {{}} {{}}\", sum, seen);\n\
             stop();\n\
             }}\n}}\n",
            last = count - 1
        )
    };
    let source = "module m;\n\
         use std::logic::Bit;\n\
         use std::bits::unsigned;\n\
         entity Step { clk: Bit in, q: unsigned<8> out }\n\
         impl Step { let n: unsigned<8> = 0;\n\
         process { if clk.rising() { n = n + 1; } } q = n; }\n"
        .to_string()
        + &test("Few", 3)
        + &test("Many", 70);
    let printed = run("grouped", &source);
    for line in ["Few 12 ", "Many 280 "] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
}

/// A process waiting for a condition, one with a timeout and a testbench
/// process waiting for another's variable all see the change they wait for.
#[test]
fn processes_waiting_for_a_condition_wake() {
    let source = "module m;\n\
         use std::logic::Bit;\n\
         #[test] entity T {}\n\
         impl T {\n\
         let a: Bit = '0'; let b: Bit = '0'; let n: integer = 0;\n\
         process { await 2ns; b = '1'; await 1ns; a = '1'; n = 5; await 5ns; }\n\
         process { await a == '1'; print!(\"a at 3\"); }\n\
         process { await a == '1' and b == '1' for 1ns; print!(\"timed out\"); \
         await a.rising(); print!(\"a rose\"); }\n\
         process { await n == 5; print!(\"n is {}\", n); }\n\
         }\n";
    let printed = run("conditions", source);
    for line in ["a at 3", "timed out", "a rose", "n is 5"] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
}

/// The object lists the processes that wait for each signal once, and a commit
/// visits what was written and what changed before, not every signal.
#[test]
fn a_commit_visits_what_was_written() {
    let emitted = |count| {
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(SourceInput::memory("wakeup.siox", design(count)), Emit::Ir),
        );
        assert!(
            compilation.succeeded(),
            "{}",
            compilation.render_diagnostics()
        );
        siox::llvm::emit_module_ir(&compilation.design.expect("digital IR")).unwrap()
    };
    let commit = |ir: &str| {
        let start = ir.find("define i8 @sx_process_commit()").unwrap();
        ir[start..start + ir[start..].find("\n}").unwrap()].to_string()
    };
    let ir = emitted(150);
    let commit_all = commit(&ir);
    for whole in ["memcpy", "memset", " x i8>"] {
        assert!(
            !commit_all.contains(whole),
            "`{whole}` goes over every signal:\n{commit_all}"
        );
    }
    // The loops and what commits a signal are written once, however many
    // signals there are.
    let few = commit(&emitted(3));
    assert_eq!(few.lines().count(), commit_all.lines().count());
    assert!(ir.contains("@sx_process_waiters = constant"));
}

/// `event` is of the last change alone: a signal that then stays as it is has
/// no event. Its old value stays the value before that change, all of it,
/// as `'last_value` in VHDL.
#[test]
fn a_change_is_an_event_once() {
    let source = "module m;\n\
         use std::logic::*; use std::bits::*;\n\
         entity Seen { a: Logic in, one: Bit in, v: unsigned<7> in, w: unsigned<40> in, \
         x: unsigned<100> in, rises: integer out, sum: unsigned<100> out }\n\
         impl Seen {\n\
         let r: integer = 0; if a.rising() { r = r + 1; } rises = r;\n\
         process { if a::event { \
         sum = unsigned<100>(v::old) + unsigned<100>(w::old) + x::old; } }\n\
         }\n\
         #[test] entity T {}\n\
         impl T {\n\
         let a: Logic = '0'; let one: Bit = '0'; let v: unsigned<7> = 0; \
         let w: unsigned<40> = 0; let x: unsigned<100> = 0;\n\
         let rises: integer; let sum: unsigned<100>;\n\
         let s: Seen = { .a = a, .one = one, .v = v, .w = w, .x = x, \
         .rises = rises, .sum = sum };\n\
         process {\n\
         one = '1'; v = 101; w = 0x10_0000_0000; x = 0x1000_0000_0000_0000_0000; await 1ns;\n\
         v = 102; w = 0x10_0000_0001; x = 0x1000_0000_0000_0000_0001; await 1ns;\n\
         a = '1'; await 1ns; print!(\"first {} {:x}\", rises, sum);\n\
         for i in 1..3 { v = v + 1; await 1ns; }\n\
         a = '0'; await 1ns; print!(\"then {} {:x}\", rises, sum);\n\
         a = '1'; await 1ns; one = '0'; await 1ns; print!(\"last {} {:x}\", rises, sum);\n\
         }\n}\n";
    let printed = run("events", source);
    for line in [
        "first 1 10000000001000000065",
        "then 1 10000000001000000068",
        "last 2 10000000001000000068",
    ] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
}

/// Each element of an array is the port of an instance of its own, two levels
/// up from a register. The array has the values of one clock edge together,
/// also where some stay, and is read on through other connections in the same
/// update.
#[test]
fn an_array_of_connections_changes_as_one() {
    let source = "module m;\n\
         use std::logic::Bit;\n\
         use std::bits::unsigned;\n\
         entity Step { clk: Bit in, every: integer in, q: unsigned<8> out }\n\
         impl Step { let n: unsigned<8> = 0; let at: integer = 0;\n\
         process { if clk.rising() { at = at + 1; if at % every == 0 { n = n + 1; } } } q = n; }\n\
         entity Row { clk: Bit in, q: [unsigned<8>; 70] out }\n\
         impl Row { for i in 0..69 { let s: Step = { .clk = clk, .every = i % 3 + 1, .q = q[i] }; } }\n\
         entity Pass { d: unsigned<8> in, q: unsigned<8> out }\n\
         impl Pass { q = d; }\n\
         entity Top { clk: Bit in, a: [unsigned<8>; 70] out, b: unsigned<8> out }\n\
         impl Top { let q: [unsigned<8>; 70]; let r: Row = { .clk = clk, .q = q }; a = q;\n\
         let p: Pass = { .d = q[69], .q = b }; }\n\
         #[test] entity T {}\n\
         impl T { let clk: Bit = '0'; let a: [unsigned<8>; 70]; let b: unsigned<8>;\n\
         let t: Top = { .clk = clk, .a = a, .b = b };\n\
         process { for i in 0..5 { await 1ns; clk = '1'; await 1ns; clk = '0';\n\
         print!(\"{} {} {} {} {}\", a[0], a[1], a[2], a[68], b); } } }\n";
    let printed = run("array", source);
    let shown: Vec<_> = (printed.lines())
        .filter(|line| line.starts_with(|first: char| first.is_ascii_digit()))
        .collect();
    let expected = [
        "1 1 1 1 1",
        "2 1 1 1 2",
        "3 2 1 1 3",
        "4 2 2 2 4",
        "5 3 2 2 5",
        "6 3 2 2 6",
    ];
    assert_eq!(shown, expected, "{printed}");
}

/// The LLVM IR of `source`, built as a test.
fn native(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_wakeup_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (file, out) = (
        dir.join(format!("{name}.siox")),
        dir.join(format!("{name}.ll")),
    );
    std::fs::write(&file, source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "--emit", "llvm-ir"])
        .args([file.as_os_str(), "-o".as_ref(), out.as_os_str()])
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{errors}");
    std::fs::read_to_string(out).unwrap()
}

/// The registers of a clock run as one process of the scheduler. One that can
/// fail stays by itself, as does one that wakes on something else too: what
/// they do, and which failure is reported, is what it was.
#[test]
fn processes_that_wake_together_run_together() {
    let design = |index: &str| {
        format!(
            "module m;\n\
             use std::logic::Bit;\n\
             use std::bits::unsigned;\n\
             entity E {{ clk: Bit in, rst: Bit in, o: unsigned<8> out }}\n\
             impl E {{\n\
             let a: unsigned<8> = 1; let b: unsigned<8> = 2; let c: unsigned<8> = 3;\n\
             let m: [unsigned<8>; 4] = [0, 0, 0, 0];\n\
             process {{ if clk.rising() {{ a = b; }} }}\n\
             process {{ if clk.rising() {{ m[{index}] = a; }} }}\n\
             process {{ if clk.rising() {{ b = a; }} }}\n\
             process {{ if rst == '1' {{ c = 0; }} else if clk.rising() {{ c = b; }} }}\n\
             o = c;\n\
             }}\n\
             #[test] entity T {{}}\n\
             impl T {{\n\
             let clk: Bit = '0'; let rst: Bit = '0'; let o: unsigned<8>;\n\
             let e: E = {{ .clk = clk, .rst = rst, .o = o }};\n\
             process {{\n\
             for i in 0..2 {{ clk = '1'; await 1ns; clk = '0'; await 1ns; print!(\"o {{}}\", o); }}\n\
             rst = '1'; await 1ns; print!(\"reset {{}}\", o);\n\
             }}\n}}\n"
        )
    };
    let members = |ir: &str| {
        (ir.lines())
            .filter(|line| line.starts_with("@sx.process.given.together."))
            .map(|line| line.matches("ptr null").count() + line.matches("ptr @").count())
            .collect::<Vec<_>>()
    };
    // `a` and `b` exchange their values: neither sees what the other wrote.
    let printed = run("together", &design("0"));
    for line in ["o 2", "o 1", "reset 0"] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
    assert_eq!(members(&native("together", &design("0"))), [3]);
    let checked = native("apart", &design("integer(b)"));
    assert_eq!(members(&checked), [2]);
}

//! What a debugger is shown of a signal in a buffer is copied when the signal
//! has changed, and not all of them at each statement.
//!
//! A byte is read where the simulation has it and its `$logic` in a buffer, so
//! that at any stop one tells whether the other was forgotten.
#![cfg(feature = "llvm")]

use std::process::Command;

/// Signals written by registers, by assignments that run as a group and by
/// connections; storages of a test written whole, in part and by a procedure;
/// and a second test, which starts from a reset.
const SOURCE: &str = "module m; use std::logic::*; use std::bits::*;
entity E { clk: Bit in, d: unsigned<8> in, q: unsigned<8> out }
impl E {
    let a: unsigned<8>;
    let b: unsigned<8>;
    let c: unsigned<8>;
    let r: unsigned<8> = 0;
    c = b + 3;
    a = d + 1;
    b = a + 2;
    process {
        if clk.rising() {
            r = c;
        }
    }
    q = r;
}
fn twice(v: unsigned<8>) {
    let held: unsigned<8> = v;
    v = held + held;
}
#[test] entity First {}
impl First {
    let clk: Bit = '0';
    let d: unsigned<8> = 10;
    let q: unsigned<8>;
    let n: unsigned<8> = 1;
    let e: E = { .clk = clk, .d = d, .q = q };
    process {
        await 1ns; d = 20;
        n[1] = '1';
        await 1ns; clk = '1';
        twice(n);
        await 1ns; clk = '0'; d[7..4] = \"1Z01\";
        n = n + 1;
        await 1ns; clk = '1';
        await 1ns;
        assert!(n == 7);
    }
}
#[test] entity Second {}
impl Second {
    let clk: Bit = '0';
    let d: unsigned<8> = 40;
    let q: unsigned<8>;
    let e: E = { .clk = clk, .d = d, .q = q };
    process {
        await 1ns; clk = '1'; d = 50;
        await 1ns; clk = '0';
        await 1ns; clk = '1';
        await 1ns;
        assert!(q == 56);
    }
}
";

fn build(name: &str, source: &str, arguments: &[&str]) -> std::path::PathBuf {
    let base =
        std::env::temp_dir().join(format!("siox_debug_refresh_{name}_{}", std::process::id()));
    let file = base.with_extension("siox");
    std::fs::write(&file, source).unwrap();
    let written = base.with_extension("bin");
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "--debug"])
        .args(arguments)
        .arg(&file)
        .arg("-o")
        .arg(&written)
        .output()
        .unwrap();
    std::fs::remove_file(file).unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{name}: {errors}");
    written
}

/// Stops at each statement of each process, and asks for every byte there.
const LOOK: &str = "import gdb, re
for setting in ('confirm off', 'pagination off', 'debuginfod enabled off'):
    gdb.execute('set ' + setting)
names = re.findall(r'(\\S+)\\$logic;', gdb.execute('info variables -q logic', to_string=True))
names = [name for name in names if '::' in name]
assert len(names) > 12, names
gdb.execute('rbreak SOURCE:.', to_string=True)
running = [True]
gdb.events.exited.connect(lambda event: running.clear())
gdb.execute('run', to_string=True)
stops, seen, before = 0, {}, None
while running:
    found = gdb.selected_frame().find_sal().symtab
    source = found is not None and found.filename.endswith('.siox')
    # What a process is entered with is copied before its first statement.
    inside = gdb.selected_frame().name()
    if source and inside == before:
        stops += 1
        for name in names:
            value = int(gdb.parse_and_eval(name))
            symbols = gdb.parse_and_eval(name + '$logic')
            for bit in range(8):
                symbol = str(symbols['[%d]' % bit])
                assert symbol in (\"'0'\", \"'1'\", \"'U'\", \"'X'\", \"'Z'\"), symbol
                if symbol in (\"'0'\", \"'1'\"):
                    assert symbol[1] == str(value >> bit & 1), (name, value, str(symbols), stops)
            seen.setdefault(name, set()).add(str(symbols))
    before = inside
    gdb.execute('next' if source else 'continue', to_string=True)
assert stops > 20, stops
still = [name for name in names if len(seen[name]) < 2]
assert not still, still
print('looked at every stop')
";

#[test]
fn a_debugger_is_shown_each_change_at_every_stop() {
    if Command::new("gdb").arg("--version").output().is_err() {
        return;
    }
    let binary = build("stops", SOURCE, &[]);
    let script = binary.with_extension("py");
    let source = binary.with_extension("siox");
    let source = source.file_name().unwrap().to_str().unwrap();
    std::fs::write(&script, LOOK.replace("SOURCE", source)).unwrap();
    let output = Command::new("gdb")
        .args(["-nx", "-q", "--batch"])
        .arg(&binary)
        .arg("-ex")
        .arg(format!("source {}", script.display()))
        .output()
        .unwrap();
    std::fs::remove_file(script).unwrap();
    std::fs::remove_file(binary).unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("looked at every stop"), "{text}\n{errors}");
}

/// The code that runs at each statement is the same for a design of any size.
#[test]
fn what_runs_at_each_statement_does_not_grow_with_the_design() {
    let lines = |instances: u32| {
        let source = format!(
            "module m; use std::logic::*; use std::bits::*;
entity R {{ clk: Bit in, q: unsigned<7> out }}
impl R {{ let r: unsigned<7> = 0; process {{ if clk.rising() {{ r = r + 1; }} }} q = r; }}
#[test] entity T {{}}
impl T {{
  let clk: Bit = '0'; let q: [unsigned<7>; {instances}];
  for i in 0..{} {{ let u: R = {{ .clk = clk, .q = q[i] }}; }}
  process {{ await 1ns; clk = '1'; await 1ns; assert!(q[1] == 1); }}
}}
",
            instances - 1
        );
        let written = build(&format!("ir{instances}"), &source, &["--emit", "llvm-ir"]);
        let ir = std::fs::read_to_string(&written).unwrap();
        std::fs::remove_file(written).unwrap();
        ["refresh", "mark"].map(|name| {
            let start = format!("@sx.debug.{name}(");
            (ir.lines())
                .skip_while(|line| !(line.starts_with("define") && line.contains(&start)))
                .take_while(|line| *line != "}")
                .count()
        })
    };
    let few = lines(4);
    assert!(few[0] > 10 && few[1] > 10, "{few:?}");
    assert_eq!(few, lines(40));
}

/// Only a process has something to copy, which is found after the code that
/// writes the signals.
#[test]
fn a_design_without_a_signal_to_copy_builds() {
    let source = "module m; use std::logic::*; use std::bits::*;
#[test] entity T {}
impl T {
    let clk: Bit = '0';
    process {
        let v: unsigned<8> = 3;
        await 1ns; clk = '1';
        v = v + 1;
        await 1ns;
        assert!(v == 4);
    }
}
";
    let binary = build("process", source, &[]);
    assert!(Command::new(&binary).status().unwrap().success());
    std::fs::remove_file(binary).unwrap();
}

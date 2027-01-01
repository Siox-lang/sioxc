//! A Siox block inside a VHDL or Verilog simulation (`--emit cosim`): each
//! `tests/cosim/NAME.siox` is hosted by NVC in the testbench `tb` of
//! `tests/cosim/NAME.vhd`, and by Icarus Verilog in that of
//! `tests/cosim/NAME.v`, which check it. Without a simulator only the building
//! is tested.

use std::path::{Path, PathBuf};
use std::process::Command;

fn text(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string() + &String::from_utf8_lossy(&output.stderr)
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_cosim_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Build `source` as a plugin in `dir`: what the compiler says, and whether
/// it did.
fn build(dir: &Path, source: &str, options: &[&str]) -> (bool, String) {
    let file = dir.join("block.siox");
    std::fs::write(&file, source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg(&file)
        .args(["--emit", "cosim", "-o"])
        .arg(dir.join("block.so"))
        .args(options)
        .output()
        .unwrap();
    (built.status.success(), text(&built))
}

/// Run the testbench `tb` of `bench` in NVC with the block in `dir`: whether
/// it passes, and what it says. `None` without NVC.
fn host(dir: &Path, bench: &str) -> Option<(bool, String)> {
    Command::new("nvc").arg("--version").output().ok()?;
    let file = dir.join("bench.vhd");
    std::fs::write(&file, bench).unwrap();
    let nvc = |arguments: &[&str]| {
        let library = format!("--work=work:{}", dir.join("work").display());
        Command::new("nvc")
            .current_dir(dir)
            .args(["--std=2008", &library])
            .args(arguments)
            .output()
            .unwrap()
    };
    let analysed = nvc(&["-a", "block.vhd", "bench.vhd", "-e", "tb"]);
    assert!(analysed.status.success(), "{}", text(&analysed));
    let ran = nvc(&["-r", "--load=./block.so", "--stop-time=10us", "tb"]);
    Some((ran.status.success(), text(&ran)))
}

/// The same in Icarus Verilog.
fn host_verilog(dir: &Path, bench: &str) -> Option<(bool, String)> {
    Command::new("iverilog").arg("-V").output().ok()?;
    let file = dir.join("bench.v");
    std::fs::write(&file, bench).unwrap();
    let run = |program: &str, arguments: &[&str]| {
        let mut command = Command::new(program);
        command.current_dir(dir).args(arguments).output().unwrap()
    };
    let compiled = run(
        "iverilog",
        &[
            "-g2012",
            "-s",
            "tb",
            "-o",
            "bench.vvp",
            "block.v",
            "bench.v",
        ],
    );
    assert!(compiled.status.success(), "{}", text(&compiled));
    let ran = run("vvp", &["-m./block.so", "bench.vvp"]);
    Some((ran.status.success(), text(&ran)))
}

/// Host `tests/cosim/NAME.siox`; the testbenches have to end with these
/// reports, that in VHDL and that in Verilog.
fn passes(name: &str, options: &[&str], [vhdl, verilog]: [&str; 2]) {
    let pair = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/cosim")
        .join(name);
    let read = |extension| std::fs::read_to_string(pair.with_extension(extension)).unwrap();
    let dir = scratch(&format!("{name}{}", options.len()));
    let (built, said) = build(&dir, &read("siox"), options);
    assert!(built, "{said}");
    if let Some((passed, said)) = host(&dir, &read("vhd")) {
        assert!(passed && said.contains(vhdl), "{said}");
    }
    if let Some((passed, said)) = host_verilog(&dir, &read("v")) {
        assert!(passed && said.contains(verilog), "{said}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn every_kind_of_port_comes_back_the_same() {
    passes("kinds", &[], ["all kinds the same"; 2]);
}

/// An enum is a type of a package in VHDL and its numbers in Verilog.
#[test]
fn every_value_of_an_enum_comes_back_the_same() {
    for options in [&["--top", "Enums"][..], &["--top", "Enums", "-g"]] {
        passes("enums", options, ["all values the same"; 2]);
    }
}

/// Verilog can hold a number that no value of the enum has.
#[test]
fn a_number_without_a_value_ends_the_simulation() {
    let dir = scratch("number");
    let source = "module m; enum Level { Low = 2, High = 5 }
        entity Echo { i: Level in, o: Level out } impl Echo { o = i; }";
    let (built, said) = build(&dir, source, &[]);
    assert!(built, "{said}");
    let bench = "module tb; reg [2:0] i; wire [2:0] o; Echo dut(i, o);
        initial begin #1 i = 5; #1 $display(\"was %0d\", o); i = 3; #1 $display(\"not reached\"); end
        endmodule";
    if let Some((passed, said)) = host_verilog(&dir, bench) {
        assert!(!passed && said.contains("was 5"), "{said}");
        assert!(!said.contains("not reached"), "{said}");
        let reason = "Echo (tb.dut): a value that its type does not have, at port i";
        assert!(said.contains(reason), "{said}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Each instance of the block has its own state: twenty in a chain.
#[test]
fn instances_do_not_share_what_they_hold() {
    let [first, last] = [60 * 37 % 256, 41 * 37 % 256];
    let report = format!("stages end with {first} and {last}");
    passes("instances", &[], [&report; 2]);
}

/// The testbenches compare the block with the same one in their language: in
/// VHDL in each delta cycle, in Verilog in a ring of registers of both, which
/// works only if each reads the other before the clock's edge changes it.
#[test]
fn a_block_changes_when_its_twin_does() {
    let reports = ["both 00000110 sum 00011100", "both 21 sum 121 ring 0000"];
    passes("together", &[], reports);
    passes("together", &["-g"], reports);
}

const RANGED: &str = "
module ranged;
entity Ranged { i: integer in, o: integer<0..9> out }
impl Ranged { o = i; }
";

#[test]
fn a_failing_block_ends_the_simulation() {
    let dir = scratch("failing");
    let (built, said) = build(&dir, RANGED, &[]);
    assert!(built, "{said}");
    let bench = "
entity tb is end entity;
architecture t of tb is signal i, o : integer := 3;
begin
  dut : entity work.ranged port map (i, o);
  process begin
    wait for 1 ns; assert o = 3 severity failure;
    report \"was fine\";
    i <= 12; wait for 1 ns; report \"not reached\"; wait;
  end process;
end architecture;
";
    if let Some((passed, said)) = host(&dir, bench) {
        assert!(!passed && said.contains("was fine"), "{said}");
        assert!(!said.contains("not reached"), "{said}");
        assert!(said.contains("): the block failed"), "{said}");
        assert!(
            said.contains("`Ranged.o` left its range 0..9 (it was 12)"),
            "{said}"
        );
    }
    let verilog = "
module tb;
  reg signed [63:0] i = 3; wire signed [63:0] o;
  Ranged dut(i, o);
  initial begin
    #1 if (o === 3) $display(\"was fine\");
    i = 12; #1 $display(\"not reached\");
  end
endmodule
";
    if let Some((passed, said)) = host_verilog(&dir, verilog) {
        assert!(!passed && said.contains("was fine"), "{said}");
        assert!(!said.contains("not reached"), "{said}");
        assert!(said.contains("): the block failed"), "{said}");
        assert!(
            said.contains("`Ranged.o` left its range 0..9 (it was 12)"),
            "{said}"
        );
    }
    // Of two instances the message says which, and the other was fine.
    let twice = verilog.replace("  initial begin", "  Ranged two(64'd4, );\n  initial begin");
    if let Some((passed, said)) = host_verilog(&dir, &twice) {
        assert!(!passed && said.contains("was fine"), "{said}");
        assert!(said.contains("Ranged (tb.dut): the block failed"), "{said}");
        assert!(!said.contains("tb.two"), "{said}");
    }
    let twice = bench.replace(
        "  process begin",
        "  two : entity work.ranged port map (4, open);\n  process begin",
    );
    if let Some((passed, said)) = host(&dir, &twice) {
        assert!(!passed && said.contains("was fine"), "{said}");
        assert!(
            said.contains("Ranged (:TB:DUT): the block failed"),
            "{said}"
        );
        assert!(!said.contains(":TWO"), "{said}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_cannot_be_hosted_is_said() {
    let refused = |source: &str, options: &[&str], reason: &str| {
        let dir = scratch("refused");
        let (built, said) = build(&dir, source, options);
        assert!(!built && said.contains(reason), "{said}");
        let _ = std::fs::remove_dir_all(dir);
    };
    refused(RANGED, &["--top", "Other"], "no entity named `Other`");
    let two = format!("{RANGED} entity Two {{ i: integer in }} impl Two {{}}");
    refused(&two, &[], "several entities; choose one with --top");
    refused(
        "module m; entity G<N: integer> { i: integer<0..N> in } impl<N: integer> G<N> {}",
        &[],
        "`G` is generic",
    );
    refused(
        "module m; use std::logic::Logic; entity P { pin: Logic inout } impl P { pin = 'Z'; }",
        &[],
        "port `pin` of `P` goes both ways",
    );
    refused(
        "module m; enum State { Idle, Run, Stop } entity E { s: [State; 4] in } impl E {}",
        &[],
        "port `s` is an array of an enum",
    );
}

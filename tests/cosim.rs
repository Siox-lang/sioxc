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
    host_with(dir, bench, &["--load=./block.so"])
}

fn host_with(dir: &Path, bench: &str, load: &[&str]) -> Option<(bool, String)> {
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
    let ran = nvc(&[&["-r", "--stop-time=10us"], load, &["tb"]].concat());
    Some((ran.status.success(), text(&ran)))
}

/// The same in Icarus Verilog.
fn host_verilog(dir: &Path, bench: &str) -> Option<(bool, String)> {
    host_verilog_with(dir, bench, &["-m./block.so"])
}

fn host_verilog_with(dir: &Path, bench: &str, load: &[&str]) -> Option<(bool, String)> {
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
    let ran = run("vvp", &[load, &["bench.vvp"]].concat());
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

const DELAY: &str = "
module delay;
use std::logic::Logic;
entity Delay<T, N: integer> { clk: Logic in, d: T in, q: T out, n: integer<0..N> out }
impl<T, N: integer> Delay<T, N> {
    let line: [T; N];
    q = line[N - 1]; n = N;
    process { if clk.rising() {
        line[0] = d;
        for i in 1..N - 1 { line[i] = line[i - 1]; }
    } }
}
";

/// The arguments of a generic block are given as it is built, and are part of
/// its name: one simulation has two blocks of one entity.
#[test]
fn a_generic_block_has_the_arguments_of_top() {
    use std::fs::{copy, read_to_string};
    let dir = scratch("generic");
    let (mut vhdl, mut verilog) = (String::new(), String::new());
    for (top, library) in [
        ("Delay<[Logic; 4], 2>", "two.so"),
        ("Delay<N = 3, T = [Logic; 8]>", "three.so"),
    ] {
        let (built, said) = build(&dir, DELAY, &["--top", top]);
        assert!(built, "{said}");
        copy(dir.join("block.so"), dir.join(library)).unwrap();
        vhdl += &read_to_string(dir.join("block.vhd")).unwrap();
        verilog += &read_to_string(dir.join("block.v")).unwrap();
    }
    std::fs::write(dir.join("block.vhd"), vhdl).unwrap();
    std::fs::write(dir.join("block.v"), verilog).unwrap();
    let bench = "
library ieee; use ieee.std_logic_1164.all;
entity tb is end entity;
architecture t of tb is
  signal clk : std_logic := '0'; signal n, m : integer;
  signal a, x : std_logic_vector(3 downto 0) := x\"5\";
  signal b, y : std_logic_vector(7 downto 0) := x\"c3\";
begin
  two : entity work.delay_logic_4_2 port map (clk, a, x, n);
  three : entity work.delay_logic_8_3 port map (clk, b, y, m);
  process begin
    for edge in 1 to 2 loop wait for 1 ns; clk <= '1'; wait for 1 ns; clk <= '0'; end loop;
    wait for 1 ns; report to_string(x) & \" \" & to_string(y) & integer'image(n) & integer'image(m);
    clk <= '1'; wait for 1 ns; report \"then \" & to_string(y); wait;
  end process;
end architecture;
";
    if let Some((passed, said)) = host_with(&dir, bench, &["--load=./two.so,./three.so"]) {
        assert!(passed && said.contains("0101 UUUUUUUU23"), "{said}");
        assert!(said.contains("then 11000011"), "{said}");
    }
    let bench = "
module tb;
  reg clk = 0; reg [3:0] a = 5; reg [7:0] b = 8'hc3; wire [3:0] x; wire [7:0] y;
  wire signed [63:0] n, m;
  Delay_Logic_4_2 two(clk, a, x, n); Delay_Logic_8_3 three(clk, b, y, m);
  initial begin
    repeat (2) begin #1 clk = 1; #1 clk = 0; end
    #1 $display(\"%b %b %0d%0d\", x, y, n, m); clk = 1; #1 $display(\"then %b\", y); $finish;
  end
endmodule
";
    if let Some((passed, said)) = host_verilog_with(&dir, bench, &["-m./two.so", "-m./three.so"]) {
        assert!(passed && said.contains("0101 xxxxxxxx 23"), "{said}");
        assert!(said.contains("then 11000011"), "{said}");
    }
    let _ = std::fs::remove_dir_all(dir);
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
    let generic = "module m; entity G<N: integer, M: integer> { i: integer<0..N> in }
        impl<N: integer, M: integer> G<N, M> {}";
    refused(
        generic,
        &[],
        "give --top its arguments, as in --top \"G<N = .., M = ..>\"",
    );
    refused(generic, &["--top", "G<1>"], "give --top its arguments");
    refused(
        generic,
        &["--top", "G<1, K = 2>"],
        "`G` has no parameter for an argument",
    );
    refused(
        generic,
        &["--top", "G<1, 2, 3>"],
        "`G` has no parameter for an argument",
    );
    refused(
        generic,
        &["--top", "G<1,"],
        "is no entity with its arguments",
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

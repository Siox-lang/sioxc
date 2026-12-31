//! A Siox block inside a VHDL simulation (`--emit cosim`): each
//! `tests/cosim/NAME.siox` is hosted by NVC in the testbench `tb` of
//! `tests/cosim/NAME.vhd`, which checks it. Without NVC only the building is
//! tested.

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

/// Host `tests/cosim/NAME.siox`; the testbench has to end with `report`.
fn passes(name: &str, options: &[&str], report: &str) {
    let pair = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/cosim")
        .join(name);
    let read = |extension| std::fs::read_to_string(pair.with_extension(extension)).unwrap();
    let dir = scratch(&format!("{name}{}", options.len()));
    let (built, said) = build(&dir, &read("siox"), options);
    assert!(built, "{said}");
    if let Some((passed, said)) = host(&dir, &read("vhd")) {
        assert!(passed && said.contains(report), "{said}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn every_kind_of_port_comes_back_the_same() {
    passes("kinds", &[], "all kinds the same");
}

/// The testbench compares the block with the same one in VHDL in each delta
/// cycle.
#[test]
fn a_block_changes_in_the_delta_cycles_of_its_vhdl_twin() {
    passes("together", &[], "both 00000110 sum 00011100");
    passes("together", &["-g"], "both 00000110 sum 00011100");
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
        assert!(said.contains("Ranged: the block failed"), "{said}");
        assert!(said.contains("12"), "the reason: {said}");
    }
    let twice = bench.replace(
        "  process begin",
        "  two : entity work.ranged port map (i, open);\n  process begin",
    );
    if let Some((passed, said)) = host(&dir, &twice) {
        assert!(!passed && said.contains("more than one instance"), "{said}");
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
        "module m; enum State { Idle, Run, Stop } entity E { s: State in } impl E {}",
        &[],
        "port `s` is an enum",
    );
}

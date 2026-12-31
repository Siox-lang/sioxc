//! A scheduler outside the runtime drives a design: `sx_sim_*` and
//! `sx_deposit`, as a host simulator does (siox-paper, `docs/co-simulation.md`).

use std::path::Path;
use std::process::Command;

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

const COUNTER: &str = "
module counter;
use std::logic::Logic;
use std::bits::unsigned;
entity Counter {
    clk: Logic in, rst: Logic in, step: unsigned<8> in, wide: unsigned<100> in,
    q: unsigned<8> out, twice: unsigned<8> out, same: unsigned<100> out
}
impl Counter {
    let n: unsigned<8> = 0;
    process { if clk.rising() { if rst == '1' { n = 0; } else { n = n + step; } } }
    q = n;
    twice = q + q;
    same = wide;
}
#[test] entity Outside {}
impl Outside {
    let clk: Logic; let rst: Logic; let step: unsigned<8>; let wide: unsigned<100>;
    let q: unsigned<8>; let twice: unsigned<8>; let same: unsigned<100>;
    let u: Counter = {
        .clk = clk, .rst = rst, .step = step, .wide = wide,
        .q = q, .twice = twice, .same = same
    };
    process { await 1000000ns; }
}
";

/// The signals are found by name, as a host finds its ports.
const HOST: &str = r#"
#include "process.h"
#include <stdio.h>
#include <string.h>
extern const uint32_t sx_wave_signal_count, sx_wave_signal_ids[], sx_wave_signal_companions[];
extern const char *const sx_wave_signal_names[];
extern uint64_t sx_read_word(uint32_t signal, uint32_t word);
#define NS UINT64_C(1000000)
/* The codes of `ULogic` (std/logic.siox). */
enum { LOW = 0, HIGH = 1 };

static uint32_t entry(const char *name) {
    for (uint32_t at = 0; at < sx_wave_signal_count; ++at)
        if (!strcmp(sx_wave_signal_names[at], name)) return at;
    fprintf(stderr, "no signal %s\n", name);
    return 0;
}
static void put(const char *name, uint64_t low, uint64_t high) {
    uint64_t words[2] = {low, high}, known[8] = {0};
    uint32_t companion = sx_wave_signal_companions[entry(name)];
    sx_deposit(sx_wave_signal_ids[entry(name)], words);
    if (companion != UINT32_MAX) sx_deposit(companion, known);
}
static uint64_t get(const char *name, uint32_t word) {
    return sx_read_word(sx_wave_signal_ids[entry(name)], word);
}
static int go(uint64_t time) { return sx_sim_advance(time) && sx_sim_settle(); }

int main(void) {
    if (sx_sim_start(0) || !sx_sim_settle()) return 1;
    put("clk", LOW, 0); put("rst", HIGH, 0); put("step", 5, 0);
    put("wide", UINT64_C(0x0123456789abcdef), UINT64_C(0xfedcba987));
    /* The inputs of the present moment: nothing is due. */
    if (get("same", 0) == UINT64_C(0x0123456789abcdef)) return 2;
    if (!go(0)) return 3;
    if (get("same", 0) != UINT64_C(0x0123456789abcdef)) return 4;
    if (get("same", 1) != UINT64_C(0xfedcba987)) return 5;
    put("clk", HIGH, 0);
    if (!go(1 * NS) || get("q", 0) != 0) return 6;
    put("clk", LOW, 0); put("rst", LOW, 0);
    if (!go(2 * NS)) return 7;
    for (uint64_t edge = 1; edge <= 3; ++edge) {
        put("clk", HIGH, 0);
        if (!go((2 * edge + 1) * NS) || get("q", 0) != 5 * edge) return 8;
        if (get("twice", 0) != 10 * edge) return 9;
        /* The same value again is no edge. */
        put("clk", HIGH, 0);
        if (!go((2 * edge + 1) * NS) || get("q", 0) != 5 * edge) return 10;
        put("clk", LOW, 0);
        if (!go((2 * edge + 2) * NS)) return 11;
    }
    if (sx_runtime_now() != 8 * NS) return 12;
    return sx_sim_finish() ? 13 : 0;
}
"#;

#[test]
fn a_host_writes_inputs_and_reads_outputs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("siox_outside_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(root.join("std")).compile(
        CompileRequest::new(SourceInput::memory("counter.siox", COUNTER), Emit::Ir)
            .with_tests(true),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let mut design = compilation.design.expect("digital IR");
    design.outside = Some(siox::ir::OutsideBlock {
        name: "Counter".to_owned(),
        ports: Vec::new(),
        served: None,
    });
    let objects =
        siox::llvm::emit_link_objects(&design, &compilation.sources, &dir, false, 1).unwrap();
    let (host, binary) = (dir.join("host.c"), dir.join("host"));
    std::fs::write(&host, HOST).unwrap();
    let libfst = root.join("third_party/libfst/src");
    let link = Command::new("clang")
        .args(["-std=c11", "-D_POSIX_C_SOURCE=200809L", "-Wall", "-Werror"])
        .arg(&host)
        .args(["process.c", "wave.c"].map(|file| root.join("runtime").join(file)))
        .args(["fstapi.c", "fastlz.c", "lz4.c"].map(|file| libfst.join(file)))
        .arg("-I")
        .arg(root.join("runtime"))
        .arg("-I")
        .arg(&libfst)
        .args(&objects)
        .args(["-lz", "-lm", "-o"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let ran = Command::new(&binary).output().unwrap();
    assert_eq!(ran.status.code(), Some(0), "{ran:?}");
    let _ = std::fs::remove_dir_all(dir);
}

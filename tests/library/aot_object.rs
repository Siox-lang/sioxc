//! A `.siox` source compiled to an object file, linked against a small
//! hand-written ABI probe, and run through the exported `sx_*` ABI.
//!
//! `src/llvm/aot.rs` already links and runs objects, but from a `Design` built
//! by hand — that covers the LLVM emitter, not the pipeline that produces the
//! IR it is given. Nothing went source -> object -> link -> run, which is the
//! path an external simulator harness actually takes.

use std::process::Command;

#[cfg(feature = "llvm")]
#[test]
fn object_settle_preserves_shared_and_overwritten_foreign_effects() {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let dir = std::env::temp_dir().join(format!("siox_aot_effects_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let object = dir.join("effects.o");
    let harness = dir.join("effects.c");
    let binary = dir.join("effects");
    let source = r#"
module object_effects;
extern "C" { fn mark(value: integer) -> integer; }
struct Packet { pub a: integer, pub b: integer, pub c: integer, pub d: integer, pub e: integer }
fn spread(value: integer) -> Packet {
    return { .a = value, .b = value, .c = value, .d = value, .e = value };
}
entity Dut { clock: Bit in, enabled: Bool in, packet: Packet out, value: integer out }
impl Dut {
    packet = if enabled { spread(mark(65)) } else { { .a = 7, .b = 7, .c = 7, .d = 7, .e = 7 } };
    if clock.rising() { value = mark(70); value = mark(71); }
}
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("effects.siox"), source),
            Emit::Object { top: None },
        )
        .with_output(&object),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let design = compilation.design.unwrap();
    let clock = design
        .signals
        .iter()
        .position(|signal| signal.path.ends_with(".clock"))
        .unwrap();
    let value = design
        .signals
        .iter()
        .position(|signal| signal.path.ends_with(".value"))
        .unwrap();
    let enabled = design
        .signals
        .iter()
        .position(|signal| signal.path.ends_with(".enabled"))
        .unwrap();
    std::fs::write(&harness, format!(r#"
#include <stdint.h>
#include <stdio.h>
extern void sx_reset(void);
extern void sx_set(uint32_t id, uint64_t value);
extern uint64_t sx_read(uint32_t id);
extern void sx_settle(void);
static unsigned calls[256];
static unsigned order[2], order_count;
int64_t mark(int64_t value) {{
    ++calls[value];
    if (value == 70 || value == 71) {{ if (order_count < 2) order[order_count] = value; ++order_count; }}
    return value;
}}
int main(void) {{
    sx_reset();
    sx_settle();
    if (calls[65] != 0 || calls[70] != 0 || calls[71] != 0) return 4;
    sx_set({enabled}, 1);
    sx_settle();
    /* One call for the five leaves of the struct it returns. */
    if (calls[65] != 1) {{ fprintf(stderr, "shared call executed %u times\n", calls[65]); return 1; }}
    sx_settle(); /* Nothing changed: no process runs again. */
    if (calls[65] != 1) {{ fprintf(stderr, "stable settle called %u times\n", calls[65]); return 6; }}
    sx_set({clock}, 1);
    sx_settle();
    if (calls[70] != 1 || calls[71] != 1) {{
        fprintf(stderr, "overwritten/retained calls: %u/%u\n", calls[70], calls[71]); return 2;
    }}
    if (order_count != 2 || order[0] != 70 || order[1] != 71) return 5;
    if (sx_read({value}) != 71) return 3;
    return 0;
}}
"#)).unwrap();
    let link = Command::new("clang")
        .arg(&harness)
        .arg(&object)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&binary).output().unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Hardware simulated as processes, through the object ABI: `sx_settle` runs
/// a process when an input of it changed, each call once, in order.
#[cfg(feature = "llvm")]
#[test]
fn object_settle_runs_hardware_processes_on_their_inputs() {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let dir = std::env::temp_dir().join(format!("siox_aot_processes_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let object = dir.join("processes.o");
    let harness = dir.join("processes.c");
    let binary = dir.join("processes");
    let source = r#"
module object_processes;
extern "C" { fn mark(value: integer) -> integer; }
struct Packet { pub a: integer, pub b: integer }
fn spread(value: integer) -> Packet {
    return { .a = value, .b = value };
}
entity Dut { clock: Bit in, enabled: Bool in, packet: Packet out, value: integer out }
impl Dut {
    packet = if enabled { spread(mark(65)) } else { { .a = 7, .b = 7 } };
    if clock.rising() { value = mark(70); value = mark(71); }
}
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("processes.siox"), source),
            Emit::Object { top: None },
        )
        .with_output(&object),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let design = compilation.design.unwrap();
    let id = |name: &str| {
        (design.signals.iter())
            .position(|signal| signal.path.ends_with(name))
            .unwrap()
    };
    let (clock, value, enabled, a) = (id(".clock"), id(".value"), id(".enabled"), id(".packet.a"));
    std::fs::write(&harness, format!(r#"
#include <stdint.h>
#include <stdio.h>
extern void sx_reset(void);
extern void sx_set(uint32_t id, uint64_t value);
extern uint64_t sx_read(uint32_t id);
extern void sx_settle(void);
static unsigned calls[256];
static unsigned order[2], order_count;
int64_t mark(int64_t value) {{
    ++calls[value];
    if (value == 70 || value == 71) {{ if (order_count < 2) order[order_count] = value; ++order_count; }}
    return value;
}}
int main(void) {{
    sx_reset();
    sx_settle();
    if (calls[65] != 0 || calls[70] != 0 || calls[71] != 0) return 4;
    if (sx_read({a}) != 7) return 6;
    sx_set({enabled}, 1);
    sx_settle();
    if (calls[65] != 1 || sx_read({a}) != 65) {{
        fprintf(stderr, "enabled: %u calls, a = %llu\n", calls[65], (unsigned long long)sx_read({a}));
        return 1;
    }}
    sx_settle(); /* Nothing changed: nothing runs. */
    if (calls[65] != 1) {{ fprintf(stderr, "stable settle called %u times\n", calls[65]); return 7; }}
    sx_set({clock}, 1);
    sx_settle();
    if (calls[70] != 1 || calls[71] != 1) {{
        fprintf(stderr, "overwritten/retained calls: %u/%u\n", calls[70], calls[71]); return 2;
    }}
    if (order_count != 2 || order[0] != 70 || order[1] != 71) return 5;
    if (sx_read({value}) != 71) return 3;
    sx_set({clock}, 0);
    sx_settle(); /* A falling edge: no update. */
    if (calls[70] != 1 || calls[71] != 1) return 8;
    return 0;
}}
"#)).unwrap();
    let link = Command::new("clang")
        .arg(&harness)
        .arg(&object)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&binary).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    assert!(
        run.status.success(),
        "exit {:?}: {}",
        run.status.code(),
        String::from_utf8_lossy(&run.stderr)
    );
}

/// `sx_settle` goes on until nothing changes: through a chain of statements
/// written last first, and through a clock that a register divides. Each
/// register sees each edge once, also where its clock is a part of a signal.
#[cfg(feature = "llvm")]
#[test]
fn object_settle_follows_chains_and_derived_clocks() {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let dir = std::env::temp_dir().join(format!("siox_aot_cascade_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let object = dir.join("cascade.o");
    let harness = dir.join("cascade.c");
    let binary = dir.join("cascade");
    let source = "module cascade;\n\
        use std::bits::unsigned;\n\
        use std::logic::Logic;\n\
        entity Reg { c: Logic in, d: unsigned<8> in, q: unsigned<8> out }\n\
        impl Reg { process { if c.rising() { q = d; } } }\n\
        entity Deep { v: unsigned<2> in, d: unsigned<8> in, q: unsigned<8> out }\n\
        impl Deep { let r: Reg = { .c = v[1], .d = d, .q = q }; }\n\
        entity Dut { clock: Bit in, a: unsigned<8> in, y: unsigned<8> out, \
        fast: unsigned<8> out, slow: unsigned<8> out, ck: unsigned<3> in, \
        one: unsigned<8> out, two: unsigned<8> out }\n\
        impl Dut {\n\
        let first: Reg = { .c = ck[1], .d = a, .q = one };\n\
        let second: Deep = { .v = ck[1..0], .d = one, .q = two };\n\
        let p: unsigned<8>; let q: unsigned<8>; let half: Bit = '0';\n\
        let f: unsigned<8> = 0; let s: unsigned<8> = 0; fast = f; slow = s;\n\
        y = q + 1; q = p + 1; p = a + 1;\n\
        process { if clock.rising() { half = not half; f = f + 1; } }\n\
        process { if half.rising() { s = s + 1; } }\n\
        }\n";
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("cascade.siox"), source),
            Emit::Object { top: None },
        )
        .with_output(&object),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let design = compilation.design.unwrap();
    let id = |name: &str| {
        (design.signals.iter())
            .position(|signal| signal.path.ends_with(name))
            .unwrap()
    };
    let (clock, a, y) = (id(".clock"), id(".a"), id(".y"));
    let (fast, slow) = (id(".fast"), id(".slow"));
    let (ck, one, two) = (id("Dut.ck"), id("Dut.one"), id("Dut.two"));
    // An input starts at 'U': the harness clears its codes with its value.
    let (a_meta, ck_meta) = (id("Dut.a$meta"), id("Dut.ck$meta"));
    std::fs::write(
        &harness,
        format!(
            r#"
#include <stdint.h>
extern void sx_reset(void);
extern void sx_set(uint32_t id, uint64_t value);
extern uint64_t sx_read(uint32_t id);
extern void sx_settle(void);
int main(void) {{
    for (int again = 0; again < 2; ++again) {{
        sx_reset();
        sx_set({a}, 0); sx_set({a_meta}, 0);
        sx_set({ck}, 0); sx_set({ck_meta}, 0);
        sx_settle();
        if (sx_read({y}) != 3) return 1;
        sx_set({a}, 40);
        sx_settle();
        if (sx_read({y}) != 43) return 2;
        sx_set({ck}, 0); sx_settle();
        sx_set({ck}, 2); sx_settle();
        if (sx_read({one}) != 40 || sx_read({two}) == 40) return 5;
        sx_set({ck}, 0); sx_settle();
        sx_set({ck}, 2); sx_settle();
        if (sx_read({two}) != 40) return 6;
        for (int cycle = 0; cycle < 10; ++cycle) {{
            sx_set({clock}, 1); sx_settle(); sx_settle();
            sx_set({clock}, 0); sx_settle();
        }}
        if (sx_read({fast}) != 10) return 3;
        if (sx_read({slow}) != 5) return 4;
    }}
    return 0;
}}
"#
        ),
    )
    .unwrap();
    let link = Command::new("clang")
        .arg(&harness)
        .arg(&object)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&binary).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    assert!(run.status.success(), "exit {:?}", run.status.code());
}

/// `-D` options for clang that name the ids of `signals` of a fixture: the
/// order in which `--emit ir` prints its signals. Where the companion of a
/// vector, `$meta`, stands among them is the compiler's choice.
fn signal_ids(fixture: &str, signals: &[(&str, &str)]) -> Vec<String> {
    let printed = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([fixture, "--emit", "ir"])
        .output()
        .unwrap();
    let ir = String::from_utf8_lossy(&printed.stdout).into_owned();
    let paths: Vec<&str> = (ir.lines())
        .filter_map(|line| line.strip_prefix("signal ")?.split(" : ").next())
        .collect();
    (signals.iter())
        .map(|(name, path)| {
            let id = paths.iter().position(|found| found == path);
            format!(
                "-D{name}={}",
                id.unwrap_or_else(|| panic!("no {path} in {paths:?}"))
            )
        })
        .collect()
}

/// `CLK`, `RST`, `N` and `V` are given by `signal_ids`.
const HARNESS: &str = r#"
#include <stdint.h>
extern void     sx_reset(void);
extern void     sx_set(uint32_t id, uint64_t v);
extern uint64_t sx_read(uint32_t id);
extern void     sx_settle(void);
extern uint8_t  sx_process_commit(void);
extern uint32_t sx_process_change_count;
extern uint32_t sx_process_changes[];
extern const uint32_t sx_process_abi_version;
extern const uint32_t sx_process_count;
typedef uint8_t (*sx_process_entry)(uint32_t resume_block, const uint32_t *signals);
extern sx_process_entry const sx_process_entries[];
extern const uint32_t *const sx_process_contexts[];
extern const uint32_t sx_process_initial_blocks[];

static void tick(void) {
    sx_set(CLK, 0); sx_settle();
    sx_set(CLK, 1); sx_settle();
}

static int changed(uint32_t source) {
    for (uint32_t i = 0; i < sx_process_change_count; i++)
        if (sx_process_changes[i] == source) return 1;
    return 0;
}

int main(void) {
    if (sx_process_abi_version != 28 || sx_process_count == 0) return 5;
    if (!sx_process_entries[0]) return 6;
    sx_reset();
    sx_set(V, 7);
    uint64_t start = sx_read(N);
    if (start == 7) return 11;
    /* Every process from its start: which is the driver of N is not the ABI's. */
    for (uint32_t p = 0; p < sx_process_count; p++)
        if (sx_process_entries[p](sx_process_initial_blocks[p], sx_process_contexts[p]) != 0) return 7;
    if (sx_read(N) != start) return 8; /* staged writes are not immediately visible */
    if (sx_process_commit() != 1 || !changed(N)) return 9;
    if (sx_read(N) != 7) return 10;

    sx_reset();
    sx_set(RST, 0);              /* Logic '0' */
    sx_settle();
    if (sx_read(N) != 0) return 1;

    for (int i = 0; i < 5; i++) tick();
    if (sx_read(N) != 5) return 2;

    sx_set(RST, 1);              /* Logic '1' */
    tick();
    if (sx_read(N) != 0) return 3;

    sx_set(RST, 0);
    for (int i = 0; i < 3; i++) tick();
    if (sx_read(N) != 3) return 4;
    return 0;
}
"#;

#[test]
fn a_compiled_object_simulates_through_its_abi() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let siox = env!("CARGO_BIN_EXE_sioxc");
    let root = env!("CARGO_MANIFEST_DIR");
    let dir = std::env::temp_dir().join(format!("siox_aot_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let object = dir.join("counter.o");
    let harness = dir.join("harness.c");
    let binary = dir.join("harness");

    let build = Command::new(siox)
        .current_dir(root)
        .args(["tests/fixtures/aot_counter.siox", "-o"])
        .arg(&object)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "object build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(object.exists(), "no object produced");

    std::fs::write(&harness, HARNESS).unwrap();
    let link = Command::new("clang")
        .args(signal_ids(
            "tests/fixtures/aot_counter.siox",
            &[
                ("CLK", "Counter.clk"),
                ("RST", "Counter.rst"),
                ("N", "Counter.n"),
                ("V", "Counter.v"),
            ],
        ))
        .arg(&harness)
        .arg(&object)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "link failed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );

    // Each non-zero exit names the assertion that failed, in order.
    let run = Command::new(&binary).status().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        run.code(),
        Some(0),
        "the harness rejected the design's behaviour at check {}",
        run.code().unwrap_or(-1)
    );
}

#[test]
fn a_source_checked_index_executes_through_process_ir() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let siox = env!("CARGO_BIN_EXE_sioxc");
    let root = env!("CARGO_MANIFEST_DIR");
    let dir = std::env::temp_dir().join(format!("siox_aot_index_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let object = dir.join("checked.o");
    let harness = dir.join("harness.c");
    let binary = dir.join("harness");

    let build = Command::new(siox)
        .current_dir(root)
        .args(["tests/fixtures/aot_checked_index.siox", "-o"])
        .arg(&object)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "object build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );

    std::fs::write(
        &harness,
        r#"
#include <stdint.h>
extern void sx_reset(void);
extern void sx_set(uint32_t id, uint64_t value);
extern uint64_t sx_read(uint32_t id);
extern uint32_t sx_index_error(void);
extern int64_t sx_index_value(void);
extern uint8_t sx_process_commit(void);
typedef uint8_t (*sx_process_entry)(uint32_t resume_block, const uint32_t *signals);
extern sx_process_entry const sx_process_entries[];
extern const uint32_t *const sx_process_contexts[];
extern const uint32_t sx_process_initial_blocks[];

int main(void) {
    sx_reset();
    /* The failed index stops the process (#903). */
    if (sx_process_entries[0](sx_process_initial_blocks[0], sx_process_contexts[0]) != 2) return 1;
    if (sx_index_error() == 0 || sx_index_value() != 0) return 2;

    sx_reset();
    /* The codes of an input start at 'U'. */
    sx_set(INDEX, 8);
    sx_set(INDEX_META, 0);
    sx_set(WORD, 1);
    sx_set(WORD_META, 0);
    if (sx_process_entries[0](sx_process_initial_blocks[0], sx_process_contexts[0]) != 0) return 3;
    if (sx_index_error() != 0) return 4;
    if (sx_process_commit() != 1 || sx_read(VALUE) != 1) return 5;
    return 0;
}
"#,
    )
    .unwrap();
    let link = Command::new("clang")
        .args(signal_ids(
            "tests/fixtures/aot_checked_index.siox",
            &[
                ("INDEX", "DynamicRead.index"),
                ("INDEX_META", "DynamicRead.index$meta"),
                ("WORD", "DynamicRead.word"),
                ("WORD_META", "DynamicRead.word$meta"),
                ("VALUE", "DynamicRead.value"),
            ],
        ))
        .arg(&harness)
        .arg(&object)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "link failed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&binary).status().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(run.code(), Some(0), "native checked-index probe failed");
}

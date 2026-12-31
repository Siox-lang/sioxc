//! `siox build` produces a runnable native simulator binary (stage B5.1).
//! Only meaningful with the `llvm` feature + a clang toolchain.

use std::process::Command;

#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;

/// Decode an FST with the same upstream libfst reader that GTKWave uses. This
/// checks the complete block/hierarchy encoding, not a file signature.
fn decode_fst(fst: &std::path::Path) -> String {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let decoder = fst.with_extension("fst-dump");
    let build = Command::new("clang")
        .arg(root.join("tests/fixtures/fst_dump.c"))
        .arg(root.join("third_party/libfst/src/fstapi.c"))
        .arg(root.join("third_party/libfst/src/fastlz.c"))
        .arg(root.join("third_party/libfst/src/lz4.c"))
        .arg("-I")
        .arg(root.join("third_party/libfst/src"))
        .args(["-O2", "-lz", "-o"])
        .arg(&decoder)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "libfst test decoder failed to build:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let decoded = Command::new(&decoder).arg(fst).output().unwrap();
    assert!(
        decoded.status.success(),
        "libfst rejected {}:\n{}",
        fst.display(),
        String::from_utf8_lossy(&decoded.stderr)
    );
    let _ = std::fs::remove_file(decoder);
    let vcd = String::from_utf8(decoded.stdout).expect("libfst produced non-UTF-8 VCD");
    // The header's `$date` is the run's wall-clock time, not trace content:
    // two runs straddling a second boundary differ only there.
    match vcd.find("$date").zip(vcd.find("$end")) {
        Some((start, end)) if start < end => {
            format!("{}{}", &vcd[..start], &vcd[end + "$end".len()..])
        }
        _ => vcd,
    }
}

fn waveform_times(trace: &str) -> Vec<u64> {
    trace
        .lines()
        .filter_map(|line| line.strip_prefix('#'))
        .map(|time| time.parse().expect("malformed waveform timestamp"))
        .collect()
}

#[test]
fn native_random_services_are_reproducible_across_builds() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let directory =
        std::env::temp_dir().join(format!("siox_direct_random_runtime_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("random.siox");
    let first = directory.join("random-first");
    let second = directory.join("random-second");
    std::fs::write(
        &source,
        r#"module direct_random_runtime;
           use std::bits::unsigned;
           #[test] entity RandomRuntime {}
           impl RandomRuntime {
               seed(7);
               let first: unsigned<64> = unsigned<64>(rand());
               let second: unsigned<64> = unsigned<64>(rand());
               seed(7);
               let repeated: unsigned<64> = unsigned<64>(rand());
               assert!(first == repeated, "seed reproduces a draw");
               assert!(first != second, "random state advances");

               let bounded: unsigned<8> = randint(20, 10);
               assert!(bounded >= 10, "descending range lower bound");
               assert!(bounded <= 20, "descending range upper bound");

               seed(9);
               let full: unsigned<64> = unsigned<64>(randint(0, 18446744073709551615));
               seed(9);
               let raw: unsigned<64> = unsigned<64>(rand());
               assert!(full == raw, "full-u64 range is one raw draw");

               let unit: real = uniform();
               assert!((unit >= 0.0) and (unit < 1.0), "uniform is in 0.0..1.0");
               print!("{} {} {}", first, bounded, unit);
           }
           #[test] entity Later {}
           impl Later { print!("drawn {}", randint(1, 1000000)); }"#,
    )
    .unwrap();

    let build = |output: &std::path::Path| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
        command
            .current_dir(root)
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .arg("--test")
            .arg(&source)
            .arg("-o")
            .arg(output)
            .output()
            .unwrap()
    };
    for output in [&first, &second] {
        let result = build(output);
        assert!(
            result.status.success(),
            "random fixture failed to compile:\n{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }

    let first_run = Command::new(&first).output().unwrap();
    let second_run = Command::new(&second).output().unwrap();
    assert!(
        first_run.status.success(),
        "first random fixture failed:\n{}{}",
        String::from_utf8_lossy(&first_run.stdout),
        String::from_utf8_lossy(&first_run.stderr)
    );
    assert!(
        second_run.status.success(),
        "second random fixture failed:\n{}{}",
        String::from_utf8_lossy(&second_run.stdout),
        String::from_utf8_lossy(&second_run.stderr)
    );
    assert_eq!(second_run.stdout, first_run.stdout);
    assert_eq!(second_run.stderr, first_run.stderr);

    // A test draws the same numbers whether or not another ran before it.
    let alone = Command::new(&first).arg("Later").output().unwrap();
    assert!(alone.status.success(), "{alone:?}");
    let drawn = |output: &[u8]| {
        let text = String::from_utf8_lossy(output).into_owned();
        let line = text.lines().find(|line| line.contains("drawn "));
        line.expect("the test prints what it drew").to_string()
    };
    assert_eq!(drawn(&alone.stdout), drawn(&first_run.stdout));

    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn direct_process_runtime_links_without_generated_design_c() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory = std::env::temp_dir().join(format!(
        "siox_direct_process_runtime_{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("direct.siox");
    let output = directory.join("direct-test");
    std::fs::write(
        &source,
        r#"module direct_runtime;
           use std::bits::{signed, unsigned};
           use std::logic::Bit;
           const EXPECTED_SUM: integer = 3;
           fn doubled(value: integer) -> integer { return value * 2; }
           fn larger(a: unsigned<8>, b: unsigned<8>) -> unsigned<8> {
               if a > b { return a; }
               return b;
           }
           fn absolute(value: integer) -> integer {
               if value < 0 { return 0 - value; }
               return value;
           }
           fn low_nibble(value: unsigned<8>) -> unsigned<8> {
               return unsigned<8>(unsigned<4>(value));
           }
           struct Inner { pub byte: unsigned<8> }
           struct Packet { pub valid: Bit, pub inner: Inner }
           enum ResetState { Idle = 2, Running = 3 }
           struct ResetPair { pub state: ResetState, pub bits: unsigned<4> }
           struct Byte(unsigned<8>);
           entity Widen {
               source: unsigned<8> in,
               widened: unsigned<16> out,
               signed_source: signed<8> in,
               signed_widened: signed<16> out,
               signed_shifted: signed<8> out
           }
           impl Widen {
               widened = unsigned<16>(source);
               signed_widened = signed<16>(sext(signed_source));
               signed_shifted = signed_source >> 1;
           }
           #[test] entity DirectRuntime {}
           impl DirectRuntime {
               let value: unsigned<1> = 0;
               let clock: Bit = '0';
               let sum: integer = 0;
               let byte_sum: unsigned<8> = 0;
               let packet: Packet = { .valid = '0', .inner = { .byte = 3 } };
               let bytes: [unsigned<8>; 3] = [1, 2, 3];
               let descending: [Bit; 3..1];
               let ascending: [Bit; 0..2];
               let pattern: [Bit; 3..0] = "1010";
               let source: unsigned<8> = 200;
               let widened: unsigned<16>;
               let signed_source: signed<8> = -16;
               let real_source: real = 3.75;
               let signed_widened: signed<16>;
               let signed_shifted: signed<8>;
               let nibble: unsigned<4> = 15;
               let wide_literal: unsigned<128> =
                   340282366920938463463374607431768211455;
               let reset_state: ResetState = ResetState();
               let reset_pair: ResetPair = ResetPair::default();
               let reset_bits: unsigned<4> = unsigned<4>();
               let wrapped: Byte = Byte(201);
               let widen: Widen = {
                   .source = source,
                   .widened = widened,
                   .signed_source = signed_source,
                   .signed_widened = signed_widened,
                   .signed_shifted = signed_shifted
               };
               clock = not clock after 1ns;
               run: process {
                   await 100ps;
                   assert!(widened == 200 and signed_widened == 0 - 16,
                           "reactive hardware has settled once the test has waited");
                   source = 201;
                   await 100ps;
                   assert!(widened == 201,
                           "a foreground drive has settled after a wait");
                   value = 1;
                   value = 0 after 1ns;
                   await 2ns;
                   await clock.rising();
                   assert!(clock == '1', "edge await resumes on the requested edge");
                   await clock.falling();
                   assert!(clock == '0', "falling-edge await does not reuse a prior event");
                   await clock == '1';
                   assert!(clock == '1', "condition await rechecks after design changes");
                   // As VHDL's `wait until`: a condition that holds already
                   // waits for the clock's next rise.
                   await clock == '1';
                   assert!(clock == '1', "a condition that holds waits for its next change");
                   value = 0;
                   packet.inner.byte = 9;
                   bytes[1] = 5;
                   for i in 2..0 {
                       sum = sum + i;
                       await 1ns;
                   }
                   assert!(value == 0, "direct assertion observes process storage");
                   assert!(sum == EXPECTED_SUM,
                           "direct range loops are inclusive and resume while descending");
                   assert!(doubled(EXPECTED_SUM) == 6,
                           "constant Siox calls fold before direct LLVM lowering");
                   assert!(larger(source, 150) == 201,
                           "runtime-valued Siox calls inline into Process values");
                   assert!(absolute(0 - sum) == 3,
                           "inlined kernel-integer operations remain signed");
                   assert!(low_nibble(source) == 9,
                           "explicit vector construction is a raw resize");
                   assert!(nibble * 2 == 14,
                           "integer literals adopt an unsigned vector family");
                   assert!(signed_source == 0 - 16,
                           "signed vector equality compares at the vector width");
                   assert!(wide_literal ==
                               340282366920938463463374607431768211455,
                           "wide integer literals retain their natural width");
                   assert!(reset_state == ResetState::Idle and
                               reset_pair.state == ResetState::Idle and
                               reset_pair.bits[3] == 'U' and reset_bits[0] == 'U',
                           "type construction uses recursive retained defaults");
                   assert!(unsigned<8>(wrapped) == 201,
                           "nominal newtype construction preserves its value");
                   assert!(integer(real_source) == 4,
                           "kernel real conversion rounds to the nearest integer");
                   assert!(pattern[3] == '1' and pattern[2] == '0' and
                               pattern[1] == '1' and pattern[0] == '0',
                           "context turns a string token into a digital array literal");
                   assert!(packet.inner.byte == 9,
                           "direct lowering preserves nested aggregate layouts");
                   assert!(bytes[1] == 5,
                           "direct lowering preserves array layouts");
                   assert!(widened == 201,
                           "direct normalized widening zero-extends the source bits");
                   assert!(signed_widened == 0 - 16,
                           "direct normalized widening sign-extends kernel values");
                   assert!(signed_shifted == 0 - 8,
                           "direct std signed shifts retain computed mask widths");
                   assert!(descending::length == 3 and descending::left == 3
                           and descending::right == 1 and descending::high == 3
                           and descending::low == 1 and descending::ascending == false,
                           "direct lowering folds descending source-layout attributes");
                   assert!(ascending::length == 3 and ascending::left == 0
                           and ascending::right == 2 and ascending::high == 2
                           and ascending::low == 0 and ascending::ascending == true,
                           "direct lowering folds ascending source-layout attributes");
                   for byte in bytes {
                       byte_sum = byte_sum + byte;
                       await 1ns;
                   }
                   assert!(byte_sum == 9,
                           "array loops retain a source-order snapshot across suspension");
                   warn!(false, "direct warning remains non-fatal");
                   finish();
               }
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "direct Process IR fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    let report = String::from_utf8_lossy(&run.stdout);
    let warnings = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success()
            && report.contains("test direct_runtime::DirectRuntime ... ok")
            && report.contains("finish at ")
            && report.contains("1 warning")
            && warnings.contains("warning: direct warning remains non-fatal"),
        "direct Process IR fixture failed:\n{}{}",
        report,
        warnings
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn constrained_integer_equality_sign_extends_without_changing_packed_equality() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let directory =
        std::env::temp_dir().join(format!("siox_integer_equality_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("integer_equality.siox");
    let output = directory.join("integer-equality-test");
    std::fs::write(
        &source,
        r#"module integer_equality;
           use std::bits::signed;

           entity Divider {
               a: integer<-16..15> in,
               b: integer<-16..15> in,
               quotient: integer<-16..15> out
           }
           impl Divider { quotient = a / b; }

           #[test] entity IntegerEqualityTest {}
           impl IntegerEqualityTest {
               let a: integer<-16..15> = -8;
               let b: integer<-16..15> = 3;
               let quotient: integer<-16..15>;
               let packed: signed<16> = 0xFFF0;
               let dut: Divider = { .a = a, .b = b, .quotient = quotient };

               await 1ns;
               assert!(quotient == -2,
                       "a constrained integer compares in its mathematical domain");
               assert!(packed == 0xFFF0,
                       "a packed family still compares its selected-width bit pattern");
               assert!(packed != 65520 and packed == -16,
                       "a decimal number is the number, as in numeric_std");
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(root)
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "integer equality fixture failed to compile:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    assert!(
        run.status.success(),
        "integer equality fixture failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn direct_process_runtime_marshals_foreign_calls_without_generated_design_c() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory = std::env::temp_dir().join(format!(
        "siox_direct_process_foreign_{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("foreign.siox");
    let output = directory.join("foreign-test");
    std::fs::write(
        &source,
        r#"module direct_foreign;
           use std::bits::unsigned;
           extern "C" {
               pub fn sqrt(value: real) -> real;
               pub fn scalbln(value: real, exponent: integer) -> real;
               pub fn labs(value: integer) -> integer;
           }
           entity ForeignHardware {
               integer_result: unsigned<8> out,
               mixed_result: unsigned<8> out
           }
           impl ForeignHardware {
               let integer_value: integer;
               integer_value = labs((0 - 3) * 2 - 1);
               integer_result = unsigned<8>(integer_value);
               let mixed_value: real;
               mixed_value = scalbln(sqrt(9.0), 4);
               mixed_result = unsigned<8>(integer(mixed_value));
           }
           #[test] entity DirectForeign {}
           impl DirectForeign {
               let integer_result: unsigned<8>;
               let mixed_result: unsigned<8>;
               let hardware: ForeignHardware = {
                   .integer_result = integer_result,
                   .mixed_result = mixed_result
               };
               await 1ns;
               assert!(integer_result == 7,
                       "hardware foreign integer arguments use contextual width");
               assert!(mixed_result == 48,
                       "hardware foreign calls preserve mixed ABI classes");
               assert!(labs((0 - 3) * 2 - 1) == 7,
                       "test-process foreign integer arguments use contextual width");
               assert!(integer(scalbln(sqrt(9.0), 4)) == 48,
                       "test-process foreign calls preserve mixed ABI classes");
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "direct foreign-call fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    assert!(
        run.status.success(),
        "direct foreign-call fixture failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn direct_timed_resume_observes_reactive_quiescence() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory = std::env::temp_dir().join(format!(
        "siox_direct_timed_quiescence_{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("timed_quiescence.siox");
    let output = directory.join("timed-quiescence-test");
    std::fs::write(
        &source,
        r#"module direct_timed_quiescence;
           entity Counter { clk: Bit in, count: integer<0..10> out }
           impl Counter {
               let value: integer<0..10> = 0;
               if clk.rising() { value = value + 1; }
               count = value;
           }
           #[test] entity TimedQuiescence {}
           impl TimedQuiescence {
               let clk: Bit = '0';
               let count: integer<0..10>;
               let high: integer<1..10> = 10;
               let widened: integer = 0;
               let counter: Counter = { .clk = clk, .count = count };
               widened = high; await 0ns;
               assert!(widened == 10,
                       "positive-only constrained integers zero-extend");
               clk = not clk after 5ns;
               await 25ns;
               // As VHDL's `wait for 25 ns` where a clock edge is due: the
               // process runs in the first delta cycle of that time. The
               // clock has risen; the register it clocks is still old.
               assert!(clk == '1' and count == 2,
                       "a timed resume sees the coincident edge before its register");
               await 1ns;
               assert!(count == 3,
                       "the register of the coincident edge is read after a wait");
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "direct timed-quiescence fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&output).output().unwrap();
    assert!(
        run.status.success(),
        "direct timed-quiescence fixture failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn native_waveforms_handle_empty_selection_and_zero_elapsed_time() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory =
        std::env::temp_dir().join(format!("siox_empty_wave_contract_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    for (name, source) in [
        (
            "empty",
            r#"module empty_wave;
            #[test] entity Empty {}
            impl Empty { assert!(true, "no observable state"); }"#,
        ),
        (
            "zero_time",
            r#"module zero_time_wave;
            entity Probe { value: Bit out }
            impl Probe { value = '1'; }
            #[test] entity ZeroTime {}
            impl ZeroTime {
                let value: Bit;
                let probe: Probe = { .value = value };
                // One delta cycle, as VHDL's `wait for 0 ns`: no time passes.
                await 0fs;
                assert!(value == '1', "reactive settling at time zero");
            }"#,
        ),
    ] {
        let source_path = directory.join(format!("{name}.siox"));
        let binary = directory.join(name);
        std::fs::write(&source_path, source).unwrap();
        let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args([
                "--std",
                concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
                "--test",
            ])
            .arg(&source_path)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{name} build failed: {}{}",
            String::from_utf8_lossy(&build.stdout),
            String::from_utf8_lossy(&build.stderr)
        );

        // Neither format may truncate a prior result when nothing will run.
        let vcd = directory.join(format!("{name}.vcd"));
        let fst = directory.join(format!("{name}.fst"));
        std::fs::write(&vcd, b"preserve VCD").unwrap();
        std::fs::write(&fst, b"preserve FST").unwrap();
        let filtered = Command::new(&binary)
            .args(["missing::test", "-o"])
            .arg(&vcd)
            .arg("-o")
            .arg(&fst)
            .output()
            .unwrap();
        assert!(filtered.status.success(), "{filtered:?}");
        assert!(String::from_utf8_lossy(&filtered.stdout).contains("running 0 tests"));
        assert_eq!(std::fs::read(&vcd).unwrap(), b"preserve VCD");
        assert_eq!(std::fs::read(&fst).unwrap(), b"preserve FST");
        std::fs::remove_file(&vcd).unwrap();
        std::fs::remove_file(&fst).unwrap();
        let filtered = Command::new(&binary)
            .args(["-o"])
            .arg(&vcd)
            .arg("missing::test")
            .arg("-o")
            .arg(&fst)
            .output()
            .unwrap();
        assert!(filtered.status.success(), "{filtered:?}");
        assert!(!vcd.exists() && !fst.exists());

        if name == "empty" {
            let run = Command::new(&binary).arg("-o").arg(&vcd).output().unwrap();
            assert!(run.status.success(), "{run:?}");
            let trace = std::fs::read_to_string(&vcd).unwrap();
            assert!(trace.contains("$enddefinitions $end"));
            assert!(!trace.contains("$var"));

            // Rejection precedes file creation/truncation and test execution.
            for existing in [false, true] {
                if existing {
                    std::fs::write(&fst, b"preserve FST").unwrap();
                }
                let run = Command::new(&binary).arg("-o").arg(&fst).output().unwrap();
                assert_eq!(run.status.code(), Some(2), "{run:?}");
                let error = String::from_utf8_lossy(&run.stderr);
                assert!(error.contains("no observable signals"), "{error}");
                assert!(error.contains("use VCD"), "{error}");
                assert!(!String::from_utf8_lossy(&run.stdout).contains("running 1 test"));
                if existing {
                    assert_eq!(std::fs::read(&fst).unwrap(), b"preserve FST");
                } else {
                    assert!(!fst.exists());
                }
            }
        } else {
            let run = Command::new(&binary)
                .arg("-o")
                .arg(&vcd)
                .arg("-o")
                .arg(&fst)
                .output()
                .unwrap();
            assert!(run.status.success(), "{run:?}");
            let vcd = std::fs::read_to_string(&vcd).unwrap();
            let decoded = decode_fst(&fst);
            assert!(decoded.contains("$var wire 1"), "{decoded}");
            assert!(
                decoded.lines().any(|line| line.starts_with('1')),
                "{decoded}"
            );
            assert_eq!(waveform_times(&vcd), vec![0]);
            assert_eq!(waveform_times(&decoded), vec![0]);
        }
    }
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn native_waveforms_are_reproducible_across_builds() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory =
        std::env::temp_dir().join(format!("siox_direct_process_vcd_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("direct_wave.siox");
    let first = directory.join("first-test");
    let second = directory.join("second-test");
    let first_vcd = directory.join("first.vcd");
    let second_vcd = directory.join("second.vcd");
    let first_fst = directory.join("first.fst");
    let second_fst = directory.join("second.fst");
    std::fs::write(
        &source,
        r#"module direct_wave;
           use std::bits::unsigned;
           use std::logic::Bit;
           entity Counter { clk: Bit in, count: unsigned<4> out }
           impl Counter {
               let value: unsigned<4> = 0;
               if clk.rising() { value = value + 1; }
               count = value;
           }
           #[test] entity Wave {}
           impl Wave {
               let clk: Bit = '0';
               let count: unsigned<4>;
               let counter: Counter = { .clk = clk, .count = count };
               clk = not clk after 5ns;
               await 27ns;
               assert!(count == 3, "counter observes three rising edges");
           }"#,
    )
    .unwrap();

    let build = |output: &std::path::Path| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
        command
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .arg("--test")
            .arg(&source)
            .arg("-o")
            .arg(output)
            .output()
            .unwrap()
    };
    let first_build = build(&first);
    assert!(
        first_build.status.success(),
        "first waveform fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&first_build.stdout),
        String::from_utf8_lossy(&first_build.stderr)
    );
    let second_build = build(&second);
    assert!(
        second_build.status.success(),
        "second waveform fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&second_build.stdout),
        String::from_utf8_lossy(&second_build.stderr)
    );

    let run = |binary: &std::path::Path, vcd: &std::path::Path, fst: &std::path::Path| {
        Command::new(binary)
            .args(["-o"])
            .arg(vcd)
            .args(["-o"])
            .arg(fst)
            .output()
            .unwrap()
    };
    let first_run = run(&first, &first_vcd, &first_fst);
    assert!(
        first_run.status.success(),
        "first waveform fixture failed:\n{}{}",
        String::from_utf8_lossy(&first_run.stdout),
        String::from_utf8_lossy(&first_run.stderr)
    );
    let second_run = run(&second, &second_vcd, &second_fst);
    assert!(
        second_run.status.success(),
        "second waveform fixture failed:\n{}{}",
        String::from_utf8_lossy(&second_run.stdout),
        String::from_utf8_lossy(&second_run.stderr)
    );

    let first_trace = std::fs::read_to_string(&first_vcd).unwrap();
    let second_trace = std::fs::read_to_string(&second_vcd).unwrap();
    assert_eq!(second_trace, first_trace);
    assert_eq!(decode_fst(&second_fst), decode_fst(&first_fst));
    assert_eq!(
        waveform_times(&second_trace),
        vec![0, 5_000_000, 10_000_000, 15_000_000, 20_000_000, 25_000_000]
    );
    assert!(
        second_trace.contains("b0011"),
        "counter value missing:\n{second_trace}"
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn native_runtime_diagnostics_are_reproducible_across_builds() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory = std::env::temp_dir().join(format!(
        "siox_direct_diagnostic_parity_{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("diagnostics.siox");
    let first = directory.join("first-test");
    let second = directory.join("second-test");
    std::fs::write(
        &source,
        r#"module diagnostic_parity;
           use std::bits::unsigned;
           entity Lookup { index: integer in, value: unsigned<8> out }
           impl Lookup {
               let values: [unsigned<8>; 4..2] = [10, 20, 30];
               value = values[index];
           }
           #[test] entity Warnings {}
           impl Warnings {
               warn!(false, "first warning");
               warn!(false, "second warning");
           }
           #[test] entity Failure {}
           impl Failure {
               assert!(false, "intentional failure");
           }
           #[test] entity IndexFailure {}
           impl IndexFailure {
               let index: integer = 9;
               let value: unsigned<8>;
               let lookup: Lookup = { .index = index, .value = value };
           }"#,
    )
    .unwrap();

    for output in [&first, &second] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
        let build = command
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .arg("--test")
            .arg(&source)
            .arg("-o")
            .arg(output)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "diagnostic fixture failed to build:\n{}{}",
            String::from_utf8_lossy(&build.stdout),
            String::from_utf8_lossy(&build.stderr)
        );
    }

    for filter in [
        "diagnostic_parity::Warnings",
        "diagnostic_parity::Failure",
        "diagnostic_parity::IndexFailure",
    ] {
        let first_run = Command::new(&first).arg(filter).output().unwrap();
        let second_run = Command::new(&second).arg(filter).output().unwrap();
        assert_eq!(second_run.status.code(), first_run.status.code());
        assert_eq!(second_run.stdout, first_run.stdout);
        assert_eq!(second_run.stderr, first_run.stderr);
    }
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn direct_legacy_initializers_keep_source_order() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory =
        std::env::temp_dir().join(format!("siox_direct_legacy_order_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("legacy_order.siox");
    let output = directory.join("legacy-order-test");
    std::fs::write(
        &source,
        r#"module legacy_order;
           #[test] entity LegacyOrder {}
           impl LegacyOrder {
               let source: real;
               source = 0.0 - 2.9; await 0ns;
               let converted: integer = integer(source);
               assert!(converted == -3,
                       "a later initializer observes the earlier statement");
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "direct legacy-order fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&output).output().unwrap();
    assert!(
        run.status.success(),
        "direct legacy-order fixture failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn direct_runtime_formats_typed_process_values() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory = std::env::temp_dir().join(format!("siox_direct_format_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("format.siox");
    let output = directory.join("format-test");
    std::fs::write(
        &source,
        r#"module direct_format;
           use std::bits::{signed, unsigned};
           enum State { Idle, Run }
           struct Sample { pub value: real }
           fn make_char(value: integer) -> Char { return Char(value); }
           fn one() -> real { return 1; }
           #[test] entity DirectFormat {}
           impl DirectFormat {
               let wide: unsigned<128> = 18446744073709551616;
               let negative: signed<8> = -16;
               let measured: real = 3.5;
               let sample: Sample = { .value = 2.5 };
               let character: Char = 'é';
               let state: State = State::Run;
               print!("wide {} signed {} real {} field {} one {} char {} state {} text {} made {}",
                      wide, negative, measured, sample.value, one(), character,
                      state, "hello", make_char(66));
               warn!(false, "warning wide {}", wide);
               assert!(false, "failure signed {} state {}", negative, state);
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "direct formatting fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success(), "failing formatting fixture passed");
    assert!(
        stdout.contains(
            "wide 18446744073709551616 signed -16 real 3.5 field 2.5 one 1 char é state Run text hello made B"
        ),
        "{stdout}"
    );
    assert!(
        stderr.contains("warning: warning wide 18446744073709551616"),
        "{stderr}"
    );
    assert!(
        stdout.contains("failure signed -16 state Run\n  -->")
            && stdout.contains("format.siox:")
            && stdout.contains('^'),
        "{stdout}"
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn direct_runtime_dispatches_normalized_match_patterns() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory = std::env::temp_dir().join(format!("siox_direct_match_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("match.siox");
    let output = directory.join("match-test");
    std::fs::write(
        &source,
        r#"module direct_match;
           use std::bits::{signed, unsigned};
           enum State { Idle, Run, Done }
           struct Pair { pub left: signed<8>, pub right: unsigned<8> }
           #[test] entity DirectMatch {}
           impl DirectMatch {
               let opcode: unsigned<8> = 0xA7;
               let class: integer = 0;
               let ranged: integer = 0;
               let state: State = State::Run;
               let selected: integer = 0;
               let negative: signed<8> = -16;
               let branch: signed<8> = 0;
               let pair: Pair = Pair { .left = 0, .right = 0 };
               match opcode { x"A?" => class = 1, _ => class = 2, }
               match 0 - 3 { -5..-1 => ranged = 1, _ => ranged = 2, }
               match state {
                   State::Idle | State::Run => selected = 1,
                   State::Done => selected = 2,
               }
               await 0ns;
               branch = match class { 1 => negative, _ => 0 };
               pair = match class {
                   1 => Pair { .right = 7, .left = negative },
                   _ => Pair { .left = 0, .right = 0 },
               };
               await 0ns;
               assert!(class == 1, "masked bit pattern selects its arm");
               assert!(ranged == 1, "signed inclusive range selects its arm");
               assert!(selected == 1, "enum or-pattern selects its arm");
               assert!(branch < 0, "match expression retains signed arm semantics");
               assert!(pair.left < 0, "aggregate match retains signed field semantics");
               assert!(pair.right == 7, "aggregate match selects the complete struct");
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "direct match fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&output).output().unwrap();
    assert!(
        run.status.success(),
        "direct match fixture failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn direct_runtime_preserves_metavalue_comparison_rules() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory =
        std::env::temp_dir().join(format!("siox_direct_meta_compare_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("meta_compare.siox");
    let output = directory.join("meta-compare-test");
    std::fs::write(
        &source,
        r#"module direct_meta_compare;
           use std::bits::unsigned;
           use std::logic::Bit;

           entity Compare {
               select: unsigned<1> in,
               less: Bit out,
               different: Bit out
           }
           impl Compare {
               let unknown: unsigned<4> = "0X00";
               let weak: unsigned<4> = "0H00";
               let operand: unsigned<4>;
               operand = if select == 0 { unknown } else { weak };
               less = if operand < 8 { '1' } else { '0' };
               different = if operand != 8 { '1' } else { '0' };
           }

           #[test] entity DirectMetaCompare {}
           impl DirectMetaCompare {
               let select: unsigned<1> = 0;
               let less: Bit;
               let different: Bit;
               let compare: Compare = {
                   .select = select,
                   .less = less,
                   .different = different
               };
               for choice in 0..1 {
                   select = choice;
                   await 1ns;
                   if choice == 0 {
                       assert!(less == '0', "an unknown makes ordering false");
                       assert!(different == '1', "an unknown is definitely unequal");
                   } else {
                       assert!(less == '1', "weak H remains a definite one bit");
                       assert!(different == '1', "weak comparison uses its value plane");
                   }
               }
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "direct metavalue-comparison fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&output).output().unwrap();
    assert!(
        run.status.success(),
        "direct metavalue-comparison fixture failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn direct_process_runtime_reports_assertions_without_generated_design_c() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory =
        std::env::temp_dir().join(format!("siox_direct_process_assert_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("assert.siox");
    let output = directory.join("assert-test");
    std::fs::write(
        &source,
        r#"module direct_assert;
           #[test] entity DirectAssert {}
           impl DirectAssert {
               assert!(false, "direct assertion message");
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "direct assertion fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success(), "failing assertion passed:\n{stdout}");
    assert!(
        stdout.contains("test direct_assert::DirectAssert ... FAILED"),
        "{stdout}"
    );
    assert!(stdout.contains("direct assertion message"), "{stdout}");
    assert!(
        stdout.contains("--> ") && stdout.contains("assert.siox:") && stdout.contains('^'),
        "{stdout}"
    );
    assert!(stderr.is_empty(), "unexpected stderr:\n{stderr}");
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn direct_process_runtime_reports_unreachable_await_conditions() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory =
        std::env::temp_dir().join(format!("siox_direct_await_deadlock_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("await_deadlock.siox");
    let output = directory.join("await-deadlock-test");
    std::fs::write(
        &source,
        r#"module direct_await_deadlock;
           use std::primitive::Bool;
           #[test] entity DirectAwaitDeadlock {}
           impl DirectAwaitDeadlock {
               let ready: Bool = false;
               await ready;
               assert!(false, "unreachable after the unmet await");
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "direct await-deadlock fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success(), "unreachable await passed");
    assert!(
        stdout.contains("await condition has no future event"),
        "{stdout}"
    );
    assert!(
        !stdout.contains("unreachable after the unmet await"),
        "{stdout}"
    );
    assert!(stderr.is_empty(), "unexpected stderr:\n{stderr}");
    let _ = std::fs::remove_dir_all(directory);
}

#[cfg(unix)]
#[test]
fn native_output_path_does_not_need_to_be_utf8() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let mut filename = format!("siox_non_utf8_{}", std::process::id()).into_bytes();
    filename.push(0xff);
    let output = std::env::temp_dir().join(std::ffi::OsString::from_vec(filename));
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["--test", "tests/fixtures/counter_test.siox", "-o"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "non-UTF-8 output path failed:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    assert!(
        run.status.success(),
        "binary at non-UTF-8 path failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let _ = std::fs::remove_file(output);
}

#[test]
fn process_local_keeps_its_declared_index_range() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory =
        std::env::temp_dir().join(format!("siox_process_local_range_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("process_local_range.siox");
    let output = directory.join("process-local-range-test");
    std::fs::write(
        &source,
        r#"module process_local_range;
           use std::logic::Bit;
           entity Probe { clk: Bit in, observed: Bit out }
           impl Probe { observed = clk; }
           #[test] entity ProcessLocalRange {}
           impl ProcessLocalRange {
               stimulus: process {
                   let value: unsigned<15..8> = 0;
                   value[11..8] = "1111";
                   assert!(value == 15,
                           "a process local preserves its declared labels");
               }
           }
           #[test] entity ClockAfterStimulus {}
           impl ClockAfterStimulus {
               let clk: Bit = '0';
               let observed: Bit;
               let probe: Probe = { .clk = clk, .observed = observed };
               stimulus: process {
                   await 1500ps;
                   assert!(observed == '1',
                           "a later-declared clock starts concurrently at time zero");
               }
               clk = not clk after 1ns;
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "process-local range fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    assert!(
        run.status.success(),
        "process-local range fixture failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn native_struct_paths_remain_distinct() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let stem = format!("siox_native_names_{}", std::process::id());
    let directory = std::env::temp_dir().join(&stem);
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("names.siox");
    let output = directory.join("names-test");
    std::fs::write(
        &source,
        r#"module native_names;
           struct Left { pub c: unsigned<8> }
           struct Right { pub b_c: unsigned<8> }
           #[test] entity FlattenedNames {}
           impl FlattenedNames {
               let a_b: Left = { .c = 11 };
               let a: Right = { .b_c = 22 };
               assert!(a_b.c == 11 and a.b_c == 22,
                       "flattened paths stay distinct");
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "native name fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    let report =
        String::from_utf8_lossy(&run.stdout).to_string() + &String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success(),
        "struct-path fixture failed:\n{report}"
    );
    assert!(
        report.contains("native_names::FlattenedNames ... ok"),
        "flattened-name test did not pass independently:\n{report}"
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn native_calls_constants_and_aliases_keep_equal_leaves_module_specific() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory =
        std::env::temp_dir().join(format!("siox_function_identity_{}", std::process::id()));
    std::fs::create_dir_all(directory.join("a")).unwrap();
    std::fs::create_dir_all(directory.join("b")).unwrap();
    std::fs::write(
        directory.join("a/math.siox"),
        "module a::math; pub type Scalar = integer; pub const load_a: integer = 1; \
         pub const VALUE: integer = 11; \
         pub fn select() -> integer { return VALUE; } \
         pub fn typed(value: Scalar) -> Scalar { return value; }",
    )
    .unwrap();
    std::fs::write(
        directory.join("b/math.siox"),
        "module b::math; pub type Scalar = real; pub const load_b: integer = 2; \
         pub const VALUE: integer = 22; \
         pub fn select() -> integer { return VALUE; } \
         pub fn typed(value: Scalar) -> Scalar { return value; }",
    )
    .unwrap();
    let source = directory.join("identity.siox");
    let output = directory.join("identity-test");
    std::fs::write(
        &source,
        r#"module identity;
           use a::math::load_a;
           use b::math::load_b;
           #[test] entity FunctionIdentity {}
           impl FunctionIdentity {
               let left: integer = a::math::select();
               let right: integer = b::math::select();
               let signed_value: a::math::Scalar = a::math::typed(-7);
               let real_value: b::math::Scalar = b::math::typed(3.5);
               assert!(left == 11 and right == 22 and
                       a::math::VALUE == 11 and b::math::VALUE == 22 and
                       load_a == 1 and load_b == 2 and
                       signed_value == -7 and real_value > 3.0,
                       "qualified calls, constants and aliases keep module identity");
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "namespaced function fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    assert!(
        run.status.success(),
        "namespaced function fixture failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn native_equal_enum_leaves_keep_values_and_symbols_module_specific() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory = std::env::temp_dir().join(format!("siox_enum_identity_{}", std::process::id()));
    std::fs::create_dir_all(directory.join("a")).unwrap();
    std::fs::create_dir_all(directory.join("b")).unwrap();
    std::fs::write(
        directory.join("a/state.siox"),
        "module a::state; pub const load_a: integer = 1; \
         pub enum Base { Idle = 3, Run = 7, Common = 11 } pub enum State(Base); \
         pub const CURRENT: State = State::Run;",
    )
    .unwrap();
    std::fs::write(
        directory.join("b/state.siox"),
        "module b::state; pub const load_b: integer = 2; \
         pub enum Base { Low = 1, High = 9, Common = 13 } pub enum State(Base); \
         pub const CURRENT: State = State::High;",
    )
    .unwrap();
    let source = directory.join("identity.siox");
    let output = directory.join("identity-test");
    std::fs::write(
        &source,
        r#"module identity;
           use a::state::load_a;
           use b::state::load_b;
           use Left = a::state::State;
           use Right = b::state::State;
           macro common_left() { Left::Common }
           macro common_right() { Right::Common }
           enum Bool { Off = 4, On = 5 }
           struct LeftBox { pub state: a::state::State }
           struct RightBox { pub state: b::state::State }
           #[test] entity EnumIdentity {}
           impl EnumIdentity {
               let left: a::state::State = a::state::State::Run;
               let right: b::state::State = b::state::State::High;
               let default_left: a::state::State;
               let default_right: b::state::State;
               let left_box: LeftBox;
               let right_box: RightBox;
               let local_bool: Bool;
               let common_left: Left = common_left!();
               let common_right: Right = common_right!();
               assert!(integer(common_left) == 11 and integer(common_right) == 13,
                       "renamed inherited variants keep their source discriminants");
               process {
                   let left: Left = common_left!();
                   let right: Right = common_right!();
                   assert!(integer(left) == 11 and integer(right) == 13,
                           "process enum values keep the selected module owner");
               }
               assert!(left == a::state::State::Run and
                       right == b::state::State::High and
                       default_left == a::state::State::Idle and
                       default_right == b::state::State::Low and
                       a::state::CURRENT == a::state::State::Run and
                       b::state::CURRENT == b::state::State::High and
                       a::state::State() == a::state::State::Idle and
                       b::state::State() == b::state::State::Low and
                       load_a == 1 and load_b == 2,
                       "qualified enums keep module identity");
               assert!(left_box.state == a::state::State::Idle and
                       right_box.state == b::state::State::Low,
                       "qualified enum fields keep structural defaults");
               assert!(local_bool == Bool::Off,
                       "a user Bool remains distinct from std Bool");
               print!("states {} {} {} {} {}", left, right,
                      a::state::State::Run, b::state::State::High, local_bool);
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "namespaced enum fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    let report =
        String::from_utf8_lossy(&run.stdout).to_string() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "namespaced enums failed:\n{report}");
    assert!(report.contains("states Run High Run High Off"), "{report}");
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn native_equal_struct_leaves_keep_fields_methods_and_defaults_module_specific() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory =
        std::env::temp_dir().join(format!("siox_struct_identity_{}", std::process::id()));
    std::fs::create_dir_all(directory.join("a")).unwrap();
    std::fs::create_dir_all(directory.join("b")).unwrap();
    std::fs::write(
        directory.join("a/record.siox"),
        "module a::record; pub const load_a: integer = 1; \
         pub struct Pair { pub left: unsigned<8> } \
         pub trait Meter { fn measure() -> integer { return 31; } } \
         impl Meter for Pair {} \
         impl Pair { \
             pub fn score() -> integer { return integer(self.left) + 10; } \
             pub static fn tag() -> integer { return 11; } \
         } \
         pub const CURRENT: Pair = { .left = 4 };",
    )
    .unwrap();
    std::fs::write(
        directory.join("b/record.siox"),
        "module b::record; pub const load_b: integer = 2; \
         pub struct Pair { pub right: unsigned<16> } \
         pub trait Meter { fn measure() -> real { return 2.5; } } \
         impl Meter for Pair {} \
         impl Pair { \
             pub fn score() -> integer { return integer(self.right) + 20; } \
             pub static fn tag() -> integer { return 22; } \
         } \
         pub const CURRENT: Pair = { .right = 5 };",
    )
    .unwrap();
    let source = directory.join("identity.siox");
    let output = directory.join("identity-test");
    std::fs::write(
        &source,
        r#"module identity;
           use a::record::load_a;
           use b::record::load_b;
           struct unsigned { pub marker: integer }
           entity Measures {
               left: a::record::Pair in, right: b::record::Pair in,
               left_score: integer out, right_score: real out
           }
           impl Measures {
               left_score = left.measure();
               right_score = right.measure();
           }
           #[test] entity StructIdentity {}
           impl StructIdentity {
               let left: a::record::Pair = { .left = 3 };
               let right: b::record::Pair = { .right = 7 };
               let default_left: a::record::Pair;
               let default_right: b::record::Pair;
               let constructed_left: a::record::Pair = a::record::Pair::default();
               let constructed_right: b::record::Pair = b::record::Pair::default();
               let named_like_std: unsigned = { .marker = 9 };
               let measures: Measures = { .left = left, .right = right };
               process {
                   assert!(left.measure() == 31 and right.measure() == 2.5,
                           "public trait defaults keep module-specific signatures");
                   await 1ns;
                   assert!(measures.left_score == 31 and measures.right_score == 2.5,
                           "hardware trait defaults keep module-specific signatures");
               }
               assert!(left.left == 3 and right.right == 7 and
                       left.score() == 13 and right.score() == 27 and
                       a::record::Pair::tag() == 11 and
                       b::record::Pair::tag() == 22 and
                       default_left.left[7] == 'U' and default_right.right[15] == 'U' and
                       constructed_left.left[7] == 'U' and
                       constructed_right.right[15] == 'U' and
                       a::record::CURRENT.left == 4 and
                       b::record::CURRENT.right == 5 and
                       named_like_std.marker == 9 and
                       load_a == 1 and load_b == 2,
                       "qualified structs keep module identity");
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "namespaced struct fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    let report =
        String::from_utf8_lossy(&run.stdout).to_string() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "namespaced structs failed:\n{report}");
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn native_equal_test_entity_leaves_keep_distinct_roots_and_symbols() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let directory = std::env::temp_dir().join(format!("siox_root_identity_{}", std::process::id()));
    std::fs::create_dir_all(directory.join("a")).unwrap();
    std::fs::create_dir_all(directory.join("b")).unwrap();
    std::fs::write(
        directory.join("a/root.siox"),
        "module a::root; pub const load_a: integer = 1; \
         entity Worker { y: integer out } impl Worker { y = 11; } \
         #[test] pub entity Same {} \
         impl Same { let dut: Worker = {}; await 1ns; \
                     assert!(dut.y == 11, \"module a root\"); }",
    )
    .unwrap();
    std::fs::write(
        directory.join("b/root.siox"),
        "module b::root; pub const load_b: integer = 2; \
         entity Worker { y: integer out } impl Worker { y = 22; } \
         #[test] pub entity Same {} \
         impl Same { let dut: Worker = {}; await 1ns; \
                     assert!(dut.y == 22, \"module b root\"); }",
    )
    .unwrap();
    let source = directory.join("identity.siox");
    let output = directory.join("identity-test");
    let vcd = directory.join("identity.vcd");
    std::fs::write(
        &source,
        "module identity; use a::root::load_a; use b::root::load_b;",
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "namespaced root fixture failed to build:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output)
        .args(["-o", vcd.to_str().unwrap()])
        .output()
        .unwrap();
    let report =
        String::from_utf8_lossy(&run.stdout).to_string() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "namespaced roots failed:\n{report}");
    assert!(report.contains("test a::root::Same ... ok"), "{report}");
    assert!(report.contains("test b::root::Same ... ok"), "{report}");
    let trace = std::fs::read_to_string(&vcd).unwrap();
    assert!(
        trace.contains("$scope module a::root::Same $end"),
        "{trace}"
    );
    assert!(
        trace.contains("$scope module b::root::Same $end"),
        "{trace}"
    );

    let filtered = Command::new(&output).arg("b::root::Same").output().unwrap();
    let filtered_report = String::from_utf8_lossy(&filtered.stdout).to_string()
        + &String::from_utf8_lossy(&filtered.stderr);
    assert!(
        filtered.status.success(),
        "filtered root failed:\n{filtered_report}"
    );
    assert!(
        filtered_report.contains("running 1 test"),
        "{filtered_report}"
    );
    assert!(
        filtered_report.contains("test b::root::Same ... ok")
            && !filtered_report.contains("test a::root::Same ... ok"),
        "{filtered_report}"
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn test_no_run_builds_a_runnable_binary() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let siox = env!("CARGO_BIN_EXE_sioxc");
    let out = std::env::temp_dir().join(format!("siox_counter_{}", std::process::id()));
    let vcd = out.with_extension("vcd");
    let fst = out.with_extension("fst");

    // Build from the repo root so `./std` resolves. The counter fixture lives
    // in-tree (the runnable `.siox` corpus moved to the siox-tests repo, but a
    // self-contained fixture keeps this integration test independent).
    let root = env!("CARGO_MANIFEST_DIR");
    let fixture = "tests/fixtures/counter_test.siox";
    let status = Command::new(siox)
        .current_dir(root)
        .args(["--test", fixture, "-o", out.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(status.success(), "sioxc --test failed");
    assert!(out.exists(), "no binary produced");

    // The binary runs the testbench and exits 0 on PASS.
    let run = Command::new(&out)
        .arg("-o")
        .arg(&vcd)
        .arg("-o")
        .arg(&fst)
        .status()
        .unwrap();
    assert!(run.success(), "native simulator returned {:?}", run.code());
    let trace = std::fs::read_to_string(&vcd).expect("native executable did not write VCD");
    assert!(trace.contains("$timescale 1fs $end"));
    assert!(trace.contains("$scope module CounterTest $end"));
    assert!(trace.contains("$scope module dut $end"));
    let signal_id = |name: &str| {
        trace
            .lines()
            .find(|line| line.starts_with("$var ") && line.split_whitespace().nth(4) == Some(name))
            .and_then(|line| line.split_whitespace().nth(3))
            .expect("signal missing from VCD declarations")
    };
    let clk_id = signal_id("clk");
    let count_id = signal_id("count");
    assert!(trace.contains("#0\n$dumpvars"));
    assert!(trace.contains(&format!("#5000000\n1{clk_id}")));
    assert!(trace.contains(&format!("#105000000\n1{clk_id}\nb00001010 {count_id}")));
    assert_eq!(
        trace.matches("#10000000\n").count(),
        1,
        "same-time changes must share one timestamp"
    );
    let fst_trace = decode_fst(&fst);
    assert!(fst_trace.contains("$scope module CounterTest $end"));
    assert!(fst_trace.contains("$scope module dut $end"));
    assert!(fst_trace.contains("b00001010"));
    assert_eq!(
        waveform_times(&fst_trace),
        waveform_times(&trace),
        "FST and VCD must sample the same scheduler-side change points"
    );

    let fst_equals = out.with_extension("equals.fst");
    let equals = Command::new(&out)
        .arg("examples::counter_test::CounterTest")
        .arg(format!("--output={}", fst_equals.display()))
        .output()
        .unwrap();
    assert!(
        equals.status.success(),
        "--output=<path> or filtering failed:\n{}{}",
        String::from_utf8_lossy(&equals.stdout),
        String::from_utf8_lossy(&equals.stderr)
    );
    assert!(decode_fst(&fst_equals).contains("#105000000"));

    let missing = Command::new(&out).arg("-o").output().unwrap();
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("-o requires a path"));

    // One run writes both formats; the path's extension decides which is
    // which, so there is no flag to get the wrong way round. A `.vcd` suffix
    // selects VCD and anything else selects FST, which makes FST the default
    // without naming it.
    let both_vcd = out.with_extension("both.vcd");
    let both_fst = out.with_extension("both.fst");
    let both = Command::new(&out)
        .arg("-o")
        .arg(&both_vcd)
        .arg("-o")
        .arg(&both_fst)
        .output()
        .unwrap();
    assert!(
        both.status.success(),
        "writing both waveforms in one run failed:\n{}{}",
        String::from_utf8_lossy(&both.stdout),
        String::from_utf8_lossy(&both.stderr)
    );
    assert!(
        std::fs::read_to_string(&both_vcd)
            .expect("a .vcd path did not produce VCD")
            .starts_with("$version"),
        "a `.vcd` path must hold VCD text"
    );
    assert!(
        decode_fst(&both_fst).contains("#105000000"),
        "a non-.vcd path must hold FST"
    );

    // No extension at all still writes FST rather than failing.
    let bare = out.with_extension("bare");
    let plain = Command::new(&out).arg("-o").arg(&bare).output().unwrap();
    assert!(plain.status.success(), "a bare -o path failed");
    assert!(
        decode_fst(&bare).contains("#105000000"),
        "an extension-less path defaults to FST"
    );
    let _ = std::fs::remove_file(&both_vcd);
    let _ = std::fs::remove_file(&both_fst);
    let _ = std::fs::remove_file(&bare);
    let _ = std::fs::remove_file(&out);
    let _ = std::fs::remove_file(&vcd);
    let _ = std::fs::remove_file(&fst);
    let _ = std::fs::remove_file(&fst_equals);
}

#[test]
fn native_testbench_exchanges_more_than_two_words() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let root = env!("CARGO_MANIFEST_DIR");
    let stem = format!("siox_wide_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let out = std::env::temp_dir().join(&stem);
    std::fs::write(
        &source,
        "module wide_test;
         use std::bits::unsigned;
         #[test] entity WideTest {}
         impl WideTest {
             let value: unsigned<192>;
             value = 1020847100762815390427017310442723737601; await 0ns;
             assert!(value == 1020847100762815390427017310442723737601,
                     \"all three words survive\");
         }",
    )
    .unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(root)
        .args([
            "--test",
            source.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success(), "wide native build failed");
    let run = Command::new(&out).status().unwrap();
    assert!(run.success(), "wide native test returned {:?}", run.code());
    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_file(out);
}

#[test]
fn native_delayed_assignments_use_default_inertial_waveforms() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let directory =
        std::env::temp_dir().join(format!("siox_inertial_waveform_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("inertial.siox");
    let output = directory.join("inertial-test");
    std::fs::write(
        &source,
        r#"module inertial_waveform;
           use std::bits::unsigned;
           #[test] entity InertialWaveform {}
           impl InertialWaveform {
               let rejected: Bit = '0';
               let retained: unsigned<2> = 0;
               let overlap: unsigned<2> = 0;
               run: process {
                   // Each later differing value rejects the pending pulse in
                   // the preceding default-inertial delay window.
                   rejected = '1' after 5ns;
                   rejected = '0' after 10ns;
                   rejected = '1' after 15ns;

                   // Composite waveforms are edited per scalar element. Bit 0
                   // differs and is rejected until 15ns; bit 1 has an equal
                   // suffix and must still transition at 10ns.
                   retained = 1 after 5ns;
                   retained = 2 after 10ns;
                   retained = 3 after 15ns;

                   // A whole-object assignment and a later element assignment
                   // address the same physical scalar waveform.
                   overlap = 1 after 5ns;
                   overlap[0] = '0' after 10ns;

                   await 6ns;
                   assert!(rejected == '0', "the short pulse was rejected");
                   assert!(retained == 0, "the retained transition is still pending");
                   assert!(overlap == 0, "an overlapping element write rejected the whole write");
                   await 5ns;
                   assert!(rejected == '0', "a differing pending transaction was removed");
                   assert!(retained == 2, "the scalar equal-valued suffix was preserved");
                   await 4ns;
                   assert!(rejected == '1', "the replacement transaction was applied");
                   assert!(retained == 3, "all replacement scalar lanes were applied");
               }
           }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(root)
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "inertial fixture failed to compile:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&output).output().unwrap();
    assert!(
        run.status.success(),
        "inertial fixture failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("test result: ok. 1 passed"), "{stdout}");

    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn native_range_checks_each_clock_settle() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let root = env!("CARGO_MANIFEST_DIR");
    let stem = format!("siox_transient_range_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let out = std::env::temp_dir().join(&stem);
    std::fs::write(
        &source,
        "module transient_range;
         entity PulseRange {
             clk: Bit in,
             bad: integer<0..3> in,
             n: integer<0..1> out
         }
         impl PulseRange {
             let value: integer<0..1> = 0;
             update: process {
                 if clk.rising() { value = bad; }
                 if clk.falling() { value = 0; }
             }
             n = value;
         }
         #[test] entity RangeTest {}
         impl RangeTest {
             let clk: Bit = '0';
             let bad: integer<0..3> = 2;
             let n: integer<0..1>;
             let dut: PulseRange = { .clk = clk, .bad = bad, .n = n };
             clk = not clk after 1ns;
             await 2ns;
         }",
    )
    .unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(root)
        .args([
            "--test",
            source.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success(), "range fixture failed to compile");
    let run = Command::new(&out).output().unwrap();
    assert!(
        !run.status.success(),
        "a transient out-of-range clock state was silently missed"
    );
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(output.contains("left its range 0..1"), "{output}");
    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_file(out);
}

#[test]
fn native_range_checks_external_stimulus_before_truncation() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let root = env!("CARGO_MANIFEST_DIR");
    let stem = format!("siox_input_range_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let out = std::env::temp_dir().join(&stem);
    std::fs::write(
        &source,
        "module input_range;
         entity InputRange {
             x: integer<0..1> in,
             y: integer<0..1> out
         }
         impl InputRange { y = x; }
         #[test] entity RangeTest {}
         impl RangeTest {
             let wide: integer<0..3> = 2;
             let x: integer<0..1>;
             let y: integer<0..1>;
             let dut: InputRange = { .x = x, .y = y };
             x = wide;
             await 1ns;
         }",
    )
    .unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(root)
        .args([
            "--test",
            source.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success(), "input range fixture failed to compile");
    let run = Command::new(&out).output().unwrap();
    assert!(
        !run.status.success(),
        "an external out-of-range value was truncated before validation"
    );
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(output.contains("left its range 0..1"), "{output}");
    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_file(out);
}

#[test]
fn native_vcd_preserves_logic_metavalues_and_enum_symbols() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let root = env!("CARGO_MANIFEST_DIR");
    let stem = format!("siox_vcd_values_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let first = std::env::temp_dir().join(format!("{stem}_first"));
    let second = std::env::temp_dir().join(format!("{stem}_second"));
    let first_vcd = first.with_extension("vcd");
    let first_fst = first.with_extension("fst");
    let second_vcd = second.with_extension("vcd");
    let second_fst = second.with_extension("fst");
    std::fs::write(
        &source,
        "module vcd_values;
         use std::logic::Logic;
         use std::bits::unsigned;
         enum State { Idle, Run }
         entity Values {
             scalar: Logic out,
             index: integer in,
             selected: Logic out,
             bus: unsigned<4> out,
             state: State out,
             wide: unsigned<192> out,
             real_value: real out
         }
         impl Values {
             scalar = 'Z';
             bus = \"1X0Z\";
             selected = bus[index];
             state = State::Run;
             wide = 6277101735386680763835789423207666416102355444464034512895;
             real_value = 2.5;
         }
         #[test] entity WaveTest {}
         impl WaveTest {
             let scalar: Logic;
             let index: integer = 2;
             let bus: unsigned<4>;
             let state: State;
             let wide: unsigned<192>;
             let real_value: real;
             let dut: Values = {
                 .scalar = scalar,
                 .index = index,
                 .bus = bus,
                 .state = state,
                 .wide = wide,
                 .real_value = real_value,
             };
             process {
                 await 1ns;
                 assert!(scalar == 'Z', \"scalar setup\");
                 assert!(dut.selected == 'X', \"selected scalar X\");
                 index = 0; await 1ns;
                 assert!(dut.selected == 'Z', \"selected scalar Z\");
                 index = 3; await 1ns;
                 assert!(dut.selected == '1', \"selected scalar high\");
                 index = 1; await 1ns;
                 assert!(dut.selected == '0', \"selected scalar low\");
             }
         }",
    )
    .unwrap();
    let build = |output: &std::path::Path| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
        command
            .current_dir(root)
            .arg("--test")
            .arg(&source)
            .arg("-o")
            .arg(output)
            .output()
            .unwrap()
    };
    for output in [&first, &second] {
        let result = build(output);
        assert!(
            result.status.success(),
            "waveform value fixture failed to compile:\n{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let run = |binary: &std::path::Path, vcd: &std::path::Path, fst: &std::path::Path| {
        Command::new(binary)
            .arg("-o")
            .arg(vcd)
            .arg("-o")
            .arg(fst)
            .output()
            .unwrap()
    };
    for (binary, vcd, fst) in [
        (&first, &first_vcd, &first_fst),
        (&second, &second_vcd, &second_fst),
    ] {
        let result = run(binary, vcd, fst);
        assert!(
            result.status.success(),
            "waveform value fixture failed to run:\n{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let first_trace = std::fs::read_to_string(&first_vcd).unwrap();
    let trace = std::fs::read_to_string(&second_vcd).unwrap();
    assert_eq!(trace, first_trace);
    assert!(
        trace.contains("zv"),
        "Logic 'Z' was not emitted as z:\n{trace}"
    );
    assert!(
        trace.contains("b1x0z "),
        "Logic vector metavalues were not preserved:\n{trace}"
    );
    assert!(
        trace.contains("sRun "),
        "enum symbol was not preserved:\n{trace}"
    );
    let wide_bits = format!("b{} ", "1".repeat(192));
    assert!(
        trace.contains(&wide_bits),
        "wide VCD value was truncated:\n{trace}"
    );
    assert!(trace.contains("r2.5 "), "real VCD value was lost:\n{trace}");
    let fst_trace = decode_fst(&second_fst);
    assert_eq!(fst_trace, decode_fst(&first_fst));
    assert!(fst_trace.contains('z'), "FST lost Logic 'Z':\n{fst_trace}");
    assert!(
        fst_trace.contains("b1x0z "),
        "FST lost vector metavalues:\n{fst_trace}"
    );
    assert!(
        fst_trace.contains("sRun "),
        "FST lost the symbolic enum value:\n{fst_trace}"
    );
    assert!(
        fst_trace.contains(&wide_bits),
        "FST truncated a multiword value:\n{fst_trace}"
    );
    assert!(
        fst_trace.contains("r2.5 "),
        "FST lost a real value:\n{fst_trace}"
    );
    assert_eq!(waveform_times(&fst_trace), waveform_times(&trace));
    // Find this specific scalar rather than accepting an unrelated x/z in
    // the trace. libfst uses different identifiers from our VCD writer.
    for trace in [&trace, &fst_trace] {
        let declarations = trace
            .lines()
            .filter_map(|line| {
                let fields = line.split_whitespace().collect::<Vec<_>>();
                (fields.first() == Some(&"$var") && fields.get(4) == Some(&"selected"))
                    .then_some(fields)
            })
            .collect::<Vec<_>>();
        assert_eq!(declarations.len(), 1, "{trace}");
        let fields = &declarations[0];
        assert_eq!(fields[2], "1", "selected Logic is one waveform bit");
        let mut time = 0u64;
        let mut changes = Vec::new();
        for line in trace.lines() {
            if let Some(timestamp) = line.strip_prefix('#') {
                time = timestamp.parse().unwrap();
            } else if let Some(value) = line.strip_suffix(fields[3]) {
                if value.len() == 1 && "01xz".contains(value) {
                    changes.push((time, value));
                }
            }
        }
        assert_eq!(
            changes,
            [
                (0, "x"),
                (1_000_000, "z"),
                (2_000_000, "1"),
                (3_000_000, "0")
            ],
            "{trace}"
        );
    }
    let _ = std::fs::remove_file(source);
    for path in [first, second, first_vcd, first_fst, second_vcd, second_fst] {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn native_fst_keeps_multiple_tests_on_one_monotonic_timeline() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let root = env!("CARGO_MANIFEST_DIR");
    let stem = format!("siox_fst_multitest_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let first = std::env::temp_dir().join(format!("{stem}_first"));
    let second = std::env::temp_dir().join(format!("{stem}_second"));
    let first_vcd = first.with_extension("vcd");
    let first_fst = first.with_extension("fst");
    let second_vcd = second.with_extension("vcd");
    let second_fst = second.with_extension("fst");
    std::fs::write(
        &source,
        "module fst_multitest;
         entity Echo { x: Bit in, y: Bit out }
         impl Echo { y = x; }
         #[test] entity First {}
         impl First {
             let x: Bit = '0';
             let y: Bit;
             let dut: Echo = { .x = x, .y = y };
             x = '1';
             await 2fs;
         }
         #[test] entity Second {}
         impl Second {
             let x: Bit = '0';
             let y: Bit;
             let dut: Echo = { .x = x, .y = y };
             x = '1';
             await 3fs;
         }",
    )
    .unwrap();

    for output in [&first, &second] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
        let build = command
            .current_dir(root)
            .arg("--test")
            .arg(&source)
            .arg("-o")
            .arg(output)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "multi-test FST fixture failed to build:\n{}{}",
            String::from_utf8_lossy(&build.stdout),
            String::from_utf8_lossy(&build.stderr)
        );
    }
    for (binary, vcd, fst) in [
        (&first, &first_vcd, &first_fst),
        (&second, &second_vcd, &second_fst),
    ] {
        let run = Command::new(binary)
            .arg("-o")
            .arg(vcd)
            .arg("-o")
            .arg(fst)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "multi-test FST fixture failed:\n{}{}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
    }

    let first_vcd_trace = std::fs::read_to_string(&first_vcd).unwrap();
    let vcd_trace = std::fs::read_to_string(&second_vcd).unwrap();
    assert_eq!(vcd_trace, first_vcd_trace);
    let fst_trace = decode_fst(&second_fst);
    assert_eq!(fst_trace, decode_fst(&first_fst));
    let times = waveform_times(&fst_trace);
    assert_eq!(times, waveform_times(&vcd_trace));
    assert_eq!(times.first(), Some(&0));
    assert!(
        times.windows(2).all(|window| window[0] < window[1]),
        "multi-test FST timeline was not strictly monotonic: {times:?}"
    );
    assert!(fst_trace.contains("$scope module First $end"));
    assert!(fst_trace.contains("$scope module Second $end"));

    let _ = std::fs::remove_file(source);
    for path in [first, second, first_vcd, first_fst, second_vcd, second_fst] {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn nominal_time_and_real_frequency_run_natively() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let root = env!("CARGO_MANIFEST_DIR");
    let stem = format!("siox_units_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let out = std::env::temp_dir().join(&stem);
    let vcd = out.with_extension("vcd");
    std::fs::write(
        &source,
        "module units;
         entity Units { t: time out, f: frequency out }
         impl Units { t = 2ns; f = 2.5MHz; }
         #[test] entity UnitTest {}
         impl UnitTest {
             let t: time;
             let f: frequency;
             let dut: Units = { .t = t, .f = f, };
             await 1ns;
             assert!(t == 2ns, \"integer-backed time\");
             assert!(f == 2.5MHz, \"real-backed frequency\");
         }",
    )
    .unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(root)
        .args([
            "--test",
            source.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success(), "time/frequency fixture failed to compile");
    let run = Command::new(&out)
        .args(["-o", vcd.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(run.success(), "time/frequency fixture failed to run");
    let trace = std::fs::read_to_string(&vcd).unwrap();
    assert!(
        trace.lines().any(|line| line.starts_with("$var real 64")),
        "frequency did not retain real representation:\n{trace}"
    );
    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_file(out);
    let _ = std::fs::remove_file(vcd);
}

#[test]
fn extreme_layouts_fail_cleanly_instead_of_panicking() {
    let root = env!("CARGO_MANIFEST_DIR");
    let stem = format!("siox_extreme_layout_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let object = std::env::temp_dir().join(format!("{stem}.o"));

    std::fs::write(
        &source,
        "module extreme_range;
         entity E {
             y: [Logic; -9223372036854775807..9223372036854775807] out,
         }
         impl E {}",
    )
    .unwrap();
    let range = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(root)
        .args([source.to_str().unwrap(), "--emit", "ir"])
        .output()
        .unwrap();
    let range_stderr = String::from_utf8_lossy(&range.stderr);
    assert!(!range.status.success(), "impossible range was accepted");
    assert!(range_stderr.contains("range contains"), "{range_stderr}");
    assert!(!range_stderr.contains("panicked"), "{range_stderr}");

    std::fs::write(
        &source,
        "module extreme_width;
         entity E { y: unsigned<4294967295> out, }
         impl E { y = 0; }",
    )
    .unwrap();
    let width = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(root)
        .args([
            source.to_str().unwrap(),
            "--emit",
            "object",
            "-o",
            object.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let width_stderr = String::from_utf8_lossy(&width.stderr);
    assert!(
        !width.status.success(),
        "unsupported LLVM width was accepted"
    );
    assert!(
        width_stderr.contains("LLVM backend supports integer values"),
        "{width_stderr}"
    );
    assert!(!width_stderr.contains("panicked"), "{width_stderr}");

    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_file(object);
}

#[test]
fn overflowing_native_duration_is_a_build_error() {
    let root = env!("CARGO_MANIFEST_DIR");
    let stem = format!("siox_duration_overflow_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let output = std::env::temp_dir().join(&stem);
    std::fs::write(
        &source,
        "module duration_overflow;
         #[test] entity T {}
         impl T { await 18446744073709551615ns; }",
    )
    .unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(root)
        .args([
            "--test",
            source.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success(),
        "overflowing duration was accepted"
    );
    assert!(stderr.contains("exceeds the native"), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");

    std::fs::write(
        &source,
        "module duration_overflow;
         #[test] entity T {}
         impl T { await 18446744073709551616fs; }",
    )
    .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(root)
        .args([
            "--test",
            source.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success(),
        "oversized duration value was accepted"
    );
    assert!(stderr.contains("does not fit"), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");

    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_file(output);
}

#[test]
fn native_formatting_preserves_wide_unicode_and_long_messages() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let root = env!("CARGO_MANIFEST_DIR");
    let stem = format!("siox_wide_format_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let output = std::env::temp_dir().join(&stem);
    let wide = "340282366920938463463374607431768211455";
    let long = format!("{}END", "x".repeat(600));
    std::fs::write(
        &source,
        format!(
            "module wide_format;
             use std::math::{{sqrt, pow, floor, PI}};
             const HALF_PI: real = PI / 2.0;
             const BYTE_RANGE: range = 7..0;
             const NEGATIVE: integer = -8;
             fn half(value: real) -> real {{ return value / 2.0; }}
             fn one() -> real {{ return 1; }}
             enum Symbol {{ 'α', 'β' }}
             struct CharacterBox {{ pub value: Char }}
             struct RealBox {{ pub value: real }}
             struct WideBox {{ pub value: unsigned<128> }}
             struct NarrowWideBox {{ pub value: unsigned<80> }}
             struct WidePair {{ pub value: unsigned<128>, pub character: Char }}
             struct NestedBox {{
                 pub character: CharacterBox,
                 pub values: [unsigned<8>; 2],
                 pub word: [Char; 3]
             }}
             impl RealBox {{
                 pub fn half() -> real {{ return self.value / 2.0; }}
             }}
             entity SignedSource {{ value: integer<-10..10> out, }}
             impl SignedSource {{ value = -3; }}
             #[test] entity T {{}}
             impl T {{
                 let wide: unsigned<128> = {wide};
                 let character: Char = 'λ';
                 let text: [Char; 3] = \"hé🙂\";
                 let copied_text: String = text;
                 let empty: String = \"\";
                 let other_empty: String = \"\";
                 let mutable_text: String = \"old\";
                 let scalar_character: Char = 'λ';
                 let symbol: Symbol = 'α';
                 let boxed: CharacterBox = {{ .value = 'λ' }};
                 let real_value: real = 1.5;
                 let signed_value: integer = -8;
                 let connected_signed: integer<-10..10>;
                 let signed_source: SignedSource = {{ .value = connected_signed }};
                 let real_box: RealBox = {{ .value = 3.5 }};
                 let math_result: real = sqrt(9.0);
                 let wide_box: WideBox = {{ .value = {wide} }};
                 let narrow_wide_box: NarrowWideBox = {{ .value = 1208925819614629174706175 }};
                 let wide_values: [unsigned<128>; 2] = [{wide}, 1];
                 let copied_values: [unsigned<128>; 2] = wide_values;
                 let matrix: [[unsigned<128>; 2]; 2] = [[1, 2], [3, {wide}]];
                 let copied_matrix: [[unsigned<128>; 2]; 2] = matrix;
                 let pairs: [WidePair; 2] = [
                     {{ .value = 5, .character = 'λ' }},
                     {{ .value = {wide}, .character = 'β' }}
                 ];
                 let words: [[Char; 3]; 2] = [\"abc\", \"def\"];
                 let nested_box: NestedBox = {{
                     .character = CharacterBox {{ .value = 'λ' }},
                     .values = [7, 8],
                     .word = \"box\"
                 }};
                 let copied_nested_box: NestedBox = nested_box;
                 let ranged_wide: unsigned<127..0> = {wide};
                 let descending_bits: [Bit; 3..0] = \"1010\";
                 let named_bits: [Bit; BYTE_RANGE] = \"11001010\";
                 let one_count: unsigned<4> = 0;
                 mutable_text = copied_text;
                 print!(\"wide {{}} char {{}}\", wide, character);
                 print!(\"strings {{}} {{}} <{{}}>\", \"literal\", text, empty);
                 assert!(empty == \"\", \"empty string vs literal\");
                 assert!(empty == other_empty, \"empty string locals\");
                 assert!(\"constant\" == \"constant\", \"string literals compare\");
                 assert!(\"left\" != \"right\", \"different string literals compare\");
                 assert!(copied_text == text, \"string initializer copy\");
                 assert!(mutable_text == \"hé🙂\", \"string local copy assignment\");
                 mutable_text = \"new\";
                 assert!(mutable_text == \"new\", \"string literal assignment\");
                 assert!(scalar_character == 'λ', \"local Char comparison\");
                 scalar_character = 'β'; await 0ns;
                 assert!(scalar_character == 'β', \"local Char assignment\");
                 text[0] = 'H'; await 0ns;
                 assert!(text[0] == 'H', \"string element Char assignment\");
                 assert!(boxed.value == 'λ', \"struct Char field initializer\");
                 boxed.value = 'β'; await 0ns;
                 assert!(boxed.value == 'β', \"struct Char field assignment\");
                 symbol = 'β'; await 0ns;
                 assert!(symbol == 'β', \"local enum symbol assignment\");
                 print!(\"reals {{}} {{}}\", real_value, real_box.value);
                 print!(\"signed integer {{}}\", signed_value);
                 await 1ns;
                 print!(\"signed values {{}} {{}}\", NEGATIVE, connected_signed);
                 assert!(NEGATIVE / 3 == -2, \"signed constant arithmetic\");
                 assert!(connected_signed < 0, \"connected signed comparison\");
                 assert!(connected_signed / 2 == -1, \"connected signed division\");
                 print!(\"real comparison {{}}\", real_value == 1.5);
                 real_value = real_value + 0.75; await 0ns;
                 assert!(real_value == 2.25, \"real local arithmetic {{}}\", real_value);
                 real_value = -real_value; await 0ns;
                 assert!(real_value == -2.25, \"real local negation {{}}\", real_value);
                 real_value = if 1 == 1 {{ 4.5 }} else {{ 9.5 }}; await 0ns;
                 assert!(real_value == 4.5, \"real conditional {{}}\", real_value);
                 real_value = match 1 {{ 1 => 5.5, _ => 9.5 }}; await 0ns;
                 assert!(real_value == 5.5, \"real match {{}}\", real_value);
                 real_box.value = real_box.value + 0.5; await 0ns;
                 assert!(real_box.value == 4.0, \"real struct field {{}}\", real_box.value);
                 assert!(math_result == 3.0, \"native extern sqrt {{}}\", math_result);
                 math_result = pow(2.0, 3.0); await 0ns;
                 assert!(math_result == 8.0, \"native extern pow {{}}\", math_result);
                 print!(\"extern floor {{}}\", floor(3.75));
                 assert!(HALF_PI > 1.5, \"named real constant {{}}\", HALF_PI);
                 assert!(half(8.0) == 4.0, \"real function parameter/return {{}}\", half(8.0));
                 assert!(one() == 1.0, \"integer literal real return {{}}\", one());
                 assert!(real_box.half() == 2.0, \"real method return {{}}\", real_box.half());
                 assert!(wide_box.value == {wide}, \"wide struct field {{}}\", wide_box.value);
                 narrow_wide_box.value = narrow_wide_box.value + 1; await 0ns;
                 assert!(narrow_wide_box.value == 0, \"80-bit field wraps {{}}\", narrow_wide_box.value);
                 assert!(wide_values[0] == {wide}, \"wide array element {{}}\", wide_values[0]);
                 assert!(copied_values[0] == wide_values[0], \"wide array copy\");
                 wide_values = [3, 4]; await 0ns;
                 assert!(wide_values[1] == 4, \"wide array literal reassignment\");
                 assert!(matrix[1][1] == {wide}, \"nested wide array\");
                 assert!(copied_matrix[1][1] == matrix[1][1], \"nested array copy\");
                 matrix[0][1] = 9; await 0ns;
                 assert!(matrix[0][1] == 9, \"nested array mutation\");
                 assert!(pairs[1].value == {wide}, \"array of structs\");
                 assert!(pairs[0].character == 'λ', \"array struct Char field\");
                 words[1] = \"xyz\"; await 0ns;
                 assert!(words[0] == \"abc\", \"string array first\");
                 assert!(words[1] == \"xyz\", \"string array assignment\");
                 assert!(nested_box.character.value == 'λ', \"nested struct initializer\");
                 assert!(nested_box.values[1] == 8, \"array struct field initializer\");
                 assert!(nested_box.word == \"box\", \"string struct field initializer\");
                 assert!(copied_nested_box.character.value == 'λ', \"nested struct copy\");
                 assert!(copied_nested_box.values[0] == 7, \"array field copy\");
                 assert!(copied_nested_box.word == \"box\", \"string field copy\");
                 assert!(ranged_wide == {wide}, \"ranged wide local\");
                 assert!(ranged_wide::length == 128, \"ranged wide length\");
                 assert!(ranged_wide::left == 127, \"ranged wide left\");
                 assert!(ranged_wide::right == 0, \"ranged wide right\");
                 assert!(ranged_wide::ascending == false, \"descending wide range\");
                 assert!(descending_bits[3] == '1', \"descending array left element\");
                 assert!(descending_bits[0] == '0', \"descending array right element\");
                 assert!(descending_bits::left == 3, \"descending array left\");
                 assert!(descending_bits::right == 0, \"descending array right\");
                 assert!(named_bits[7] == '1', \"named range left element\");
                 assert!(named_bits[0] == '0', \"named range right element\");
                 for bit in descending_bits {{
                     if bit == '1' {{ one_count = one_count + 1; await 0ns; }}
                 }}
                 assert!(one_count == 2, \"ranged array iteration {{}}\", one_count);
                 warn!(false, \"{long} {{}}\", wide);
                 warn!(false, \"string argument {{}}\", text);
             }}"
        ),
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(root)
        .args([
            "--test",
            source.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "wide formatting fixture failed to compile:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&output).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "formatting test failed:\n{stdout}");
    assert!(
        stdout.contains(&format!("wide {wide} char λ")),
        "formatted output was truncated or mis-encoded:\n{stdout}"
    );
    assert!(
        stdout.contains("strings literal hé🙂 <>"),
        "string arguments were not formatted as Unicode text:\n{stdout}"
    );
    assert!(
        stdout.contains("reals 1.5 3.5"),
        "real locals or fields were not formatted as floating-point values:\n{stdout}"
    );
    assert!(
        stdout.contains("real comparison true"),
        "a real comparison result is a `Bool` and prints as one:\n{stdout}"
    );
    assert!(
        stdout.contains("signed integer -8"),
        "signed integer formatting lost its sign:\n{stdout}"
    );
    assert!(
        stdout.contains("signed values -8 -3"),
        "signed constants or constrained signals formatted as unsigned:\n{stdout}"
    );
    assert!(
        stdout.contains("extern floor 3"),
        "an extern real return was not formatted correctly:\n{stdout}"
    );
    assert!(
        stderr.contains(&format!("{long} {wide}")),
        "warning buffer truncated the formatted message:\n{stderr}"
    );
    assert!(
        stderr.contains("string argument Hé🙂"),
        "warning did not format its string argument:\n{stderr}"
    );

    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_file(output);
}

#[test]
fn native_string_reassignment_rejects_storage_length_mismatch() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let stem = format!("siox_string_shape_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let output = std::env::temp_dir().join(&stem);
    std::fs::write(
        &source,
        "module string_shape;
         #[test] entity T {}
         impl T {
             let text: [Char; 3] = \"abc\";
             text = \"x\";
         }",
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "--test",
            source.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&build.stderr);
    assert!(
        !build.status.success(),
        "mismatched string storage was accepted"
    );
    assert!(
        stderr.contains("error[E-P003]: cannot assign [Char; 1] to [Char; 3]"),
        "{stderr}"
    );
    assert!(
        stderr.contains("later stages skipped"),
        "the mismatch should be rejected before native code generation:\n{stderr}"
    );
    assert!(!stderr.contains("panicked"), "{stderr}");

    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_file(output);
}

#[test]
fn numeric_match_ranges_preserve_signed_and_real_domains() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let stem = format!("siox_numeric_match_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let output = std::env::temp_dir().join(&stem);
    std::fs::write(
        &source,
        r#"module numeric_match;
         use std::bits::signed;
         use std::bits::unsigned;
         entity NumericMatch {
             int_value: integer in,
             signed_value: signed<8> in,
             real_value: real in,
             int_hit: Bit out,
             descending_hit: Bit out,
             signed_hit: Bit out,
             real_hit: Bit out
         }
         impl NumericMatch {
             int_hit = match int_value { -4..-1 => '1', _ => '0' };
             descending_hit = match int_value { -1..-4 => '1', _ => '0' };
             signed_hit = match signed_value { -4..-1 => '1', _ => '0' };
             real_hit = match real_value { -2..1 => '1', _ => '0' };
         }
         #[test] entity NumericMatchTest {}
         impl NumericMatchTest {
             let int_value: integer = -2;
             let signed_value: signed<8> = -3;
             let real_value: real = -1.5;
             let int_hit: Bit;
             let descending_hit: Bit;
             let signed_hit: Bit;
             let real_hit: Bit;
             let dut: NumericMatch = {
                 .int_value = int_value,
                 .signed_value = signed_value,
                 .real_value = real_value,
                 .int_hit = int_hit,
                 .descending_hit = descending_hit,
                 .signed_hit = signed_hit,
                 .real_hit = real_hit
             };
             let local_int_hit: Bit = match int_value { -4..-1 => '1', _ => '0' };
             let local_descending_hit: Bit = match int_value { -1..-4 => '1', _ => '0' };
             let local_signed_hit: Bit = match signed_value { -4..-1 => '1', _ => '0' };
             let local_real_hit: Bit = match real_value { -2..1 => '1', _ => '0' };
             let wide_value: unsigned<128> = 1267650600228229401496703205376;
             let wide_statement_hit: Bit = '1';
             match wide_value { 0 => { wide_statement_hit = '0'; }, _ => {} }
             let wide_expression_hit: Bit = match wide_value { 0 => '0', _ => '1' };
             await 1fs;
             assert!(int_hit == '1', "hardware integer negative range");
             assert!(descending_hit == '1', "hardware descending range");
             assert!(signed_hit == '1', "hardware signed negative range");
             assert!(real_hit == '1', "hardware real range");
             assert!(local_int_hit == '1', "testbench integer negative range");
             assert!(local_descending_hit == '1', "testbench descending range");
             assert!(local_signed_hit == '1', "testbench signed negative range");
             assert!(local_real_hit == '1', "testbench real range");
             assert!(wide_statement_hit == '1', "wide statement scrutinee is not truncated");
             assert!(wide_expression_hit == '1', "wide expression scrutinee is not truncated");
             int_value = 2;
             signed_value = 3;
             real_value = 1.5;
             await 1fs;
             assert!(int_hit == '0', "hardware integer range miss");
             assert!(descending_hit == '0', "hardware descending range miss");
             assert!(signed_hit == '0', "hardware signed range miss");
             assert!(real_hit == '0', "hardware real range miss");
         }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "--test",
            source.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "numeric-match fixture failed to compile:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&output).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success(),
        "numeric-match fixture failed:\n{stdout}{stderr}"
    );

    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_file(output);
}

#[test]
fn hardware_block_locals_are_scoped_immediate_values() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let stem = format!("siox_hardware_block_locals_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let output = std::env::temp_dir().join(&stem);
    std::fs::write(
        &source,
        r#"module hardware_block_locals;
         use std::bits::unsigned;
         struct Pair { pub first: unsigned<8>, pub second: unsigned<8> }
         entity LocalHardware {
             clk: Bit in,
             select: Bit in,
             a: unsigned<8> in,
             b: unsigned<8> in,
             comb: unsigned<8> out,
             chosen: unsigned<8> out,
             nested: unsigned<8> out,
             aggregate: unsigned<8> out,
             indexed: unsigned<8> out,
             sliced: unsigned<8> out,
             left: unsigned<8> out,
             right: unsigned<8> out
         }
         impl LocalHardware {
             let x: unsigned<8> = 10;
             let y: unsigned<8> = 20;
             if select == '1' {
                 let value: unsigned<8> = a;
                 value = value + 1;
                 comb = value + 1;
             } else {
                 let a: unsigned<8> = b;
                 comb = a + 2;
             }
             if select == '1' {
                 let adjusted: unsigned<8> = a;
                 if b == 7 {
                     adjusted = adjusted + 2;
                 }
                 nested = adjusted;
             } else {
                 nested = b;
             }
             match select {
                 '0' => {
                     let value: unsigned<8> = b;
                     chosen = value + 3;
                 }
                 _ => {
                     let value: unsigned<8> = a;
                     chosen = value + 4;
                 }
             }
             if 1 == 1 {
                 let pair: Pair = Pair { .first = a, .second = b };
                 pair.first = pair.second + 1;
                 aggregate = pair.first;
                 let table: [unsigned<8>; 2] = [a, b];
                 table[0] = table[1] + 2;
                 let dynamic_index: unsigned<1> = unsigned<1>(select);
                 indexed = table[dynamic_index];
                 let word: unsigned<8> = a;
                 word[3..0] = b[3..0];
                 sliced = word;
             }
             if clk.rising() {
                 let temporary: unsigned<8> = x;
                 x = y;
                 y = temporary;
             }
             left = x;
             right = y;
         }
         #[test] entity BlockLocalHardwareTest {}
         impl BlockLocalHardwareTest {
             let clk: Bit = '0';
             let select: Bit = '1';
             let a: unsigned<8> = 250;
             let b: unsigned<8> = 7;
             let comb: unsigned<8>;
             let chosen: unsigned<8>;
             let nested: unsigned<8>;
             let aggregate: unsigned<8>;
             let indexed: unsigned<8>;
             let sliced: unsigned<8>;
             let left: unsigned<8>;
             let right: unsigned<8>;
             let dut: LocalHardware = {
                 .clk = clk,
                 .select = select,
                 .a = a,
                 .b = b,
                 .comb = comb,
                 .chosen = chosen,
                 .nested = nested,
                 .aggregate = aggregate,
                 .indexed = indexed,
                 .sliced = sliced,
                 .left = left,
                 .right = right
             };
             await 1fs;
             assert!(comb == 252, "if-local reassignment is immediate");
             assert!(chosen == 254, "match-arm local reaches its assignment");
             assert!(nested == 252, "nested branch mutates its outer local");
             assert!(aggregate == 8, "struct local field assignment is immediate");
             assert!(indexed == 7, "array local supports a dynamic read");
             assert!(sliced == 247, "packed local supports a slice assignment");
             assert!(left == 10 and right == 20, "register initial values");
             select = '0';
             await 1fs;
             assert!(comb == 9, "else-local shadows the then-local");
             assert!(chosen == 10, "other match arm has its own scope");
             assert!(nested == 7, "nested local update keeps its branch condition");
             assert!(indexed == 9, "array element assignment feeds dynamic selection");
             clk = '1';
             await 1fs;
             assert!(left == 20 and right == 10,
                     "local reads immediately while signal writes are next-state");
         }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "--test",
            source.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "block-local fixture failed to compile:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&output).output().unwrap();
    assert!(
        run.status.success(),
        "block-local fixture failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_file(output);
}

#[test]
fn nested_generic_type_arguments_build_and_run() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let stem = format!("siox_nested_generic_types_{}", std::process::id());
    let source = std::env::temp_dir().join(format!("{stem}.siox"));
    let output = std::env::temp_dir().join(&stem);
    std::fs::write(
        &source,
        r#"module nested_generic_types;
         use std::bits::unsigned;
         struct Box<T> { pub value: T }
         entity Pass<T> { input: T in, output: T out }
         impl<T> Pass<T> { output = input; }
         entity NestedUse {
             input: unsigned<8> in,
             output: unsigned<8> out
         }
         impl NestedUse {
             let source: Box<Box<unsigned<8>>>;
             source = Box<Box<unsigned<8>>> {
                 .value = Box<unsigned<8>> { .value = input }
             };
             let passed: Box<Box<unsigned<8>>>;
             let pass: Pass<Box<Box<unsigned<8>>>> = {
                 .input = source,
                 .output = passed
             };
             output = passed.value.value;
         }
         #[test] entity NestedGenericTest {}
         impl NestedGenericTest {
             let input: unsigned<8> = 37;
             let output: unsigned<8>;
             let dut: NestedUse = { .input = input, .output = output };
             await 1fs;
             assert!(output == 37,
                     "nested type arguments survive entity specialization");
         }"#,
    )
    .unwrap();

    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "--test",
            source.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "nested-generic fixture failed to compile:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&output).output().unwrap();
    assert!(
        run.status.success(),
        "nested-generic fixture failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_file(output);
}

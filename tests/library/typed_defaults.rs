#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

#[test]
fn aggregate_default_overrides_match_constant_and_runtime_construction() {
    let directory = std::env::temp_dir().join(format!(
        "siox-aggregate-default-overrides-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let text = r#"module aggregate_default_overrides_api;
enum Phase { First = 7, Last = 19 }
struct Count(integer);
impl Default for Count { static fn default() -> Self { return Count(5); } }
struct Packet {
    pub value: integer, pub factor: real, pub phase: Phase,
    pub count: Count, pub samples: [integer; 2..-1]
}
struct Envelope { pub packet: Packet }
struct Ordinary { pub value: integer }
impl Ordinary { pub static fn default() -> Self { return Ordinary { .value = 73 }; } }
extern "C" { fn putchar(value: integer) -> integer; }
struct Noisy { pub value: integer }
impl Default for Noisy {
    static fn default() -> Self {
        let ignored: integer = putchar(68);
        return Noisy { .value = 11 };
    }
}
fn choose() -> integer {
    let seed: integer = 12;
    if seed > 0 { return seed + 1; }
    return 7;
}
impl Default for Packet {
    static fn default() -> Self {
        if choose() == 13 { return Packet { .value = choose(), .factor = 1.5 }; }
        return Packet { .value = 7, .factor = 2.5 };
    }
}
const EXPECTED: Packet = Packet();
fn width() -> integer { return EXPECTED.value; }
#[test] entity Probe {}
impl Probe {
    let data: unsigned<width()> = 3;
    process {
        let implicit: Packet = Packet();
        let explicit: Packet = Packet::default();
        let nested: Envelope = Envelope();
        let noisy: Noisy = Noisy();
        let ordinary: Ordinary = Ordinary::default();
        assert!(data::length == 13);
        assert!(implicit.value == 13 and implicit.factor == 1.5);
        assert!(explicit.value == 13 and explicit.factor == 1.5);
        assert!(EXPECTED.value == 13 and EXPECTED.factor == 1.5);
        assert!(implicit.phase == Phase::First and integer(implicit.count) == 5);
        assert!(explicit.phase == Phase::First and integer(explicit.count) == 5);
        assert!(nested.packet.value == 13 and nested.packet.factor == 1.5);
        assert!(nested.packet.samples::left == 2 and nested.packet.samples::right == -1);
        assert!(nested.packet.samples[-1] == 0 and noisy.value == 11);
        assert!(ordinary.value == 73);
        data = 9;
        await 1ns;
        assert!(implicit.value == explicit.value and implicit.factor == explicit.factor);
    }
}"#;
    let mut reference = None;
    for debug in [false, true] {
        let binary = directory.join(if debug { "debug.bin" } else { "ordinary.bin" });
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory(directory.join("input.siox"), text),
                Emit::TestExecutable,
            )
            .with_output(&binary)
            .with_debug(debug),
        );
        assert!(
            compilation.succeeded(),
            "{}\n{:?}\nretained: {}",
            compilation.render_diagnostics(),
            compilation.failure,
            directory.display()
        );
        let waveform = binary.with_extension("vcd");
        let output = std::process::Command::new(&binary)
            .arg("-o")
            .arg(&waveform)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}\nretained: {}\nprocess values: {:#?}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
            directory.display(),
            compilation
                .design
                .as_ref()
                .map(|design| &design.process_ir.values)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .chars()
                .filter(|ch| *ch == 'D')
                .count(),
            1,
            "the unused foreign-call result must not erase the selected default's effect"
        );
        let waveform = std::fs::read(waveform).unwrap();
        if let Some(reference) = &reference {
            assert_eq!(&waveform, reference, "ordinary/debug waveform parity");
        } else {
            reference = Some(waveform);
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn typed_default_queries_size_native_layouts_and_keep_debug_waveforms() {
    let directory =
        std::env::temp_dir().join(format!("siox-typed-defaults-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let text = r#"module typed_defaults_api;
enum Phase { First = 7, Last = 19 }
struct Count(integer);
impl Default for Count { static fn default() -> Self { return Count(13); } }
struct Config { pub number: integer, pub phase: Phase, pub count: Count, pub samples: [integer; -2..1] }
type Lanes<N: integer> = [integer; N];
const LANES: Lanes<3> = Lanes<3>();
type Pair = (integer, real);
const PAIR: Pair = Pair();
type Grid = [[integer; 3]; 2];
const GRID: Grid = Grid();
const INITIAL: Config = Config { .number = 3 };
const FIRST: Phase = Phase();
fn width() -> integer { return INITIAL.number + integer(INITIAL.count) + LANES::length - 15; }
entity Dut { data: unsigned<width()> in, value: integer out, size: integer out }
impl Dut { value = integer(data); size = width(); }
#[test] entity Probe {}
impl Probe {
    let data: unsigned<width()> = 3;
    let dut: Dut = { .data = data };
    process {
        assert!(width() == 4 and FIRST == Phase::First);
        assert!(PAIR.0 == 0 and PAIR.1 == 0.0);
        assert!(GRID[1][2] == 0);
        await 1ns;
        assert!(dut.size == 4 and dut.value == 3);
        data = 9;
        await 1ns;
        assert!(dut.size == 4 and dut.value == 9);
    }
}"#;
    let mut reference = None;
    for debug in [false, true] {
        let binary = directory.join(if debug { "debug.bin" } else { "ordinary.bin" });
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory(directory.join("input.siox"), text),
                Emit::TestExecutable,
            )
            .with_output(&binary)
            .with_debug(debug),
        );
        assert!(
            compilation.succeeded(),
            "{}\n{:?}\nretained artifact: {}",
            compilation.render_diagnostics(),
            compilation.failure,
            directory.display()
        );
        let waveform = binary.with_extension("vcd");
        let output = std::process::Command::new(&binary)
            .arg("-o")
            .arg(&waveform)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}\nretained artifact: {}\nprocess values: {:#?}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
            directory.display(),
            compilation
                .design
                .as_ref()
                .map(|design| &design.process_ir.values)
        );
        let waveform = std::fs::read(waveform).unwrap();
        if let Some(reference) = &reference {
            assert_eq!(&waveform, reference, "debug waveform parity");
        } else {
            reference = Some(waveform);
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

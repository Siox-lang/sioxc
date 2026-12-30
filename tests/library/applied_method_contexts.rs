//! Native consumers of applied and nested Self method signatures.

#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn applied_self_methods_keep_native_values_and_debug_waveforms() {
    let directory =
        std::env::temp_dir().join(format!("siox_applied_self_methods_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = r#"module applied_self_methods;
struct Packet<N: integer> { pub value: integer }
struct Wrapper<T> { pub value: T }
type SampleRange<N: integer> = [integer; N..-1];
struct Sampled<N: integer> { pub samples: SampleRange<N> }
struct PlainSamples { pub samples: [integer; 2..-1], pub grid: [[integer; 4..3]; -1..-2] }
type Short = Packet<8>;
impl<N: integer> Packet<N> {
    pub fn pair() -> (Self, Self) { return (self, self); }
    pub fn array() -> [Self; 2] { return [self, self]; }
    pub fn wrapped() -> Wrapper<Self> { return { .value = self }; }
    pub fn identity(other: Self) -> Self { return other; }
    pub fn template(other: Packet<N>) -> Packet<N> { return other; }
    pub static fn take(other: Self) -> Self { return other; }
}
#[test] entity Probe {}
impl Probe {
    process {
        let packet: Short = { .value = 13 };
        let copy: Packet<8> = Packet<8>::take(packet);
        let pair: (Packet<8>, Packet<8>) = copy.pair();
        let array: [Packet<8>; 2] = copy.array();
        let wrapped: Wrapper<Packet<8>> = copy.wrapped();
        let templated: Packet<8> = copy.template(copy);
        let sampled: Sampled<2> = { .samples = [7, 8, 9, 10] };
        let plain: PlainSamples = { .samples = [17, 18, 19, 20],
                                   .grid = [[11, 12], [13, 14]] };
        assert!(pair.0.value == 13 and pair.1.value == 13);
        assert!(array[0].value == 13 and array[1].value == 13);
        assert!(wrapped.value.value == 13);
        assert!(templated.value == 13);
        assert!(sampled.samples::left == 2 and sampled.samples::right == -1);
        assert!(sampled.samples[2] == 7 and sampled.samples[-1] == 10);
        assert!(plain.samples::left == 2 and plain.samples::right == -1);
        assert!(plain.samples[2] == 17 and plain.samples[-1] == 20);
        assert!(plain.grid::left == -1 and plain.grid::right == -2);
        assert!(plain.grid[-1]::left == 4 and plain.grid[-1]::right == 3);
        assert!(plain.grid[-1][4] == 11 and plain.grid[-2][3] == 14);
        await 1ns;
        packet = { .value = 29 };
        copy = Short::take(packet.identity(packet));
        pair = copy.pair();
        array = copy.array();
        wrapped = copy.wrapped();
        templated = copy.template(copy);
        assert!(pair.0.value == 29 and pair.1.value == 29);
        assert!(array[0].value == 29 and array[1].value == 29);
        assert!(wrapped.value.value == 29);
        assert!(templated.value == 29);
        sampled.samples[-1] = 31;
        plain.grid[-2][3] = 41;
        assert!(sampled.samples[2] == 7 and sampled.samples[-1] == 31);
        assert!(plain.grid[-1][4] == 11 and plain.grid[-2][3] == 41);
        await 1ns;
    }
}"#;
    let mut reference = None;
    for debug in [false, true] {
        let binary = directory.join(if debug { "debug.bin" } else { "ordinary.bin" });
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory(directory.join("input.siox"), source),
                Emit::TestExecutable,
            )
            .with_output(&binary)
            .with_debug(debug),
        );
        let missing_widths: Vec<_> = compilation
            .design
            .iter()
            .flat_map(|design| {
                design
                    .process_ir
                    .values
                    .iter()
                    .zip(&design.process_ir.value_layouts)
                    .enumerate()
            })
            .filter(|(_, (value, _))| value.bit_width.is_none())
            .collect();
        assert!(
            compilation.succeeded(),
            "{}\n{:?}\nmissing widths: {missing_widths:#?}\nretained: {}",
            compilation.render_diagnostics(),
            compilation.failure,
            directory.display()
        );
        let waveform = binary.with_extension("vcd");
        let output = Command::new(&binary)
            .arg("-o")
            .arg(&waveform)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}\nretained: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
            directory.display()
        );
        let waveform = std::fs::read(waveform).unwrap();
        assert!(!waveform.is_empty());
        if let Some(reference) = &reference {
            assert_eq!(&waveform, reference, "ordinary/debug waveform parity");
        } else {
            reference = Some(waveform);
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

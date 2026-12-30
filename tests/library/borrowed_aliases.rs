#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::fmt::Write as _;

#[test]
fn borrowed_alias_chains_keep_native_domains_foreign_widths_and_debug_waveforms() {
    for reversed in [false, true] {
        let directory = std::env::temp_dir().join(format!(
            "siox-borrowed-aliases-{}-{reversed}",
            std::process::id()
        ));
        std::fs::create_dir_all(directory.join("providers")).unwrap();
        let mut provider = "module providers::left;
             pub type Scalar = real; pub type Chain = Scalar;
             pub type Native = std::ffi::c_float;
             pub type Word = std::ffi::c_int; pub type SignedWord = Word;
             pub type Samples = [real; 3..1];"
            .to_string();
        for index in 0..96 {
            let target = if index == 0 {
                "Native".to_string()
            } else {
                format!("Link{}", index - 1)
            };
            writeln!(provider, "pub type Link{index} = {target};").unwrap();
        }
        provider.push_str("pub type Narrow = Link95;");
        std::fs::write(directory.join("providers/left.siox"), provider).unwrap();
        std::fs::write(
            directory.join("providers/right.siox"),
            "module providers::right; pub type Scalar = integer; pub type Chain = Scalar;
             pub type Samples = [integer; -2..0];",
        )
        .unwrap();
        let imports = [
            "use Left = providers::left::Chain;",
            "use Right = providers::right::Chain;",
        ];
        let imports = if reversed {
            format!("{} {}", imports[1], imports[0])
        } else {
            imports.join(" ")
        };
        let source = format!(
            r#"module borrowed_aliases_api;
{imports}
use CFloat = providers::left::Narrow;
use CInt = providers::left::SignedWord;
extern "C" {{
    fn sqrtf(value: CFloat) -> CFloat;
    fn abs(value: CInt) -> CInt;
}}
fn root_value(value: Left) -> Left {{ return sqrtf(value); }}
fn magnitude(value: Right) -> Right {{ return abs(value); }}
entity Device {{ input: Left in, signed_input: Right in, root: Left out, positive: Right out }}
impl Device {{ root = root_value(input); positive = magnitude(signed_input); }}
#[test] entity Probe {{}}
impl Probe {{
    let input: Left = 2.25;
    let signed_input: Right = -13;
    let root: Left;
    let positive: Right;
    let device: Device = {{ .input = input, .signed_input = signed_input,
                           .root = root, .positive = positive }};
    process {{
        let reals: providers::left::Samples = [1.5, 2.5, 3.5];
        let words: providers::right::Samples = [-13, -15, -17];
        assert!(reals::left == 3 and reals::right == 1 and reals[1] == 3.5);
        assert!(words::left == -2 and words::right == 0 and words[-2] == -13);
        assert!(root_value(input) == 1.5 and magnitude(signed_input) == 13);
        assert!(sqrtf(6.25) == 2.5 and abs(-17) == 17);
        await 1ns;
        assert!(root == 1.5 and positive == 13);
        input = 6.25; signed_input = -17;
        reals[1] = 4.5; words[-2] = -19;
        await 1ns;
        assert!(root == 2.5 and positive == 17);
        assert!(reals[1] == 4.5 and words[-2] == -19);
        assert!(root_value(input) == 2.5 and magnitude(signed_input) == 17);
    }}
}}"#
        );
        let mut reference = None;
        for debug in [false, true] {
            let binary = directory.join(if debug { "debug.bin" } else { "ordinary.bin" });
            let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
                CompileRequest::new(
                    SourceInput::memory(directory.join("input.siox"), &source),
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
            let design = compilation.design.as_ref().unwrap();
            for (name, left, right) in [("reals", 3, 1), ("words", -2, 0)] {
                let local = design
                    .process_ir
                    .processes
                    .iter()
                    .flat_map(|process| &process.locals)
                    .find(|local| local.name == name)
                    .unwrap();
                let layout = local.layout.as_ref().unwrap();
                assert_eq!(
                    layout.index_range(),
                    Some(siox::ir::LayoutRange { left, right })
                );
                assert_eq!(layout.packed_width(), Some(3 * i64::BITS));
            }
            let waveform = binary.with_extension("vcd");
            let output = std::process::Command::new(&binary)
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
}

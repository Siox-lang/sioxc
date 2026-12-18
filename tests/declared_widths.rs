#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

#[test]
fn aliased_return_widths_preserve_native_values_and_debug_waveforms() {
    for reversed in [false, true] {
        let directory = std::env::temp_dir().join(format!(
            "siox-declared-widths-{}-{reversed}",
            std::process::id()
        ));
        std::fs::create_dir_all(directory.join("providers")).unwrap();
        for (module, width) in [("left", 7), ("right", 13)] {
            std::fs::write(
                directory.join(format!("providers/{module}.siox")),
                format!(
                    "module providers::{module};
                 pub struct Word(unsigned<{width}>);
                 pub type Alias = Word;
                 pub fn mirror(value: Alias) -> Alias {{ return value; }}"
                ),
            )
            .unwrap();
        }
        let imports = [
            "use Left = providers::left::Alias;",
            "use Right = providers::right::Alias;",
        ];
        let imports = if reversed {
            format!("{} {}", imports[1], imports[0])
        } else {
            imports.join(" ")
        };
        let source = format!(
            r#"module declared_widths_api;
{imports}
entity Device {{ a: Left in, b: Right in, x: Left out, y: Right out }}
impl Device {{
    x = providers::left::mirror(a);
    y = providers::right::mirror(b);
}}
#[test] entity Probe {{}}
impl Probe {{
    let a: Left = Left(3);
    let b: Right = Right(513);
    let x: Left; let y: Right;
    let device: Device = {{ .a = a, .b = b, .x = x, .y = y }};
    process {{
        let local_left: Left = providers::left::mirror(a);
        let local_right: Right = providers::right::mirror(b);
        assert!(local_left::length == 7 and local_right::length == 13);
        assert!(integer(local_left) == 3 and integer(local_right) == 513);
        await 1ns;
        assert!(integer(x) == 3 and integer(y) == 513);
        a = Left(65); b = Right(4097);
        await 1ns;
        assert!(integer(x) == 65 and integer(y) == 4097);
        assert!(integer(providers::left::mirror(a)) == 65);
        assert!(integer(providers::right::mirror(b)) == 4097);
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

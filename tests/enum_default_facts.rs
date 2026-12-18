#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

#[test]
fn enum_defaults_keep_native_owners_aliases_order_and_debug_waveforms() {
    for reversed in [false, true] {
        let mut reference = None;
        for debug in [false, true] {
            let directory = std::env::temp_dir().join(format!(
                "siox-enum-default-facts-{}-{reversed}-{debug}",
                std::process::id()
            ));
            std::fs::create_dir_all(directory.join("providers")).unwrap();
            std::fs::write(
                directory.join("providers/left.siox"),
                "module providers::left;
                 pub enum Code { First = 19, Last = 7 }
                 pub enum Derived(Code);
                 pub enum Palette { 'r' = 6, 'g' = 2 }
                 pub type Alias = Code;
                 pub enum Wide { Only = 1, High = 2048 }
                 pub struct Record { pub value: Alias }",
            )
            .unwrap();
            std::fs::write(
                directory.join("providers/right.siox"),
                "module providers::right; pub enum Code { First = 31, Last = 11, High = 131 }
                 pub enum Palette { 'r' = 5, 'g' = 3 }
                 pub struct Wide(integer);
                 impl Default for Wide { static fn default() -> Self { return Wide(42); } }",
            )
            .unwrap();
            let imports = [
                "use providers::left::{Code, Alias, Derived, Record, Wide, Palette};",
                "use RightCode = providers::right::Code;
                 use RightPalette = providers::right::Palette;
                 use Wrapped = providers::right::Wide;",
            ];
            let imports = if reversed {
                format!("{} {}", imports[1], imports[0])
            } else {
                imports.join(" ")
            };
            let source = format!(
                r#"module enum_default_facts_api;
{imports}
const INITIAL: Record = Record();
fn width() -> integer {{ return integer(INITIAL.value); }}
fn choose(value: Code) -> integer {{
    return match value {{ Code::First => 101, Code::Last => 202 }};
}}
entity Device {{ left: integer out, right: integer out, nested: integer out, wide: integer out, wrapped: integer out }}
impl Device {{
    let left_state: Code;
    let right_state: RightCode;
    let record: Record;
    let wide_state: Wide = Wide::Only;
    let wrapped_state: Wrapped;
    left = integer(left_state);
    right = integer(right_state);
    nested = integer(record.value);
    wide = integer(wide_state);
    wrapped = integer(wrapped_state);
}}
#[test] entity Probe {{}}
impl Probe {{
    let data: unsigned<width()> = 3;
    let device: Device = {{}};
    process {{
        let direct: Code = Code();
        let aliased: Alias = Alias();
        let inherited: Derived = Derived();
        let wide_value: Wide = Wide::High;
        let down: Code = Code(inherited);
        let up: Derived = Derived(aliased);
        let record: Record = Record();
        let selected: Code = Code::Last;
        let converted: Derived = Derived(selected);
        let color: Palette = 'r';
        let other_color: RightPalette = 'r';
        assert!(integer(selected) == 7 and integer(converted) == 7);
        assert!(choose(Code::First) == 101 and choose(selected) == 202);
        assert!(integer(color) == 6 and integer(other_color) == 5);
        assert!(data::length == 19 and integer(INITIAL.value) == 19);
        assert!(integer(direct) == 19 and integer(aliased) == 19);
        assert!(integer(inherited) == 19 and integer(record.value) == 19);
        assert!(integer(down) == 19 and integer(up) == 19);
        assert!(integer(wide_value) == 2048);
        await 1ns;
        assert!(device.left == 19 and device.right == 31 and device.nested == 19);
        assert!(device.wide == 1 and device.wrapped == 42);
        data = 9;
        color = 'g';
        other_color = 'g';
        await 1ns;
        assert!(integer(color) == 2 and integer(other_color) == 3);
        assert!(device.left == 19 and device.right == 31 and integer(record.value) == 19);
    }}
}}"#
            );
            let binary = directory.join("test.bin");
            let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
                CompileRequest::new(
                    SourceInput::memory(directory.join("input.siox"), source),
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
            assert_eq!(design.new_defaults.get("providers::left::Wide"), Some(&1));
            assert_eq!(design.new_defaults.get("providers::right::Wide"), Some(&42));
            for (name, width) in [("left_state", 5), ("right_state", 8), ("wide_state", 12)] {
                let signal = design
                    .signals
                    .iter()
                    .find(|signal| signal.path.ends_with(&format!(".{name}")))
                    .unwrap_or_else(|| panic!("missing source signal {name}"));
                assert_eq!(signal.width, width, "{}", signal.path);
            }
            let waveform = directory.join("test.vcd");
            let design = compilation.design.as_ref().unwrap();
            for (owner, value, symbol) in [
                ("providers::left::Code", 19, "First"),
                ("providers::left::Code", 7, "Last"),
                ("providers::right::Code", 31, "First"),
                ("providers::right::Code", 11, "Last"),
                ("Derived", 7, "Last"),
                ("providers::left::Palette", 6, "'r'"),
                ("providers::left::Palette", 2, "'g'"),
                ("providers::right::Palette", 5, "'r'"),
                ("providers::right::Palette", 3, "'g'"),
            ] {
                assert_eq!(
                    design
                        .enum_syms
                        .get(owner)
                        .and_then(|members| members.get(&value))
                        .map(String::as_str),
                    Some(symbol),
                    "exported symbol {owner}::{symbol} in module order {reversed}"
                );
            }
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
            std::fs::remove_dir_all(directory).unwrap();
        }
    }
}

#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

#[test]
fn imported_generic_aliases_keep_packed_argument_identity_and_native_layouts() {
    let directory = std::env::temp_dir().join(format!(
        "siox-packed-applied-aliases-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("buffers.siox"),
        "module buffers;
         pub struct Packet<T> { pub valid: Bit, pub data: T }
         pub type Pair<T> = Packet<T>;",
    )
    .unwrap();
    let source = r#"module packed_applied_aliases_api;
use buffers::*;
#[test] entity Probe {}
impl Probe {
    let small: Pair<unsigned<8>>;
    let wide: Pair<unsigned<16>>;
    let negative: Pair<signed<16>>;
    process {
        small = Pair<unsigned<8>> { .valid = '1', .data = 9 };
        wide = Packet<unsigned<16>> { .valid = '1', .data = 513 };
        negative = Pair<signed<16>> { .valid = '1', .data = -13 };
        await 1ns;
        assert!(small.data == 9 and wide.data == 513 and negative.data == -13);
        small.data = 11; wide.data = 1025; negative.data = -17;
        await 1ns;
        assert!(small.data == 11 and wide.data == 1025 and negative.data == -17);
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
        assert!(
            compilation.succeeded(),
            "{}\n{:?}\nretained: {}\nwidthless constructs: {:#?}\nstorage types: {:#?}",
            compilation.render_diagnostics(),
            compilation.failure,
            directory.display(),
            compilation.design.as_ref().map(|design| design
                .process_ir
                .values
                .iter()
                .enumerate()
                .filter(|(_, value)| value.bit_width.is_none()
                    && matches!(value.kind, siox::ir::ProcessValueKind::Construct { .. }))
                .map(|(index, value)| (index, &value.ty, value.span))
                .collect::<Vec<_>>()),
            compilation.design.as_ref().map(|design| design
                .process_ir
                .storages
                .iter()
                .map(|storage| (&storage.name, &storage.ty))
                .collect::<Vec<_>>())
        );
        let design = compilation.design.as_ref().unwrap();
        let typed = compilation.typed.as_ref().unwrap();
        for storage in &design.process_ir.storages {
            let expected = match storage.name.as_str() {
                "small" => 8,
                "wide" | "negative" => 16,
                _ => continue,
            };
            let checked = typed
                .expr_types()
                .values()
                .find(|ty| Some(*ty) == storage.ty.as_ref())
                .expect("the complete storage type must occur in retained checked facts");
            let constructors: Vec<_> = design
                .process_ir
                .values
                .iter()
                .filter(|value| {
                    matches!(&value.kind, siox::ir::ProcessValueKind::Construct { .. })
                        && value.ty.as_ref() == Some(checked)
                })
                .collect();
            assert!(
                !constructors.is_empty(),
                "{} has no checked constructor",
                storage.name
            );
            for value in constructors {
                assert_eq!(value.ty.as_ref(), storage.ty.as_ref());
                assert!(value.bit_width.is_some_and(|width| width > expected));
            }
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
        if let Some(reference) = &reference {
            assert_eq!(&waveform, reference, "ordinary/debug waveform parity");
        } else {
            reference = Some(waveform);
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn applied_record_contexts_keep_native_shapes_returns_and_debug_waveforms() {
    let directory =
        std::env::temp_dir().join(format!("siox-applied-contexts-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = r#"module applied_type_contexts_api;
struct Packet<T, N: integer> { pub payload: [T; N] }
struct Derived<U, M: integer>(Packet<U, M>);
fn echo_int(value: Packet<integer, 3>) -> Packet<integer, 3> { return value; }
fn echo_real(value: Packet<real, 5>) -> Packet<real, 5> { return value; }
fn read_int(value: Packet<integer, 3>) -> integer { return value.payload[2]; }
fn read_real(value: Packet<real, 5>) -> real { return value.payload[4]; }
entity Dut {
    ints: Packet<integer, 3> in, reals: Packet<real, 5> in,
    inherited: Derived<integer, 2> in,
    int_value: integer out, real_value: real out, inherited_value: integer out,
    int_length: integer out, real_length: integer out
}
impl Dut {
    int_value = read_int(echo_int(ints));
    real_value = read_real(echo_real(reals));
    inherited_value = inherited.payload[1];
    int_length = ints.payload::length; real_length = reals.payload::length;
}
#[test] entity Probe {}
impl Probe {
    let ints: Packet<integer, 3> = { .payload = [3, 5, 7] };
    let reals: Packet<real, 5> = { .payload = [1.5, 2.5, 3.5, 4.5, 5.5] };
    let inherited: Derived<integer, 2> = { .payload = [11, 13] };
    let dut: Dut = { .ints = ints, .reals = reals, .inherited = inherited };
    process {
        await 1ns;
        assert!(dut.int_value == 7 and dut.real_value == 5.5 and dut.inherited_value == 13);
        assert!(dut.int_length == 3 and dut.real_length == 5);
        ints.payload[2] = 9; reals.payload[4] = 6.5; inherited.payload[1] = 17;
        await 1ns;
        assert!(dut.int_value == 9 and dut.real_value == 6.5 and dut.inherited_value == 17);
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
        assert!(
            compilation.succeeded(),
            "{}\n{:?}\nretained: {}\nwidthless process values: {:#?}",
            compilation.render_diagnostics(),
            compilation.failure,
            directory.display(),
            compilation.design.as_ref().map(|design| {
                design
                    .process_ir
                    .values
                    .iter()
                    .enumerate()
                    .filter(|(_, value)| value.bit_width.is_none())
                    .map(|(index, value)| (index, value, &design.process_ir.value_layouts[index]))
                    .collect::<Vec<_>>()
            })
        );
        let design = compilation.design.as_ref().unwrap();
        for (name, length, element) in [
            ("ints", 3, siox::types::Ty::Integer),
            ("reals", 5, siox::types::Ty::Real),
            ("inherited", 2, siox::types::Ty::Integer),
        ] {
            let storage = design
                .process_ir
                .storages
                .iter()
                .find(|storage| storage.name == name)
                .unwrap();
            let Some(siox::types::Ty::Named(_, Some(arguments))) = &storage.ty else {
                panic!("{name} lost its declared application: {:?}", storage.ty);
            };
            assert_eq!(arguments.len(), 2, "{name}");
            assert_eq!(arguments[0].1, siox::types::TypeArgument::Type(element));
            assert!(matches!(
                arguments[1].1,
                siox::types::TypeArgument::Value(Some(_))
            ));
            let siox::ir::LayoutKind::Struct { fields, .. } =
                &storage.layout.as_ref().unwrap().kind
            else {
                panic!("{name} is not a record");
            };
            let payload = fields.iter().find(|field| field.name == "payload").unwrap();
            let siox::ir::LayoutKind::Array { range, .. } = &payload.layout.kind else {
                panic!("{name}.payload is not an array");
            };
            assert_eq!(range.and_then(|range| range.len()), Some(length), "{name}");
        }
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
        let waveform = std::fs::read(waveform).unwrap();
        if let Some(reference) = &reference {
            assert_eq!(&waveform, reference, "ordinary/debug waveform parity");
        } else {
            reference = Some(waveform);
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

//! What a hardware process costs in machine code beyond its own work.
//!
//! An audit of 1,419 corpus processes found fixed costs that LLVM could not
//! remove, because the emitted code hid the facts it needed: a dispatch on
//! the resume block of a process that never suspends. A copy `q = s` was ten
//! instructions, four of them that dispatch.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> siox::ir::Design {
    let directory = std::env::temp_dir().join(format!("siox_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(directory.join(format!("{name}.siox")), source),
            Emit::Ir,
        )
        .with_output(directory.join(name)),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    compilation.design.expect("digital IR")
}

/// The LLVM IR each process function is handed to LLVM as, by process id.
fn process_ir(name: &str, source: &str) -> Vec<String> {
    let ir = siox::llvm::emit_module_ir(&compile(name, source)).unwrap();
    let mut processes = Vec::new();
    for id in 0.. {
        let Some(start) = ir.find(&format!("define internal i8 @sx.process.{id}(")) else {
            break;
        };
        let body = &ir[start..];
        processes.push(body[..body.find("\n}").unwrap()].to_string());
    }
    assert!(!processes.is_empty(), "no process in\n{ir}");
    processes
}

/// The instructions of one function's LLVM IR.
fn instructions(function: &str) -> usize {
    function
        .lines()
        .filter(|line| line.starts_with("  "))
        .count()
}

/// The machine instructions of each process function, by process id.
fn process_code(name: &str, source: &str) -> Vec<Vec<String>> {
    let assembly = siox::llvm::emit_assembly(&compile(name, source)).unwrap();
    let mut processes = Vec::new();
    for id in 0.. {
        let Some(start) = assembly.find(&format!("\nsx.process.{id}:")) else {
            break;
        };
        let body = &assembly[start + 1..];
        let body = &body[..body.find(".Lfunc_end").unwrap_or(body.len())];
        processes.push(
            body.lines()
                .filter_map(|line| line.strip_prefix('\t'))
                .map(|line| line.split('#').next().unwrap_or("").trim())
                .filter(|line| !line.is_empty() && !line.starts_with('.'))
                .map(str::to_string)
                .collect(),
        );
    }
    assert!(!processes.is_empty(), "no process in\n{assembly}");
    processes
}

const COPY: &str = "module copy;\n\
    use std::bits::unsigned;\n\
    entity E { s: unsigned<8> in, q: unsigned<8> out }\n\
    impl E { q = s; }\n";

/// A copy loads its input and stages it: no dispatch on a resume block
/// that only ever names the entry, and no exit for a failure it cannot have.
#[test]
fn a_copy_has_no_dispatch() {
    let ir = &process_ir("copy_ir", COPY)[0];
    assert!(!ir.contains("switch"), "{ir}");
    assert!(!ir.contains("runtime.failed"), "{ir}");
    assert!(instructions(ir) <= 5, "{ir}");
    let code = process_code("copy", COPY);
    let copy = &code[0];
    assert!(copy.len() <= 5, "a copy takes {}: {copy:#?}", copy.len());
    assert!(
        !copy.iter().any(|line| line.contains("%edi")),
        "a copy tests its resume block: {copy:#?}"
    );
}

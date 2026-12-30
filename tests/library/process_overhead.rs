//! What a hardware process costs in machine code beyond its own work.
//!
//! An audit of 1,419 corpus processes found fixed costs that LLVM could not
//! remove, because the emitted code hid the facts it needed: a dispatch on
//! the resume block of a process that never suspends. A copy `q = s` was ten
//! instructions, four of them that dispatch.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> siox::ir::Design {
    let directory = std::env::temp_dir().join(format!(
        "siox_process_overhead_{name}_{}",
        std::process::id()
    ));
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

/// A copy of a value without metavalues, and of a vector, whose codes it
/// copies too: its input starts at all 'U'.
const COPY: &str = "module copy;\n\
    use std::bits::unsigned;\n\
    entity E { s: T in, q: T out }\n\
    impl E { q = s; }\n";

/// A copy loads its input and stages it: no dispatch on a resume block
/// that only ever names the entry, and no exit for a failure it cannot have.
#[test]
fn a_copy_has_no_dispatch() {
    for (name, ty, emitted, [apart, packed]) in [
        ("copy_number", "Char", 5, [16, 18]),
        ("copy_vector", "unsigned<8>", 8, [28, 41]),
    ] {
        let source = COPY.replace(": T", &format!(": {ty}"));
        let ir = &process_ir(&format!("{name}_ir"), &source)[0];
        assert!(!ir.contains("switch"), "{ir}");
        assert!(!ir.contains("runtime.failed"), "{ir}");
        assert!(instructions(ir) <= emitted, "{ir}");
        let code = process_code(name, &source);
        let copy = &code[0];
        // Seven of them put the signal on the list of what is written, which
        // spares the commit a look at every signal, and four more leave it off
        // the list when it is given the value it has, which spares the commit
        // that signal. Where signals share a word, two more take the one it
        // has out of it.
        let most = if cfg!(feature = "bitpack") {
            packed
        } else {
            apart
        };
        assert!(copy.len() <= most, "a copy takes {}: {copy:#?}", copy.len());
        assert!(
            !copy.iter().any(|line| line.contains("%edi")),
            "a copy tests its resume block: {copy:#?}"
        );
    }
}

/// A clocked register of `T`, and the copy that drives its output.
const REGISTER: &str = "module register;\n\
    use std::logic::Logic;\n\
    use std::bits::unsigned;\n\
    entity E { clk: Bit in, d: T in, q: T out }\n\
    impl E {\n\
    \x20   let s: T;\n\
    \x20   reg: process { if clk.rising() { s = d; } }\n\
    \x20   q = s;\n\
    }\n";

/// A process reads a signal where it lies, at its own width: it called the
/// object ABI's `sx_read_word` for an `i64` and cut that down, and LLVM
/// could not see that the bits above the signal were zero. A `Bit`
/// register cost a mask more than an `unsigned<8>` one.
#[test]
fn a_signal_is_read_in_place() {
    let bit = REGISTER.replace(": T", ": Bit");
    let byte = REGISTER.replace(": T", ": unsigned<8>");
    for (name, source) in [("register_bit", &bit), ("register_byte", &byte)] {
        for ir in process_ir(name, source) {
            assert!(!ir.contains("call i64"), "{ir}");
            #[cfg(not(feature = "bitpack"))]
            assert!(!ir.contains("i64"), "{ir}");
        }
    }
    // Each read is a load and a cut to its width (with a shift to its bit
    // where signals share words), the edge test, the branch, and the stage.
    let register = &process_ir("register_bit_ir", &bit)[1];
    assert!(instructions(register) <= 17, "{register}");
    let (bit, byte) = (
        process_code("register_bit_code", &bit),
        process_code("register_byte_code", &byte),
    );
    for (bit, byte) in bit.iter().zip(&byte) {
        assert!(
            bit.len() <= byte.len(),
            "a Bit register takes {}, an unsigned<8> one {}: {bit:#?}",
            bit.len(),
            byte.len()
        );
    }
}

/// A remainder that can fail, read by `levels` nested selections: each
/// selection reads it under its own condition, as std's float helpers do.
fn selected_remainder(levels: usize) -> String {
    let mut source = String::from(
        "module picks;\n\
         use std::bits::unsigned;\n\
         fn low(x: integer, n: integer) -> integer {\n\
         \x20   let r: integer = x % (1 << n);\n\
         \x20   return if r < 0 { r >> 1 } else { r };\n\
         }\n\
         fn pick(x: integer, n: integer, k: integer) -> integer {\n\
         \x20   let r: integer = low(x, n);\n\
         \x20   let v0: integer = 0;\n",
    );
    for level in 1..=levels {
        source.push_str(&format!(
            "    let v{level}: integer = if k == {level} {{ r >> {level} }} else {{ v{} }};\n",
            level - 1
        ));
    }
    source.push_str(&format!(
        "    return v{levels};\n\
         }}\n\
         entity E {{ x: unsigned<8> in, n: unsigned<3> in, k: unsigned<4> in, y: unsigned<8> out }}\n\
         impl E {{ y = unsigned<8>(pick(integer(x), integer(n), integer(k))); }}\n"
    ));
    process_ir(&format!("picks{levels}"), &source).remove(0)
}

/// A value holding a check is built once, whatever selections reach it; its
/// check latches once, under any of them. Keyed by the selection that read
/// it, the remainder was built once per selection (12 times for 4, 36 for
/// 12), and std's float `add_words` was 87,342 instructions, with one
/// `srem` built 1,469 times.
#[test]
fn a_checked_value_is_built_once_under_every_selection() {
    let (few, many) = (selected_remainder(4), selected_remainder(12));
    for ir in [&few, &many] {
        // Once at each width it is read at: `r < 0` and `r >> 1` read it
        // wider. And once for `let r` itself, which runs though no selection
        // may read it.
        assert!(ir.matches(" srem ").count() <= 3, "{ir}");
        assert_eq!(
            ir.matches(" srem ").count(),
            ir.matches("call void @sx.arith.check(").count(),
            "one latch per remainder:\n{ir}"
        );
    }
    let (few, many) = (instructions(&few), instructions(&many));
    assert!(
        many < few + 10 * 8,
        "{few} instructions for 4 selections, {many} for 12"
    );
}

/// A run-time element of an array is stored where it is, not by copying the
/// array: LLVM removed the copy only where nothing could fail in between,
/// and a checked product made such a loop eleven times slower.
#[test]
fn an_element_is_stored_alone() {
    let file = std::env::temp_dir().join(format!("siox_element_{}.siox", std::process::id()));
    std::fs::write(
        &file,
        "module element;\n\
         #[test] entity T {}\n\
         impl T { process { let a: [integer; 256]; let t: integer = 1;\n\
         for r in 1..40 { for i in 0..255 { a[i] = t * i; } t = (t + a[r]) % 1000003; }\n\
         print!(\"{}\", t); } }\n",
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "--emit", "llvm-ir"])
        .arg(&file)
        .output()
        .unwrap();
    std::fs::remove_file(file).unwrap();
    let code = String::from_utf8_lossy(&output.stdout);
    assert!(code.contains("smul.with.overflow"), "{code}");
    assert!(!code.contains("load i16384"), "{code}");
}

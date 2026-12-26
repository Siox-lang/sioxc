#![cfg(feature = "llvm")]

//! The backend builds a `Bool` from the `bool` lang item lowering records,
//! and an `extern "C"` call picks its `double`/`i64` registers by the kernel
//! type a parameter resolves to, never by how the type is spelled.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;

/// Build `input` (with sibling module files) as a test executable, run it,
/// and return its standard output.
fn run(name: &str, files: &[(&str, &str)], input: &str) -> String {
    let directory = std::env::temp_dir().join(format!(
        "siox_kernel_identity_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    for (file, text) in files {
        std::fs::write(directory.join(file), text).unwrap();
    }
    let binary = directory.join("test.bin");
    let compilation = Compiler::new(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/std")))
        .compile(
            CompileRequest::new(
                SourceInput::memory(directory.join("input.siox"), input),
                Emit::TestExecutable,
            )
            .with_output(&binary),
        );
    assert!(
        compilation.succeeded(),
        "{}\n{:?}\nretained artifact: {}",
        compilation.render_diagnostics(),
        compilation.failure,
        directory.display()
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{stdout}\n{}\nretained artifact: {}",
        String::from_utf8_lossy(&output.stderr),
        directory.display()
    );
    std::fs::remove_dir_all(directory).unwrap();
    stdout
}

/// `::ascending` is a core `Bool` in hardware and a testbench while a user
/// `enum Bool` with other variants is imported beside it.
#[test]
fn ascending_is_core_bool_beside_a_user_bool() {
    let out = run(
        "bool",
        &[("u.siox", "module u;\npub enum Bool { Yes, No }\n")],
        r#"module probe;
use u::Bool;
entity Dut { up: Bit out, down: Bit out }
impl Dut {
    let a: [Bit; 0..3] = ['0', '0', '0', '0'];
    let b: [Bit; 3..0] = ['0', '0', '0', '0'];
    up = if a::ascending { '1' } else { '0' };
    down = if b::ascending { '1' } else { '0' };
}
#[test] entity T {}
impl T {
    let up: Bit;
    let down: Bit;
    let d: Dut = { .up = up, .down = down };
    process {
        await 1ns;
        let a: [Bit; 0..3] = ['0', '0', '0', '0'];
        let b: [Bit; 3..0] = ['0', '0', '0', '0'];
        assert!(a::ascending and not b::ascending, "testbench ascending");
        assert!(up == '1' and down == '0', "hardware ascending");
        let mine: Bool = Bool::Yes;
        assert!(mine == Bool::Yes, "user Bool");
        print!("ascending {} {}", a::ascending, b::ascending);
    }
}
"#,
    );
    assert!(out.contains("ascending true false"), "{out}");
}

/// Aliases of the kernel `real`/`integer` cross as `double`/`i64`.
#[test]
fn extern_c_aliases_of_kernel_types_cross_as_kernels() {
    let out = run(
        "alias",
        &[],
        r#"module probe;
type R = real;
type I = integer;
extern "C" {
    fn scalbln(value: R, exponent: I) -> R;
    fn labs(value: I) -> I;
}
entity Dut { v: real in, e: integer in, s: real out, m: integer out }
impl Dut {
    s = scalbln(v, e);
    m = labs(e);
}
#[test] entity T {}
impl T {
    let v: real = 3.0;
    let e: integer = -2;
    let s: real;
    let m: integer;
    let d: Dut = { .v = v, .e = e, .s = s, .m = m };
    process {
        await 1ns;
        assert!(s == 0.75 and m == 2, "hardware alias calls");
        assert!(scalbln(9.0, 3) == 72.0 and labs(-123) == 123, "testbench alias calls");
        print!("alias ok");
    }
}
"#,
    );
    assert!(out.contains("alias ok"), "{out}");
}

/// A user struct named `real` is a 64-bit word to C, not a `double`, in
/// hardware and a testbench. Spelled by leaf, the testbench call passed it
/// as a `double` and the compiler panicked reading its `i64` result.
#[test]
fn extern_c_user_type_named_real_is_not_a_double() {
    let out = run(
        "user_real",
        &[],
        r#"module probe;
#[derive(Eq)]
pub struct real(unsigned<64>);
extern "C" {
    fn labs(value: real) -> real;
}
entity Dut { x: real in, y: real out }
impl Dut {
    y = labs(x);
}
#[test] entity T {}
impl T {
    let x: real = real(x"FFFFFFFFFFFFFFFB");
    let y: real;
    let d: Dut = { .x = x, .y = y };
    process {
        await 1ns;
        let z: real = labs(x);
        assert!(y == real(5), "hardware user real");
        assert!(z == real(5), "testbench user real");
        print!("user real ok");
    }
}
"#,
    );
    assert!(out.contains("user real ok"), "{out}");
}

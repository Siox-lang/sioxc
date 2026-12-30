//! #777: generic trait impls on generic structs. `impl<T> Eq<T> for Box<T>`
//! and `Ord<T>` matched no operand in hardware ("no value named `b`") and
//! compared raw bits in a testbench; a `From` for a type parameter was
//! dropped in silence, and an `Assign` to one (`impl<T> Assign<Box<T>> for T`)
//! had no conversion.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn metadata(name: &str, source: &str) -> String {
    let path = std::env::temp_dir().join(format!("siox_issue_777_{name}.siox"));
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory(path, source),
            Emit::Metadata,
        ))
        .render_diagnostics()
}

#[cfg(feature = "llvm")]
#[test]
fn comparisons_through_a_type_parameter_call_the_impl() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("siox_issue_777_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cmp.siox");
    std::fs::write(&file, COMPARE).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .arg(&file)
        .arg("-o")
        .arg(dir.join("t.bin"))
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(dir.join("t.bin")).output().unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "{out}");
    // Hardware: 5 against 9; testbench: `Pair::eq` reads `lo`.
    assert!(out.contains("tb_peq=true eq=false lt=true"), "{out}");
}

#[cfg(feature = "llvm")]
#[test]
fn into_the_impls_own_parameter_converts() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("siox_issue_777_into_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("into.siox");
    std::fs::write(&file, CONVERT).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .arg(&file)
        .arg("-o")
        .arg(dir.join("t.bin"))
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(dir.join("t.bin")).output().unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "{out}");
    // Hardware `into_out = b` (`b.val = a`, 5) and a testbench `Box` of 42.
    assert!(out.contains("tb_u=42 into_out=5"), "{out}");
}

#[test]
fn conversions_through_a_bare_type_parameter_are_checked() {
    let into = metadata("into", INTO);
    assert!(
        into.contains("cannot initialize Bool with Box without an explicit conversion"),
        "{into}"
    );
    let from = metadata("from", FROM);
    assert!(
        from.contains("cannot implement `From` for a type parameter"),
        "{from}"
    );
}

const COMPARE: &str = r#"module test_generic_impl_bugs;

use std::bits::unsigned;

struct Box<T> {
    pub val: T,
}

impl<T: Eq<T>> Eq<T> for Box<T> {
    fn eq(rhs: T) -> Bool {
        return self.val == rhs;
    }
}

impl<T: Ord<T>> Ord<T> for Box<T> {
    fn lt(rhs: T) -> Bool {
        return self.val < rhs;
    }
    fn le(rhs: T) -> Bool {
        return self.val <= rhs;
    }
}

struct Pair<T> {
    pub hi: T,
    pub lo: T,
}

impl<T: Eq<T>> Eq<T> for Pair<T> {
    fn eq(rhs: T) -> Bool {
        return self.lo == rhs;
    }
}


entity Top {
    a: unsigned<8> in,
    n: unsigned<8> in,
    eq_out: Bool out,
    lt_out: Bool out,
}

impl Top {
    let b: Box<unsigned<8>>;
    b.val = a;
    eq_out = (b == n);   // Bug 1: fails with E-P001: no value named `b` is in scope
    lt_out = (b < n);    // Bug 1: fails with E-P001: no value named `b` is in scope
}

#[test]
entity Tb {}
impl Tb {
    let ha: unsigned<8> = 5; let hn: unsigned<8> = 9;
    let eq: Bool; let lt: Bool;
    let top: Top = { .a = ha, .n = hn, .eq_out = eq, .lt_out = lt };
    process {
        let a: unsigned<8> = 7;
        let tb_p: Pair<unsigned<8>> = Pair<unsigned<8>> { .hi = 1, .lo = a };
        let tb_peq: Bool = (tb_p == a); // Bug 2: evaluates to false (0x0107 == 0x07) instead of calling Pair::eq (true)!
        assert!(tb_peq, "expected Pair::eq to return true");
        await 1ns;
        print!("tb_peq={} eq={} lt={}\n", tb_peq, eq, lt);
    }
}
"#;

const CONVERT: &str = r#"module test_generic_impl_bugs;

use std::bits::unsigned;

struct Box<T> {
    pub val: T,
}

impl<T: Eq<T>> Eq<T> for Box<T> {
    fn eq(rhs: T) -> Bool {
        return self.val == rhs;
    }
}

impl<T: Ord<T>> Ord<T> for Box<T> {
    fn lt(rhs: T) -> Bool {
        return self.val < rhs;
    }
    fn le(rhs: T) -> Bool {
        return self.val <= rhs;
    }
}

struct Pair<T> {
    pub hi: T,
    pub lo: T,
}

impl<T: Eq<T>> Eq<T> for Pair<T> {
    fn eq(rhs: T) -> Bool {
        return self.lo == rhs;
    }
}

impl<T> Assign<Box<T>> for T {
    static fn assign(value: Box<T>) -> T {
        return value.val;
    }
}

entity Top {
    a: unsigned<8> in,
    n: unsigned<8> in,
    eq_out: Bool out,
    lt_out: Bool out,
    into_out: unsigned<8> out,
}

impl Top {
    let b: Box<unsigned<8>>;
    b.val = a;
    eq_out = (b == n);   // Bug 1: fails with E-P001: no value named `b` is in scope
    lt_out = (b < n);    // Bug 1: fails with E-P001: no value named `b` is in scope
    into_out = b;        // Bug 3: fails with E-P003: cannot assign Box to unsigned<8>
}

#[test]
entity Tb {}
impl Tb {
    let ha: unsigned<8> = 5; let hn: unsigned<8> = 9;
    let eq: Bool; let lt: Bool; let into_out: unsigned<8>;
    let top: Top = { .a = ha, .n = hn, .eq_out = eq, .lt_out = lt, .into_out = into_out };
    process {
        let a: unsigned<8> = 7;
        let tb_p: Pair<unsigned<8>> = Pair<unsigned<8>> { .hi = 1, .lo = a };
        let tb_peq: Bool = (tb_p == a); // Bug 2: evaluates to false (0x0107 == 0x07) instead of calling Pair::eq (true)!
        assert!(tb_peq, "expected Pair::eq to return true");
        let tb_b: Box<unsigned<8>> = Box<unsigned<8>> { .val = 42 };
        let tb_u: unsigned<8> = tb_b;
        await 1ns;
        print!("tb_u={} into_out={}\n", tb_u, into_out);
    }
}
"#;

const INTO: &str = r#"module i777e;
use std::bits::unsigned;
struct Box<T> { pub val: T }
impl<T> Assign<Box<T>> for T { static fn assign(value: Box<T>) -> T { return value.val; } }
#[test] entity Tb {}
impl Tb {
    process {
        let b: Box<unsigned<8>> = Box<unsigned<8>> { .val = 1 };
        let x: Bool = b;
    }
}
"#;

const FROM: &str = r#"module i777c;
use std::bits::unsigned;
struct Box<T> { pub val: T }
impl<T> From<Box<T>> for T {
    static fn from(b: Box<T>) -> T { return b.val; }
}
#[test] entity Tb {}
impl Tb {
    process {
        let b: Box<unsigned<8>> = Box<unsigned<8>> { .val = 3 };
        let u: unsigned<8> = unsigned<8>(b);
    }
}
"#;

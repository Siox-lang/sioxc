//! Reduced replays of siox-tests corpus programs the foundations work broke:
//! each is built with `sioxc --test` and its test binary run.
#![cfg(feature = "llvm")]

use std::process::Command;

fn build_and_run(name: &str, source: &str) {
    let dir = std::env::temp_dir().join(format!("siox_fdn_corpus_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let binary = dir.join(format!("{name}.bin"));
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .arg(&file)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&binary).output().unwrap();
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

/// `protocol_view_traits_test`: one generic `read(bus)` instantiated through
/// two views of each backing struct. The checker's per-call-site method
/// selection was overwritten by each instantiation, so every view called the
/// last-checked view's `read` (a wrong lane, or another struct's `Bit` method
/// and E-P017).
#[test]
fn generic_bodies_dispatch_each_views_own_method() {
    build_and_run(
        "view_dispatch",
        r#"module view_dispatch;
use std::bits::unsigned;
use std::logic::Bit;

trait Readable<T> { fn read() -> T; }

fn read<Bus: Readable, Value>(bus: Bus) -> Value { return bus.read(); }

struct Spi { pub a: unsigned<8>, pub b: unsigned<8> }
view Ctl for Spi { a out, b in }
view Per for Spi { a in, b out }
impl Readable<unsigned<8>> for Spi Ctl { fn read() -> unsigned<8> { return self.b; } }
impl Readable<unsigned<8>> for Spi Per { fn read() -> unsigned<8> { return self.a; } }

struct Line { pub x: Bit, pub y: Bit }
view Lx for Line { x out, y in }
view Ly for Line { x in, y out }
impl Readable<Bit> for Line Lx { fn read() -> Bit { return self.y; } }
impl Readable<Bit> for Line Ly { fn read() -> Bit { return self.x; } }

entity CtlDev { bus: Spi Ctl, tx: unsigned<8> in, rx: unsigned<8> out }
impl CtlDev { bus.a = tx; rx = read(bus); }
entity PerDev { bus: Spi Per, tx: unsigned<8> in, rx: unsigned<8> out }
impl PerDev { bus.b = tx; rx = read(bus); }
entity XDev { bus: Line Lx, tx: Bit in, rx: Bit out }
impl XDev { bus.x = tx; rx = read(bus); }
entity YDev { bus: Line Ly, tx: Bit in, rx: Bit out }
impl YDev { bus.y = tx; rx = read(bus); }

#[test]
entity Tb {}
impl Tb {
    let wire: Spi;
    let line: Line;
    let ctx: unsigned<8>;
    let ptx: unsigned<8>;
    let crx: unsigned<8>;
    let prx: unsigned<8>;
    let xtx: Bit;
    let ytx: Bit;
    let xrx: Bit;
    let yrx: Bit;
    let c: CtlDev = { .bus = wire, .tx = ctx, .rx = crx };
    let p: PerDev = { .bus = wire, .tx = ptx, .rx = prx };
    let x: XDev = { .bus = line, .tx = xtx, .rx = xrx };
    let y: YDev = { .bus = line, .tx = ytx, .rx = yrx };
    ctx = 0xA5;
    ptx = 0x3C;
    xtx = '1';
    ytx = '0';
    await 1ns;
    assert!(crx == 0x3C, "controller reads the peripheral lane");
    assert!(prx == 0xA5, "peripheral reads the controller lane");
    assert!(xrx == '0', "x end reads y");
    assert!(yrx == '1', "y end reads x");
}
"#,
    );
}

/// `qualified_attributes_test`: a sum type's payload (a struct field once
/// desugared) and a port sized by a type attribute. Only `let` types had
/// their attribute reads expanded, so lowering left these fields zero-width
/// ("direct Process IR lowering is incomplete").
#[test]
fn type_attributes_size_struct_fields_payloads_and_ports() {
    build_and_run(
        "field_attributes",
        r#"module field_attributes;
use std::bits::unsigned;

struct Meter { pub value: integer }
impl Meter { pub attr width: integer = 8; }

struct Held { pub v: unsigned<Meter::width> }
enum Packet { Empty, Value(unsigned<Meter::width>) }

entity Inc { a: unsigned<Meter::width> in, b: unsigned<Meter::width> out }
impl Inc { b = a + 1; }

#[test]
entity Tb {}
impl Tb {
    let a: unsigned<8>;
    let b: unsigned<8>;
    let inc: Inc = { .a = a, .b = b };
    checks: process {
        let held: Held = Held { .v = 7 };
        assert!(held.v == 7, "attribute-sized field");
        let packet: Packet = Packet::Value(9);
        match packet {
            Packet::Empty => { assert!(false, "expected payload"); }
            Packet::Value(value) => { assert!(value == 9, "attribute-sized payload"); }
        }
        a = 0xFE;
        await 1ns;
        assert!(b == 0xFF, "attribute-sized ports");
        finish();
    }
}
"#,
    );
}

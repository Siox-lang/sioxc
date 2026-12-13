//! #424, #470: a `Vec` of composite elements (structs of any width,
//! tuples, fixed arrays). Each element was read as one 64-bit word, and a
//! pushed struct could not be emitted: field reads, element copies,
//! iteration and writes all failed.

#![cfg(feature = "llvm")]

use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir =
        std::env::temp_dir().join(format!("siox_vec_composite_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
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
        "{name}: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(dir.join("t.bin")).output().unwrap();
    let out = String::from_utf8_lossy(&run.stdout).to_string();
    assert!(run.status.success(), "{name}: {out}");
    out
}

#[test]
fn a_vec_of_structs_reads_writes_and_iterates() {
    let out = run("structs", STRUCTS);
    assert!(out.contains("x1=3 p=1 2 sum=10 px=9 len=2 b=6"), "{out}");
}

#[test]
fn a_vec_of_tuples_or_fixed_arrays_reads_its_elements() {
    let out = run("tuples", TUPLES);
    assert!(out.contains("t=1 2 a=2 e=8"), "{out}");
}

const STRUCTS: &str = r#"module vp;
use std::vec::Vec;
use std::bits::unsigned;
struct Point { pub x: integer, pub y: integer }
struct Byte2 { pub a: unsigned<8>, pub b: unsigned<8> }
#[test] entity Tb {}
impl Tb {
    process {
        let pts: Vec<Point>;
        pts.push(Point { .x = 1, .y = 2 });
        pts.push(Point { .x = 3, .y = 4 });
        let x1: integer = pts[1].x;
        let p: Point = pts[0];
        let sum: integer = 0;
        for q in pts { sum = sum + q.x + q.y; }
        pts[0].x = 9;
        let bs: Vec<Byte2>;
        bs.push(Byte2 { .a = 5, .b = 6 });
        let b: unsigned<8> = bs[0].b;
        print!("x1={} p={} {} sum={} px={} len={} b={}\n", x1, p.x, p.y, sum, pts[0].x, pts.len(), b);
    }
}
"#;

const TUPLES: &str = r#"module vp2;
use std::vec::Vec;
#[test] entity Tb {}
impl Tb {
    process {
        let ts: Vec<(integer, integer)>;
        ts.push((1, 2));
        let t: (integer, integer) = ts[0];
        let a: integer = ts[0].1;
        let arr: Vec<[integer; 2]>;
        arr.push([7, 8]);
        let e: integer = arr[0][1];
        print!("t={} {} a={} e={}\n", t.0, t.1, a, e);
    }
}
"#;

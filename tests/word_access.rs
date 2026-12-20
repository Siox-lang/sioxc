//! An element at a run-time position of a wide value is read and written a
//! 64-bit word at a time (step 5 of `docs/proposals/packed-storage.md`): only
//! the word that holds it, and the next when it can reach into that one.
//!
//! Both engines read and write element `i` of an `unsigned<W>` and a
//! `[Logic; W]` holding every metavalue, at positions on both sides of each
//! word boundary, as a combinational and a clocked process; three-bit
//! elements of a `[unsigned<3>; N]`, which straddle words; and two bits of
//! `a >> s` for amounts inside, at and past the width, which read `'0'`
//! there. Each must agree with the other and with the values written, and
//! no other element may change.
//!
//! In hardware a read of one element of 1,024 shifted the whole `i1024` and
//! its `i3072` companion down, and a write shifted a mask and the part up:
//! some 300 instructions a read and 1,000 a write once LLVM had split the
//! shifts into words. The emitted processes must have no such shift.
#![cfg(feature = "llvm")]

use std::fmt::Write as _;

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

const CODES: &[u8] = b"01XZUWLH-";

fn a_code(k: u32) -> char {
    char::from(CODES[((k * 5 + 3) % 9) as usize])
}

fn c_code(k: u32) -> char {
    char::from(CODES[((k * 7 + 1) % 9) as usize])
}

fn d_value(k: u32) -> u32 {
    (k * 5 + 2) % 8
}

/// Compile on a thread with the stack `sioxc` has: a 1,024-element program
/// takes more than a test thread's 2 MiB in a debug build.
fn compile(request: CompileRequest) -> siox::compiler::Compilation {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(request))
        .unwrap()
        .join()
        .unwrap()
}

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_word_access_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join(name);
    let compilation = compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The program for `width` elements and `short` three-bit ones, and the lines
/// it must print.
fn program(width: u32, short: u32) -> (String, Vec<String>) {
    let (last, short_last) = (width - 1, short - 1);
    let positions = |list: &[u32], end: u32| {
        let mut list: Vec<u32> = list.iter().copied().filter(|p| *p < end).collect();
        list.sort_unstable();
        list.dedup();
        list
    };
    let mut steps = String::new();
    let mut expected = Vec::new();
    for (n, p) in positions(
        &[0, 1, 31, 62, 63, 64, 65, width / 2, width - 2, last],
        width,
    )
    .into_iter()
    .enumerate()
    {
        let n = n as u32;
        let pick = |from: u32, old: char| {
            let code = char::from(CODES[(from % 9) as usize]);
            match code == old {
                true => char::from(CODES[((from + 1) % 9) as usize]),
                false => code,
            }
        };
        let (v, w) = (pick(n * 4 + 5, a_code(p)), pick(n * 4 + 7, c_code(p)));
        let (lo, hi) = (p.saturating_sub(1), (p + 1).min(last));
        writeln!(
            steps,
            "        i = {p}; v = '{v}'; w = '{w}'; await 1ns; clk = '1'; await 1ns; clk = '0'; await 1ns;\n\
             \x20       j = {p};\n\
             \x20       la = a[j]; lc = c[j]; ya = a; ya[j] = v; yc = c; yc[j] = w;\n\
             \x20       print!(\"|w{p} TB {{}} {{}} {{}} {{}} {{}} {{}} {{}} {{}}\\n\", la, lc, ya[{lo}], ya[{p}], ya[{hi}], yc[{lo}], yc[{p}], yc[{hi}]);\n\
             \x20       print!(\"|w{p} HW {{}} {{}} {{}} {{}} {{}} {{}} {{}} {{}}\\n\", e.qa, e.qc, e.ya[{lo}], e.ya[{p}], e.ya[{hi}], e.yc[{lo}], e.yc[{p}], e.yc[{hi}]);\n\
             \x20       print!(\"|w{p} RG {{}} {{}} {{}}\\n\", e.ra[{lo}], e.ra[{p}], e.ra[{hi}]);\n\
             \x20       n = 0; m = 0; r = 0;\n\
             \x20       for k in 0..{last} {{ if e.ya[k] != ya[k] {{ n = n + 1; }} if e.yc[k] != yc[k] {{ n = n + 1; }} if ya[k] != a[k] {{ m = m + 1; }} if e.ra[k] != ya[k] {{ r = r + 1; }} }}\n\
             \x20       print!(\"|w{p} SAME {{}} {{}} {{}}\\n\", n, m, r);"
        )
        .unwrap();
        let at = |k: u32, code: fn(u32) -> char, new: char| match k == p {
            true => new,
            false => code(k),
        };
        let values = format!(
            "'{}' '{}' '{}' '{}' '{}' '{}' '{}' '{}'",
            a_code(p),
            c_code(p),
            at(lo, a_code, v),
            v,
            at(hi, a_code, v),
            at(lo, c_code, w),
            w,
            at(hi, c_code, w)
        );
        expected.push(format!("|w{p} TB {values}"));
        expected.push(format!("|w{p} HW {values}"));
        expected.push(format!(
            "|w{p} RG '{}' '{v}' '{}'",
            at(lo, a_code, v),
            at(hi, a_code, v)
        ));
        expected.push(format!("|w{p} SAME 0 1 0"));
    }
    for p in positions(&[0, 1, 20, 21, 22, 42, short - 2, short_last], short) {
        let x = (d_value(p) + 3) % 8;
        let (lo, hi) = (p.saturating_sub(1), (p + 1).min(short_last));
        writeln!(
            steps,
            "        h = {p}; x = {x}; await 1ns;\n\
             \x20       g = {p};\n\
             \x20       ld = d[g]; yd = d; yd[g] = x;\n\
             \x20       print!(\"|d{p} TB {{}} {{}} {{}} {{}}\\n\", ld, yd[{lo}], yd[{p}], yd[{hi}]);\n\
             \x20       print!(\"|d{p} HW {{}} {{}} {{}} {{}}\\n\", e.qd, e.yd[{lo}], e.yd[{p}], e.yd[{hi}]);"
        )
        .unwrap();
        let at = |k: u32| if k == p { x } else { d_value(k) };
        let values = format!("{} {} {x} {}", d_value(p), at(lo), at(hi));
        expected.push(format!("|d{p} TB {values}"));
        expected.push(format!("|d{p} HW {values}"));
    }
    for s in [0, 1, last, width, width + 3, 2 * width + 70] {
        writeln!(
            steps,
            "        s = {s}; await 1ns;\n\
             \x20       print!(\"|s{s} {{}} {{}}\\n\", e.qs0, e.qs1);"
        )
        .unwrap();
        let bit = |k: u32| if k < width { a_code(k) } else { '0' };
        expected.push(format!("|s{s} '{}' '{}'", bit(s), bit(s + 1)));
    }
    let top = 4 * width;
    let source = format!(
        "module words;\n\
         use std::bits::unsigned;\n\
         use std::logic::{{Bit, Logic, ClockLike}};\n\
         entity E {{\n\
         \x20   clk: Bit in, a: unsigned<{width}> in, c: [Logic; {width}] in, d: [unsigned<3>; {short}] in,\n\
         \x20   i: integer<0..{last}> in, h: integer<0..{short_last}> in, s: integer<0..{top}> in,\n\
         \x20   v: Logic in, w: Logic in, x: unsigned<3> in,\n\
         \x20   qa: Logic out, qc: Logic out, qd: unsigned<3> out, qs0: Logic out, qs1: Logic out,\n\
         \x20   ya: unsigned<{width}> out, yc: [Logic; {width}] out, yd: [unsigned<3>; {short}] out,\n\
         \x20   ra: unsigned<{width}> out,\n\
         }}\n\
         impl E {{\n\
         \x20   qa = a[i]; qc = c[i]; qd = d[h];\n\
         \x20   qs0 = (a >> s)[0]; qs1 = (a >> s)[1];\n\
         \x20   process {{ ya = a; ya[i] = v; }}\n\
         \x20   process {{ yc = c; yc[i] = w; }}\n\
         \x20   process {{ yd = d; yd[h] = x; }}\n\
         \x20   process {{ if clk.rising() {{ ra = a; ra[i] = v; }} }}\n\
         }}\n\
         #[test] entity T {{}}\n\
         impl T {{\n\
         \x20   let clk: Bit; let a: unsigned<{width}>; let c: [Logic; {width}]; let d: [unsigned<3>; {short}];\n\
         \x20   let i: integer<0..{last}>; let h: integer<0..{short_last}>; let s: integer<0..{top}>;\n\
         \x20   let v: Logic; let w: Logic; let x: unsigned<3>;\n\
         \x20   let e: E = {{ .clk = clk, .a = a, .c = c, .d = d, .i = i, .h = h, .s = s, .v = v, .w = w, .x = x }};\n\
         \x20   check: process {{\n\
         \x20       let codes: [Logic; 9] = \"01XZUWLH-\";\n\
         \x20       let j: integer<0..{last}> = 0; let g: integer<0..{short_last}> = 0;\n\
         \x20       let la: Logic; let lc: Logic; let ld: unsigned<3>;\n\
         \x20       let ya: unsigned<{width}>; let yc: [Logic; {width}]; let yd: [unsigned<3>; {short}];\n\
         \x20       let n: integer = 0; let m: integer = 0; let r: integer = 0;\n\
         \x20       for k in 0..{last} {{ a[k] = codes[(k * 5 + 3) % 9]; c[k] = codes[(k * 7 + 1) % 9]; }}\n\
         \x20       for k in 0..{short_last} {{ d[k] = (k * 5 + 2) % 8; }}\n\
         \x20       await 1ns;\n\
         {steps}\
         \x20   }}\n\
         }}\n"
    );
    (source, expected)
}

fn check(width: u32, short: u32) {
    let (source, expected) = program(width, short);
    let report = run(&format!("w{width}"), &source);
    let missing: Vec<_> = expected
        .iter()
        .filter(|line| !report.lines().any(|got| got == line.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "width {width}: missing {missing:#?}\n{report}"
    );
}

/// Within a word, at it, and one past: the narrow paths.
#[test]
fn elements_of_one_and_two_words() {
    check(63, 21);
    check(64, 22);
    check(65, 23);
}

/// Two words, whole and not: the widest values kept whole.
#[test]
fn elements_of_up_to_two_words() {
    check(127, 43);
    check(128, 43);
}

/// Wider values, whose words are read and written one at a time; 200 bits end
/// inside a word.
#[test]
fn elements_of_wide_values() {
    check(200, 70);
    check(1024, 100);
}

/// The LLVM IR of each hardware process of `body` over `width` elements.
fn processes(width: u32, body: &str) -> Vec<String> {
    processes_as(width, body, true)
}

/// As [`processes`], with `processes` false the evaluator's driver graph,
/// kept for comparison: a procedural element write stages a masked whole
/// value, not yet its word.
fn processes_as(width: u32, body: &str, processes: bool) -> Vec<String> {
    let last = width - 1;
    let source = format!(
        "module words;\n\
         use std::bits::unsigned;\n\
         use std::logic::Logic;\n\
         entity E {{ i: integer<0..{last}> in, v: Logic in, a: unsigned<{width}> in, \
         c: [Logic; {width}] in, y: unsigned<{width}> out, z: [Logic; {width}] out, \
         q: Logic out, r: Logic out }}\n\
         impl E {{ {body} }}\n"
    );
    let name = format!("emitted{width}");
    let dir = std::env::temp_dir().join(format!("siox_word_access_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), &source),
            Emit::Ir,
        )
        .with_output(dir.join(&name))
        .with_hardware_processes(processes),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let ir = siox::llvm::emit_module_ir(&compilation.design.expect("digital IR")).unwrap();
    let mut processes = Vec::new();
    let mut current: Option<String> = None;
    for line in ir.lines() {
        if line.starts_with("define")
            && line.contains("@sx.process.")
            && !line.contains("@sx.process.stage")
        {
            current = Some(String::new());
        } else if line.starts_with('}') {
            processes.extend(current.take());
        } else if let Some(process) = current.as_mut() {
            process.push_str(line);
            process.push('\n');
        }
    }
    assert!(!processes.is_empty(), "{ir}");
    processes
}

fn instructions(process: &str) -> usize {
    process
        .lines()
        .filter(|line| line.starts_with("  "))
        .count()
}

/// A shift of a value wider than two words by an amount known only at run
/// time.
fn wide_shifts(process: &str) -> Vec<&str> {
    process
        .lines()
        .filter(|line| {
            let mut words = line
                .split_whitespace()
                .skip_while(|word| *word != "=")
                .skip(1);
            let operation = words.next().unwrap_or_default();
            let width = words.find_map(|ty| ty.strip_prefix('i')?.parse::<u32>().ok());
            let amount = line.rsplit(", ").next().unwrap_or_default();
            ["shl", "lshr", "ashr"].contains(&operation)
                && width.is_some_and(|width| width > 128)
                && amount.starts_with('%')
        })
        .collect()
}

/// Reading element `i` of a 1,024-bit vector and of its metavalues costs what
/// it costs of 64 bits: a word of each.
#[test]
fn a_run_time_element_reads_only_its_words() {
    let body = "q = a[i]; r = c[i];";
    let count = |width| {
        processes(width, body)
            .iter()
            .map(|p| instructions(p))
            .sum::<usize>()
    };
    let (few, many) = (count(64), count(1024));
    assert!(
        many <= few + 16,
        "{few} instructions for 64 elements, {many} for 1,024"
    );
    for process in processes(1024, body) {
        assert!(wide_shifts(&process).is_empty(), "{process}");
    }
}

/// Writing element `i` changes one word of each plane: no mask or part is
/// shifted across the whole vector.
#[test]
fn a_run_time_element_writes_only_its_words() {
    let body = "process { y = a; y[i] = v; } process { z = c; z[i] = v; }";
    for process in processes(1024, body) {
        assert!(wide_shifts(&process).is_empty(), "{process}");
    }
}

/// A value written whole and then at element `i` is staged whole once and
/// then the words that changed: one a plane of an `unsigned`, one of the
/// codes of a `[Logic; N]`. Building the changed value moved all of it
/// through the stack at a word chosen at run time.
#[test]
fn a_run_time_element_write_stages_only_its_word() {
    let body = "process { y = a; y[i] = v; } process { z = c; z[i] = v; }";
    let writers = processes_as(1024, body, false)
        .into_iter()
        .filter(|process| process.contains("call void @sx.process.stage."))
        .collect::<Vec<_>>();
    assert_eq!(writers.len(), 2, "{writers:#?}");
    for process in writers {
        let words = process.matches("call void @sx.process.stage.word.").count();
        let mut wholes = process
            .lines()
            .filter_map(|line| line.split("call void @sx.process.stage.").nth(1))
            .filter(|callee| !callee.starts_with("word."))
            .map(|callee| callee.split('(').next().unwrap_or_default())
            .collect::<Vec<_>>();
        let staged = wholes.len();
        wholes.sort_unstable();
        wholes.dedup();
        assert_eq!(
            staged,
            wholes.len(),
            "a signal staged whole twice:\n{process}"
        );
        assert!(
            words >= wholes.len(),
            "{words} words for {} signals:\n{process}",
            wholes.len()
        );
    }
}

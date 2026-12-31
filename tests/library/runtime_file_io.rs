//! Native test fixtures are opened by the generated executable, not `sioxc`.

use std::process::{Command, Output};

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string() + &String::from_utf8_lossy(&output.stderr)
}

#[cfg(feature = "llvm")]
#[test]
fn hardware_conditional_values_and_event_guards_execute_only_active_effects() {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let dir = std::env::temp_dir().join(format!("siox_hardware_effect_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join("effects");
    let source = r#"
module hardware_effect;
extern "C" { fn putchar(value: integer) -> integer; }
entity Dut { enabled: Bool in, clock: Bit in, choice: integer in,
    selected: integer out, matched: integer out, event_result: integer out }
impl Dut {
    selected = if enabled { putchar(65) + 1 } else { 7 };
    matched = match choice { 0 => 9, 1 => putchar(66), _ => putchar(81) };
    if clock.rising() {
        if putchar(67) == 67 { event_result = 12; }
    }
}
#[test] entity T {}
impl T {
    let enabled: Bool = false;
    let clock: Bit = '0';
    let choice: integer = 0;
    let selected: integer;
    let matched: integer;
    let event_result: integer;
    let dut: Dut = { .enabled = enabled, .clock = clock, .choice = choice,
        .selected = selected, .matched = matched, .event_result = event_result };
    process {
        await 1ns;
        assert!(selected == 7 and matched == 9, "inactive branches retain values");
        print!("[activate]");
        enabled = true;
        choice = 1;
        clock = '1';
        await 1ns;
        assert!(selected == 66 and matched == 66 and event_result == 12, "active effects retain values");
    }
}
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("effects.siox"), source),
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
    let run = Command::new(&binary).output().unwrap();
    let report = text(&run);
    assert!(run.status.success(), "{report}");
    let (before, after) = report.split_once("[activate]").expect("activation marker");
    assert!(
        !before.contains(['A', 'B', 'C', 'Q']),
        "inactive effect escaped: {report}"
    );
    assert!(
        !after.contains('Q'),
        "inactive match default executed: {report}"
    );
    for tag in ['A', 'B', 'C'] {
        assert!(
            after.contains(tag),
            "active foreign effect {tag} missing: {report}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(feature = "llvm")]
#[test]
fn conditional_initializers_execute_only_selected_host_and_foreign_calls() {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let dir = std::env::temp_dir().join(format!("siox_host_branch_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join("host-branch");
    let bytes = dir.join("selected.bin");
    let missing = dir.join("missing.bin");
    let _ = std::fs::remove_file(&bytes);
    let _ = std::fs::remove_file(&missing);
    let source = r#"
        module host_branch;
        extern "C" { fn putchar(value: integer) -> integer; }
        #[test] entity T {}
        impl T {
            let skipped: integer = if true { 7 } else { read<integer>("missing.bin") };
            let selected: integer = if false { read<integer>("missing.bin") } else { read<integer>("selected.bin") };
            let matched: integer = match 2 { 1 => read<integer>("missing.bin"), _ => read<integer>("selected.bin") };
            let tag: integer = if false { putchar(81) } else { putchar(65) };
            process {
                assert!(skipped == 7 and selected == 42 and matched == 42 and tag == 65, "selected effects");
                let local: integer = if true { read<integer>("selected.bin") } else { read<integer>("missing.bin") };
                assert!(local == 42, "process-local selected read");
            }
        }
    "#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("host_branch.siox"), source),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}\n{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    std::fs::write(&bytes, [42]).unwrap();
    let run = Command::new(&binary).output().unwrap();
    let report = text(&run);
    assert!(run.status.success(), "{report}");
    assert!(
        !report.contains('Q'),
        "untaken foreign call escaped: {report}"
    );
    assert_eq!(
        report.matches("Atest").count(),
        1,
        "selected foreign call executes once: {report}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn native_tests_own_and_read_the_current_runtime_files() {
    let dir = std::env::temp_dir().join(format!("siox_runtime_io_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("runtime_io.siox");
    let bytes = dir.join("bytes.bin");
    let wide = dir.join("wide.bin");
    let short = dir.join("short.bin");
    let scalar = dir.join("scalar.bin");
    let integer = dir.join("integer.bin");
    let message = dir.join("message.txt");
    let fixed = dir.join("fixed.txt");
    let hardware = dir.join("hardware.bin");
    let hardware_wide = dir.join("hardware-wide.bin");
    let binary = dir.join("runtime_io_test");
    std::fs::write(
        &source,
        "module runtime_io;\n\
         use std::text::unicode;\n\
         type Text = String;\n\
         entity Rom { data: unsigned<8> out, wide: unsigned<128> out }\n\
         impl Rom {\n\
           let image: [unsigned<8>; 1] = read<unsigned<8>>(\"hardware.bin\");\n\
           let wide_image: unsigned<128> = read<unsigned<128>>(\"hardware-wide.bin\");\n\
           data = image[0];\n\
           wide = wide_image;\n\
         }\n\
         #[test] entity RuntimeIo {}\n\
         impl RuntimeIo {\n\
           let baked: unsigned<8>;\n\
           let baked_wide: unsigned<128>;\n\
           let rom: Rom = { .data = baked, .wide = baked_wide };\n\
           let words: [unsigned<16>; 2] = read<unsigned<16>>(\"bytes.bin\");\n\
           let wide: [unsigned<128>; 1] = read<unsigned<128>>(\"wide.bin\");\n\
           let short: [unsigned<8>; 4..2] = read<unsigned<8>>(\"short.bin\");\n\
           let scalar: unsigned<16> = read<unsigned<16>>(\"scalar.bin\");\n\
           let raw: integer = read<integer>(\"integer.bin\");\n\
           let message: String = read<String>(\"message.txt\");\n\
           let again: String = read<String>(\"message.txt\");\n\
           let alias: Text = read<Text>(\"message.txt\");\n\
           let fixed: [Char; 4] = read<[Char; 4]>(\"fixed.txt\");\n\
           let total: integer = 0;\n\
           for character in message { total = total + unicode(character); await 0ns; }\n\
           await 1ns;\n\
           assert!(baked == 17, \"hardware image remains compile-time data\");\n\
           assert!(baked_wide[63..0] == unsigned<64>(0x0706050403020100), \"hardware wide low word\");\n\
           assert!(baked_wide[127..64] == unsigned<64>(0x0f0e0d0c0b0a0908), \"hardware wide high word\");\n\
           assert!(exists(\"bytes.bin\") and not exists(\"absent.bin\"), \"exists is runtime\");\n\
           assert!(words[0] == 4660, \"first little-endian word\");\n\
           assert!(words[1] == 43981, \"second little-endian word\");\n\
           assert!(wide[0][63..0] == unsigned<64>(0x0706050403020100), \"wide low word\");\n\
           assert!(wide[0][127..64] == unsigned<64>(0x0f0e0d0c0b0a0908), \"wide high word\");\n\
           assert!(short[4] == 90 and short[3] == 0 and short[2] == 0, \"labels and zero-fill\");\n\
           assert!(scalar == 4660, \"scalar construction from binary integer\");\n\
           assert!(raw == 0x0807060504030201, \"read<integer> is raw little-endian binary\");\n\
           assert!(message == \"hé🦀\", \"runtime text: {}\", message);\n\
           assert!(message == again, \"two runtime strings compare by value\");\n\
           assert!(message == alias, \"read type aliases preserve UTF-8 semantics\");\n\
           assert!(message::length == 3, \"Unicode length is code points\");\n\
           assert!(unicode(message[1]) == 233, \"Unicode indexing\");\n\
           assert!(unicode(message[2]) == 129408, \"dynamic array indexing\");\n\
           assert!(total == 129745, \"dynamic string iteration\");\n\
           assert!(unicode(fixed[0]) == 79 and unicode(fixed[1]) == 75, \"fixed runtime text\");\n\
           assert!(unicode(fixed[2]) == 0 and unicode(fixed[3]) == 0, \"fixed text zero-fills\");\n\
         }\n",
    )
    .unwrap();

    // Runtime fixtures do not exist while sioxc builds. The hardware image
    // does: hardware `read` remains an elaboration-time ROM initializer.
    let _ = std::fs::remove_file(&bytes);
    let _ = std::fs::remove_file(&wide);
    let _ = std::fs::remove_file(&short);
    let _ = std::fs::remove_file(&scalar);
    let _ = std::fs::remove_file(&integer);
    let _ = std::fs::remove_file(&message);
    let _ = std::fs::remove_file(&fixed);
    std::fs::write(&hardware, [17]).unwrap();
    std::fs::write(&hardware_wide, (0u8..16).collect::<Vec<_>>()).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(built.status.success(), "build failed:\n{}", text(&built));

    // Files created only after compilation are the values the testbench sees.
    // Mutating the hardware image proves that its original value was baked in.
    std::fs::write(&bytes, [0x34, 0x12, 0xcd, 0xab]).unwrap();
    std::fs::write(&wide, (0u8..16).collect::<Vec<_>>()).unwrap();
    std::fs::write(&short, [90]).unwrap();
    std::fs::write(&scalar, [0x34, 0x12]).unwrap();
    std::fs::write(&integer, [1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
    std::fs::write(&message, "hé🦀").unwrap();
    std::fs::write(&fixed, "OK").unwrap();
    std::fs::write(&hardware, [99]).unwrap();
    let passed = Command::new(&binary).output().unwrap();
    assert!(
        passed.status.success(),
        "runtime read failed:\n{}",
        text(&passed)
    );

    std::fs::remove_file(&message).unwrap();
    let missing = Command::new(&binary).output().unwrap();
    let missing_text = text(&missing);
    assert!(
        !missing.status.success(),
        "missing file passed:\n{missing_text}"
    );
    assert!(
        missing_text.contains("read<String>") && missing_text.contains("message.txt"),
        "missing-file failure was not actionable:\n{missing_text}"
    );

    std::fs::write(&message, "hé🦀").unwrap();
    std::fs::write(&bytes, [1, 2, 3, 4, 5]).unwrap();
    let oversized = Command::new(&binary).output().unwrap();
    let oversized_text = text(&oversized);
    assert!(
        !oversized.status.success(),
        "oversized fixture passed:\n{oversized_text}"
    );
    assert!(
        oversized_text.contains("5 bytes do not fit"),
        "capacity failure was not precise:\n{oversized_text}"
    );

    std::fs::write(&bytes, [0x34, 0x12, 0xcd, 0xab]).unwrap();
    std::fs::write(&message, [0xff, 0xfe]).unwrap();
    let invalid = Command::new(&binary).output().unwrap();
    let invalid_text = text(&invalid);
    assert!(
        !invalid.status.success(),
        "invalid UTF-8 passed:\n{invalid_text}"
    );
    assert!(
        invalid_text.contains("not valid UTF-8"),
        "UTF-8 failure was not precise:\n{invalid_text}"
    );

    std::fs::write(&message, "hé🦀").unwrap();
    std::fs::write(&fixed, "TOO LONG").unwrap();
    let fixed_oversized = Command::new(&binary).output().unwrap();
    let fixed_oversized_text = text(&fixed_oversized);
    assert!(
        !fixed_oversized.status.success(),
        "oversized fixed string passed:\n{fixed_oversized_text}"
    );
    assert!(
        fixed_oversized_text.contains("8 characters do not fit [Char; 4]"),
        "fixed-string capacity failure was not precise:\n{fixed_oversized_text}"
    );
}

#[test]
fn runtime_string_indices_are_checked_against_the_loaded_length() {
    let dir = std::env::temp_dir().join(format!("siox_runtime_text_index_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("runtime_text_index.siox");
    let message = dir.join("message.txt");
    let binary = dir.join("runtime_text_index_test");
    std::fs::write(
        &source,
        "module runtime_text_index;\n\
         use std::text::unicode;\n\
         #[test] entity RuntimeTextIndex {}\n\
         impl RuntimeTextIndex {\n\
         \x20   let message: String = read<String>(\"message.txt\");\n\
         \x20   assert!(unicode(message[9]) == 0, \"unreachable fallback\");\n\
         }\n",
    )
    .unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(built.status.success(), "build failed:\n{}", text(&built));
    std::fs::write(&message, "abc").unwrap();
    let failed = Command::new(&binary).output().unwrap();
    let output = text(&failed);
    assert!(
        !failed.status.success(),
        "invalid string index passed:\n{output}"
    );
    assert!(
        output.contains("index 9 is outside declared range 0..2")
            && output.contains("runtime_text_index.siox:6:29"),
        "runtime string failure was not actionable:\n{output}"
    );
}

/// A testbench path may be computed: a string local, an element of a
/// string array, or a string read from a fixture. Each resolves against the
/// source directory as a literal does, whatever directory the test runs in.
#[cfg(feature = "llvm")]
#[test]
fn computed_paths_resolve_against_the_source_directory() {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let dir = std::env::temp_dir().join(format!("siox_computed_paths_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("word.bin"), 42u64.to_le_bytes()).unwrap();
    std::fs::write(dir.join("wore.bin"), 7u64.to_le_bytes()).unwrap();
    std::fs::write(dir.join("list.txt"), "wore.bin").unwrap();
    let binary = dir.join("paths");
    let source = r#"
module computed_paths;
#[test] entity T {}
impl T {
    check: process {
        let name: String = "word.bin";
        assert!(exists(name), "a string local names a fixture");
        let missing: [Char; 8] = "gone.bin";
        assert!(exists(missing) == false, "a missing computed path is not found");
        let names: [[Char; 8]; 2] = ["word.bin", "wore.bin"];
        let total: integer = 0;
        for fixture in names { total = total + read<integer>(fixture); }
        let listed: String = read<String>("list.txt");
        print!("first={} total={} listed={}\n", read<integer>(name), total, read<integer>(listed));
    }
}
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("paths.siox"), source),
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
    // Run from elsewhere: the paths are the source's, not the caller's.
    let run = Command::new(&binary)
        .current_dir(std::env::temp_dir())
        .output()
        .unwrap();
    let report = text(&run);
    assert!(run.status.success(), "{report}");
    assert!(report.contains("first=42 total=49 listed=7"), "{report}");
}

/// `read<Vec<T>>` loads a whole binary file into a runtime-sized array: as many
/// elements as the file holds, with `'length`, checked indexing, iteration
/// (also across `await`), `[T]` parameters and element writes.
#[cfg(feature = "llvm")]
#[test]
fn runtime_sized_arrays_read_index_iterate_and_check_bounds() {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let dir = std::env::temp_dir().join(format!("siox_runtime_arrays_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let words: Vec<u8> = [1u16, 2, 3, 4, 500]
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    std::fs::write(dir.join("words.bin"), words).unwrap();
    std::fs::write(dir.join("bytes.bin"), [0xff, 0x80, 0x05]).unwrap();
    std::fs::write(dir.join("odd.bin"), [1, 2, 3]).unwrap();
    std::fs::write(dir.join("logic.txt"), "UX01 ZWLH-\n10\n").unwrap();
    std::fs::write(dir.join("bits.txt"), "0110").unwrap();
    std::fs::write(dir.join("bad.txt"), "01q").unwrap();
    let compile = |name: &str, body: &str| {
        let binary = dir.join(name);
        let source = format!(
            "module {name};\nuse std::bits::{{unsigned, signed}};\n\
             fn total(xs: [unsigned<16>]) -> integer {{\n\
                 let sum: integer = 0;\n\
                 for x in xs {{ sum = sum + integer(x); }}\n\
                 return sum;\n\
             }}\n\
             #[test] entity T {{}}\n\
             impl T {{ check: process {{ {body} }} }}\n"
        );
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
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
        text(&Command::new(&binary).output().unwrap())
    };

    let report = compile(
        "arrays",
        "let words: Vec<unsigned<16>> = read<Vec<unsigned<16>>>(\"words.bin\");\n\
         let bytes: Vec<signed<8>> = read<Vec<signed<8>>>(\"bytes.bin\");\n\
         let steps: integer = 0;\n\
         for b in bytes { await 1ns; steps = steps + 1; }\n\
         print!(\"n={} total={} first={} last={} byte={} steps={}\\n\",\n\
             words::length, total(words), words[0], words[4], bytes[0], steps);",
    );
    assert!(
        report.contains("n=5 total=510 first=1 last=500 byte=-1 steps=3"),
        "{report}"
    );

    let report = compile(
        "bounds",
        "let words: Vec<unsigned<16>> = read<Vec<unsigned<16>>>(\"words.bin\");\n\
         let past: unsigned<16> = words[5];\n\
         print!(\"unreachable {}\\n\", past);",
    );
    assert!(
        report.contains("index 5 is outside declared range 0..4"),
        "{report}"
    );
    assert!(!report.contains("unreachable"), "{report}");

    let report = compile(
        "partial",
        "let words: Vec<unsigned<16>> = read<Vec<unsigned<16>>>(\"odd.bin\");\n\
         print!(\"unreachable {}\\n\", words::length);",
    );
    assert!(
        report.contains("3 bytes is not a whole number of 2-byte elements"),
        "{report}"
    );

    // Elements are writable. Arrays are values: an assignment copies, while a
    // parameter writes through to the caller's array as for any parameter.
    let report = compile(
        "writes",
        "let xs: Vec<unsigned<16>> = read<Vec<unsigned<16>>>(\"words.bin\");\n\
         xs[1] = 77;\n\
         let ys: Vec<unsigned<16>> = xs;\n\
         ys[0] = 9;\n\
         let zs: Vec<unsigned<16>> = ys;\n\
         zs = xs;\n\
         zs[2] = 5;\n\
         print!(\"xs={} {} {} ys={} {} {} zs={} {} {}\\n\", \
             xs[0], xs[1], xs[2], ys[0], ys[1], ys[2], zs[0], zs[1], zs[2]);\n\
         let lit: Vec<integer> = [4, 5, 6];\n\
         lit[1] = 50;\n\
         print!(\"total={} lit={} {}\\n\", total(ys), lit::length, lit[1]);\n\
         xs[5] = 1;\n\
         print!(\"unreachable\\n\");",
    );
    assert!(report.contains("xs=1 77 3 ys=9 77 3 zs=1 77 5"), "{report}");
    assert!(report.contains("total=593 lit=3 50"), "{report}");
    assert!(
        report.contains("index 5 is outside declared range 0..4"),
        "{report}"
    );
    assert!(!report.contains("unreachable"), "{report}");

    // An element may be a fixed array: its packed bits, inner index 0 lowest.
    // Writing part of one updates the element; a copy of it stays separate.
    let report = compile(
        "nested",
        "let ns: Vec<[unsigned<8>; 2]> = read<Vec<[unsigned<8>; 2]>>(\"words.bin\");\n\
         ns[1][0] = 7;\n\
         let row: [unsigned<8>; 2] = ns[2];\n\
         row[1] = 9;\n\
         ns[3] = row;\n\
         print!(\"e4={} {} e1={} {} e2={} {} e3={} {}\\n\", ns[4][0], ns[4][1], \
             ns[1][0], ns[1][1], ns[2][0], ns[2][1], ns[3][0], ns[3][1]);\n\
         ns[5][0] = 1;\n\
         print!(\"unreachable\\n\");",
    );
    assert!(report.contains("e4=244 1 e1=7 0 e2=3 0 e3=3 9"), "{report}");
    assert!(
        report.contains("index 5 is outside declared range 0..4"),
        "{report}"
    );

    // `push` grows a runtime array, as a Rust `Vec`: an unset or `[]` one is
    // empty, a parameter pushes onto the caller's, a copy grows on its own.
    let report = compile(
        "growable",
        "let xs: Vec<integer>;\n\
         print!(\"empty={}\\n\", xs::length);\n\
         for i in 1..5 { xs.push(i * i); }\n\
         let ys: Vec<integer> = xs;\n\
         ys.push(99);\n\
         let ws: Vec<unsigned<16>> = [];\n\
         ws.push(3);\n\
         let rs: Vec<unsigned<16>> = read<Vec<unsigned<16>>>(\"words.bin\");\n\
         rs.push(7);\n\
         let big: Vec<integer>;\n\
         for i in 0..99999 { big.push(i); }\n\
         print!(\"xs={} {} ys={} {} ws={} {} rs={} {} big={} {}\\n\", xs::length, xs[4], \
             ys::length, ys[5], ws::length, ws[0], rs::length, rs[5], big::length, big[99999]);\n\
         print!(\"{}\\n\", xs[5]);",
    );
    assert!(report.contains("empty=0"), "{report}");

    assert!(
        report.contains("xs=5 25 ys=6 99 ws=1 3 rs=6 7 big=100000 99999"),
        "{report}"
    );
    assert!(
        report.contains("index 5 is outside declared range 0..4"),
        "{report}"
    );
    assert!(!report.contains("unreachable"), "{report}");
    // `[]` on an unconstrained array nests: `[[integer]]` holds runtime
    // arrays, `string[]` strings. Assigning or pushing copies every level;
    // `rows[i]` is written and grown in place. `[Char; 5]` still fills.
    let report = compile(
        "nested",
        "let rows: Vec<Vec<integer>>;\n\
         let xs: Vec<integer> = [1, 2];\n\
         rows.push(xs);\n\
         xs[0] = 100;\n\
         rows.push(xs);\n\
         rows.push([7]);\n\
         rows[2].push(8);\n\
         rows[0][1] = 20;\n\
         let copy: Vec<Vec<integer>> = rows;\n\
         copy[0][0] = 55;\n\
         let t: integer = 0;\n\
         for row in rows { for x in row { t = t + x; } }\n\
         print!(\"rows={} {} {} r0={} {} r1={} r2={} copy={} t={}\\n\", rows::length, \
             rows[0]::length, rows[2]::length, rows[0][0], rows[0][1], rows[1][0], rows[2][1], \
             copy[0][0], t);\n\
         let names: Vec<String>;\n\
         let s: String = \"abc\";\n\
         names.push(s);\n\
         names.push(\"de\");\n\
         let five: [Char; 5] = \"hello\";\n\
         let unset: String;\n\
         print!(\"names={} [{}] [{}] {} five={} unset=[{}] {}\\n\", names::length, names[0], \
             names[1], names[1]::length, five, unset, unset::length);",
    );
    assert!(
        report.contains("rows=3 2 2 r0=1 20 r1=100 r2=8 copy=55 t=138"),
        "{report}"
    );
    assert!(
        report.contains("names=2 [abc] [de] 2 five=hello unset=[] 0"),
        "{report}"
    );

    // A character enum (`Logic`, `Bit`) reads as text, one element per
    // symbol, whitespace skipped; X/Z values survive writes and pushes.
    let report = compile(
        "symbols",
        "let ls: Vec<Logic> = read<Vec<Logic>>(\"logic.txt\");\n\
         print!(\"n={} {} {} {} {}\\n\", ls::length, ls[0], ls[1], ls[8], ls[10]);\n\
         ls[2] = 'Z';\n\
         ls.push('H');\n\
         let unknown: integer = 0;\n\
         for l in ls { if l == 'X' or l == 'U' { unknown = unknown + 1; } }\n\
         let bs: Vec<Bit> = read<Vec<Bit>>(\"bits.txt\");\n\
         bs[0] = '1';\n\
         let ks: Vec<Logic>;\n\
         ks.push('X');\n\
         print!(\"ls2={} ls11={} unknown={} bs={} {} ks={} and={}\\n\", \
             ls[2], ls[11], unknown, bs[0], bs[3], ks[0], ls[3] and ls[7]);\n\
         let bad: Vec<Logic> = read<Vec<Logic>>(\"bad.txt\");\n\
         print!(\"unreachable\\n\");",
    );
    assert!(report.contains("n=11 'U' 'X' '-' '0'"), "{report}");
    assert!(
        report.contains("ls2='Z' ls11='H' unknown=2 bs='1' '0' ks='X' and='1'"),
        "{report}"
    );
    assert!(
        report.contains("'q' at byte 3 is not one of \"01ZXUWLH-\""),
        "{report}"
    );
    assert!(!report.contains("unreachable"), "{report}");
}

/// Elements wider than a word (`[unsigned<128>]`, `[unsigned<72>]`) come
/// through a word buffer: indexing, iteration and bounds behave as for narrow
/// elements.
#[cfg(feature = "llvm")]
#[test]
fn runtime_arrays_hold_elements_wider_than_a_word() {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let dir = std::env::temp_dir().join(format!("siox_wide_arrays_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut wide = Vec::new();
    for value in [(1u128 << 100) | 5, 7, u128::MAX >> 1] {
        wide.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(dir.join("w128.bin"), wide).unwrap();
    let mut odd = Vec::new();
    for value in [(0xABu128 << 64) | 0x0102_0304_0506_0708, 3] {
        odd.extend_from_slice(&value.to_le_bytes()[..9]);
    }
    std::fs::write(dir.join("w72.bin"), odd).unwrap();
    let binary = dir.join("wide");
    let source = "module wide;\nuse std::bits::unsigned;\n#[test] entity T {}\n\
        impl T { check: process {\n\
            let xs: Vec<unsigned<128>> = read<Vec<unsigned<128>>>(\"w128.bin\");\n\
            let ys: Vec<unsigned<72>> = read<Vec<unsigned<72>>>(\"w72.bin\");\n\
            let count: integer = 0;\n\
            for x in xs { if x != 0 { count = count + 1; } }\n\
            print!(\"n={} first={} last={:x} y0={:x} count={}\\n\", \
                xs::length, xs[0], xs[2], ys[0], count);\n\
            let one: unsigned<128> = 1;\n\
            xs[1] = one << 120;\n\
            print!(\"stored={}\\n\", xs[1] >> 120);\n\
            let past: unsigned<128> = xs[3];\n\
            print!(\"unreachable {}\\n\", past);\n\
        } }\n";
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("wide.siox"), source),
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
    let report = text(&Command::new(&binary).output().unwrap());
    let expected = format!(
        "n=3 first={} last={:x} y0=ab0102030405060708 count=3",
        (1u128 << 100) | 5,
        u128::MAX >> 1
    );
    assert!(report.contains(&expected), "{report}");
    assert!(report.contains("stored=1"), "{report}");
    assert!(
        report.contains("index 3 is outside declared range 0..2"),
        "{report}"
    );
    assert!(!report.contains("unreachable"), "{report}");
}

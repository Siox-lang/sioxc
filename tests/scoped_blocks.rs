//! Scoped blocks in implementations (docs/proposals/scoped-blocks.md):
//! `label: { … }` and `{ … }` group members under a scope of their own,
//! flattened right after macro expansion. A labelled block's members are
//! named by its path (`counter.n`), which is also their waveform scope.
//! Every member is private to its block, as a process's locals are.

use std::process::Command;

fn sioxc(name: &str, source: &str, args: &[&str]) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_blocks_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(args)
        .arg(&file)
        .current_dir(&dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    (output.status.success(), text, dir)
}

/// The proposal's example: a register private to its block, a nested block,
/// an unlabelled block, and shared values declared outside and driven inside.
#[cfg(feature = "llvm")]
#[test]
fn scoped_blocks_flatten_into_their_implementation() {
    let (ok, text, dir) = sioxc("run", GOOD, &["--test", "-o", "blocks.bin"]);
    assert!(ok, "{text}");
    assert!(!text.contains("warning"), "{text}");
    let run = Command::new(dir.join("blocks.bin"))
        .args(["-o", "blocks.vcd"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&run.stdout).to_string() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{text}");
    assert!(text.contains("scoped blocks done"), "{text}");
    // The label is a waveform scope.
    let vcd = std::fs::read_to_string(dir.join("blocks.vcd")).unwrap();
    assert!(vcd.contains("$scope module counter $end"), "{vcd}");
    assert!(vcd.contains("$scope module inner $end"), "{vcd}");
}

/// Shadowing, a type-level member, a collision between unlabelled blocks,
/// and private access by bare name and through the label, each once.
#[test]
fn block_scoping_is_checked() {
    let (ok, text, _) = sioxc("bad", BAD, &["--emit", "metadata"]);
    assert!(!ok, "{text}");
    for message in [
        "`shared` is already visible from an enclosing scope",
        "`n` is already visible from an enclosing scope",
        "a scoped block holds signals, instances and processes",
        "`x` is declared twice in this implementation",
        "`n` is private to block `counter`",
        "`counter.n` is private to its block",
    ] {
        assert_eq!(text.matches(message).count(), 1, "`{message}`:\n{text}");
    }
    assert!(!text.contains("unknown value"), "reported twice:\n{text}");
}

/// A signal is private to its scope: `pub let` is rejected at the root and
/// in a block alike.
#[test]
fn pub_let_is_rejected() {
    let (ok, text, _) = sioxc(
        "root",
        "module m;\nentity R { y: Bit out }\nimpl R {\n    pub let top: Bit;\n    \
         blk: { pub let inner: Bit; }\n    y = top;\n}\n",
        &["--emit", "metadata"],
    );
    assert!(!ok, "{text}");
    assert_eq!(
        text.matches("a signal cannot be `pub`: it is private to its scope")
            .count(),
        2,
        "{text}"
    );
}

const GOOD: &str = r#"module probe;

entity Cpu { clk: Bit in, count: unsigned<8> out, overflow: Bit out, deep: unsigned<8> out,
             flag: Bit out }

impl Cpu {
    let wrapped: Bit = '0';                // shared: declared outside, driven inside
    let twice: unsigned<8>;

    counter: {
        let n: unsigned<8> = 250;          // a register, private to the block

        step: process {
            if clk.rising() {
                n = n + 1;
                wrapped = if n == 255 { '1' } else { '0' };
            }
        }

        count = n;                         // outer names are visible inside

        inner: {
            let doubled: unsigned<8>;
            doubled = n + n;               // the enclosing block's n
            twice = doubled;
        }
        deep = twice;
    }

    {
        let hold: Bit;                     // private to an unlabelled block
        hold = wrapped;
        flag = hold;
    }

    overflow = wrapped;
}

#[test]
entity T {}

impl T {
    let clk: Bit;
    let count: unsigned<8>;
    let overflow: Bit;
    let deep: unsigned<8>;
    let flag: Bit;
    let cpu: Cpu = { .clk = clk, .count = count, .overflow = overflow, .deep = deep, .flag = flag };
    clock: process { clk = not clk after 5ns; }
    check: process {
        for i in 0..4 { await clk.rising(); }
        await 1ns;
        print!("count={} overflow={} deep={} flag={}", count, overflow, deep, flag);
        assert!(count == 255, "the block's register counted 250 -> 255");
        assert!(deep == 254, "inner.doubled is 255 + 255, wrapped to 8 bits");
        await clk.rising(); await 1ns;
        assert!(overflow == '1', "wrapped, driven inside counter");
        assert!(flag == '1', "through an unlabelled block's private hold");
        print!("scoped blocks done");
    }
}
"#;

const BAD: &str = r#"module probe;

entity Leaf { a: Bit in, y: Bit out }
impl Leaf { y = a; }

entity Bad { clk: Bit in, o: Bit out, p: Bit out, q: Bit out, r: Bit out }

impl Bad {
    let shared: Bit;

    counter: {
        let n: Bit;
        let shared: Bit;                   // shadows the root's `shared`
        let uart: Leaf = { .a = clk, .y = r };
        fn helper() -> Bit { return '0'; } // type-level member in a block
        p: process { let n: Bit = '0'; }   // a process local hides `n`
    }

    { let x: Bit; x = '1'; }
    { let x: Bit; x = '0'; }               // collides in the shared namespace

    o = n;                                 // private to `counter`
    p = counter.n;                         // private through the label
    q = '0';
}

"#;

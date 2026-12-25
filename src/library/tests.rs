//! Damaged files, where the hash does not catch the damage first: these seal the
//! file again after changing it.

use super::*;
use crate::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use crate::syntax::ast::{Expr, UnOp};

const SOURCE: &str = "module demo;
use std::bits::unsigned;
macro twice($x: expr) { $x + $x }
pub enum Shape { Round(integer), Flat }
struct Pair<T> { pub a: T, pub b: T }
pub entity Adder<N: natural> { a: unsigned<N> in, b: unsigned<N> in, y: unsigned<N> out }
impl<N: natural> Adder<N> { y = a + b; }
#[test] entity Tb {}
impl Tb {
    let a: unsigned<8> = 3;
    let y: unsigned<8>;
    let dut: Adder<8> = { .a = a, .b = a, .y = y };
    process {
        let t: (integer, Bool) = (twice!(2), true);
        let p: Pair<integer> = { .a = 1, .b = t.0 };
        await 1ns;
        assert!(y == 6, \"sum\");
        print!(\"{} {}\\n\", p.b, t.1);
    }
}
";

fn unit() -> Unit {
    Unit {
        identity: CrateIdentity::new("demo", "1"),
        target: "here".into(),
        cfg: vec!["b".into(), "a".into(), "b".into()],
        dependencies: Vec::new(),
    }
}

fn expected() -> Expected<'static> {
    Expected {
        target: "here",
        ..Expected::default()
    }
}

fn read(bytes: &[u8]) -> Result<Library, LibraryError> {
    decode(bytes, &expected(), Offsets::default(), &Outside::default())
}

/// Everything after checking; nothing is elaborated.
fn checked(source: &str) -> Compilation {
    let nothing = Emit::Object {
        top: Some("no such entity".into()),
    };
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory("/demo.siox", source), nothing)
            .with_tests(true)
            .with_written(true),
    );
    assert!(
        !compilation.diagnostics.has_errors(),
        "{}",
        compilation.render_diagnostics()
    );
    compilation
}

fn program(compilation: &Compilation) -> Program<'_> {
    Program {
        sources: &compilation.sources,
        modules: &compilation.modules,
        resolved: compilation.resolved.as_ref().unwrap(),
        typed: compilation.typed.as_ref().unwrap(),
        expansions: &compilation.macro_expansions,
        written: &compilation.written,
    }
}

fn sections() -> Vec<Vec<u8>> {
    let compilation = checked(SOURCE);
    with_stack(|| encode_sections(&program(&compilation), None)).unwrap()
}

/// A small generator, so that a failure can be repeated.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % limit
    }
}

#[test]
fn hashes_are_those_of_xxhsum() {
    for (text, hash) in [
        ("", 0xef46_db37_51d8_e999),
        ("a", 0xd24e_c4f1_a98c_6e5b),
        ("abc", 0x44bc_2cf5_ad77_0999),
        (
            "The quick brown fox jumps over the lazy dog, and then once more.",
            0x9b26_5702_9b15_a064,
        ),
    ] {
        assert_eq!(xxh64(text.as_bytes()), hash, "{text}");
    }
}

/// The hash finds every change and every cut of the file itself.
#[test]
fn a_damaged_file_is_refused() {
    let file = assemble(&unit(), Interface::default(), sections()).unwrap();
    read(&file).unwrap();
    for length in (0..file.len()).step_by(file.len() / 500) {
        assert!(read(&file[..length]).is_err(), "cut at {length}");
    }
    let mut random = Random(1);
    let mut damaged = file.clone();
    for round in 0..PREFIX + 700 {
        let place = match round < PREFIX + 200 {
            true => round,
            false => random.below(file.len()),
        };
        damaged[place] ^= 1 + random.below(255) as u8;
        assert!(read(&damaged).is_err(), "changed at {place}");
        damaged[place] = file[place];
    }
}

/// Behind the hash, damage is an error or another value; never a panic.
#[test]
fn a_reader_survives_any_bytes() {
    let sections = sections();
    let mut random = Random(2);
    let (mut errors, mut values) = (0, 0);
    let mut count = |result: Result<Library, LibraryError>| match result {
        Ok(_) => values += 1,
        Err(LibraryError::Damaged(_) | LibraryError::MissingDefinition(_)) => errors += 1,
        Err(LibraryError::MissingFile(_) | LibraryError::MissingExpansion(_)) => errors += 1,
        Err(other) => panic!("{other}"),
    };
    let mut damaged = sections.clone();
    for index in 0..Section::USED {
        for _ in 0..600 {
            let length = sections[index].len();
            let place = random.below(length);
            // At the start, a change has the most behind it.
            let place = if random.below(3) == 0 {
                place % 500
            } else {
                place
            };
            damaged[index][place] = match random.below(3) {
                0 => 0xff,
                1 => damaged[index][place].wrapping_add(1),
                _ => random.below(256) as u8,
            };
            count(read(
                &assemble(&unit(), Interface::default(), damaged.clone()).unwrap(),
            ));
            damaged[index][place] = sections[index][place];
        }
        for _ in 0..150 {
            let length = random.below(sections[index].len());
            damaged[index].truncate(length);
            count(read(
                &assemble(&unit(), Interface::default(), damaged.clone()).unwrap(),
            ));
            damaged[index].clone_from(&sections[index]);
        }
        // Nothing but noise.
        damaged[index] = (0..5000).map(|_| random.below(256) as u8).collect();
        count(read(
            &assemble(&unit(), Interface::default(), damaged.clone()).unwrap(),
        ));
        damaged[index].clone_from(&sections[index]);
    }
    println!("{errors} errors, {values} values");
    assert!(errors > 1000 && values > 0, "{errors} {values}");
}

#[test]
fn the_head_says_what_the_file_is_for() {
    let file = assemble(&unit(), Interface::default(), sections()).unwrap();
    let head = header(&file).unwrap();
    assert_eq!(head.unit.cfg, ["a", "b"]);
    assert_eq!(
        read(b"module demo;").unwrap_err(),
        LibraryError::NotALibrary
    );

    let mut other = file.clone();
    other[8] = 9;
    assert_eq!(read(&other).unwrap_err(), LibraryError::Format(9));
    let mut other = file.clone();
    other[12] ^= 1;
    let build = compiler_build() ^ 1;
    assert_eq!(read(&other).unwrap_err(), LibraryError::Compiler(build));

    let refuse = |expected: &Expected<'_>, file: &[u8]| {
        decode(file, expected, Offsets::default(), &Outside::default())
            .unwrap_err()
            .to_string()
    };
    let elsewhere = Expected {
        target: "there",
        ..Expected::default()
    };
    assert_eq!(
        refuse(&elsewhere, &file),
        "the library was compiled for `here`"
    );
    let options = Expected {
        cfg: Some(&[]),
        ..expected()
    };
    assert_eq!(
        refuse(&options, &file),
        "the library was compiled with other options: --cfg a --cfg b"
    );
    let another = CrateIdentity::new("demo", "2");
    let identity = Expected {
        identity: Some(&another),
        ..expected()
    };
    assert_eq!(
        refuse(&identity, &file),
        "the file holds library `demo` (1)"
    );

    let mut depending = unit();
    depending.dependencies.push(Dependency {
        identity: another.clone(),
        hash: 1,
    });
    let depending = assemble(&depending, Interface::default(), sections()).unwrap();
    assert_eq!(
        refuse(&expected(), &depending),
        "the library was compiled with `demo` (2), which this build does not have"
    );
    let changed = [Dependency {
        identity: another,
        hash: 2,
    }];
    let changed = Expected {
        dependencies: &changed,
        ..expected()
    };
    assert_eq!(
        refuse(&changed, &depending),
        "the library was compiled with another build of `demo` (2); rebuild it"
    );
}

/// The table of contents leaves room for libraries without bodies, and for other
/// ways to store a section.
#[test]
fn a_section_can_be_left_out_or_stored_otherwise() {
    let sections = sections();
    let file = assemble(&unit(), Interface::default(), sections.clone()).unwrap();
    let write = |change: &dyn Fn(&mut Contents), section: Section| {
        let mut contents = header(&file).unwrap().contents;
        change(&mut contents[section as usize]);
        let mut written = encode_head(&Head {
            interface: Interface::default(),
            unit: unit(),
            kind: 0,
            contents: contents.clone(),
        })
        .unwrap();
        for (entry, bytes) in contents.iter().zip(&sections) {
            if entry.length.is_some() {
                written.extend(bytes);
            }
        }
        written
    };
    let left_out = write(&|entry| entry.length = None, Section::Bodies);
    assert_eq!(
        read(&left_out).unwrap_err(),
        LibraryError::LeftOut(Section::Bodies)
    );
    let stored = write(&|entry| entry.storage = 3, Section::Bodies);
    assert_eq!(
        read(&stored).unwrap_err(),
        LibraryError::Storage(Section::Bodies, 3)
    );
    // Nothing reads the machine code yet.
    read(&write(&|entry| entry.storage = 3, Section::Code)).unwrap();
}

/// A tree this deep is read; a deeper one is an error on both sides, not the end
/// of the stack.
#[test]
fn depth_is_limited() {
    let nested = |depth: u32| {
        let mut compilation = checked("module demo; fn one() -> integer { return 1; }");
        let mut value = Expr::Path(compilation.modules[0].path.clone());
        let span = compilation.modules[0].span;
        for _ in 0..depth {
            value = Expr::Unary {
                op: UnOp::Neg,
                rhs: Box::new(value),
                span,
            };
        }
        let crate::syntax::ast::Item::Fn(function) = &mut compilation.modules[0].items[0] else {
            panic!("a function")
        };
        let body = function.body.as_mut().unwrap();
        body.stmts.push(crate::syntax::ast::Stmt::Expr(value));
        encode(&program(&compilation), None, &unit())
    };
    // Dropping the tree is recursive too.
    with_stack(|| {
        read(&nested(wire::MAX_DEPTH - 10).unwrap()).unwrap();
        assert_eq!(
            nested(wire::MAX_DEPTH + 10).unwrap_err(),
            LibraryError::TooDeep
        );
        let mut sections = sections();
        // One statement, `-` of `-` of `-` ..., in the first process.
        sections[Section::Bodies as usize] = [vec![1, 7], [11, 0].repeat(200_000)].concat();
        assert_eq!(
            read(&assemble(&unit(), Interface::default(), sections).unwrap()).unwrap_err(),
            LibraryError::Damaged(Damage::Depth)
        );
    });
}

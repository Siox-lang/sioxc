//! The format of a compiled library (`docs/proposals/compiled-libraries.md`): a
//! program that was written and read again is the program. What proves that nothing
//! was forgotten is the code: elaboration, lowering and the emitted LLVM text of the
//! read program are those of the original.
//!
//! Two tests run on request only, in a release build:
//! `SIOX_LIBRARY_CORPUS=DIR` for every program below a directory, and `measure`.
#![cfg(feature = "llvm")]

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use siox::compiler::{
    Compilation, CompileRequest, Compiler, Emit, ModuleSource, SourceInput, COMPILER_STACK,
};
use siox::diag::{DiagnosticSink, SourceMap};
use siox::library::{
    decode, encode, Expansion, Expected, Interface, Library, LibraryError, ModuleHead, Offsets,
    Outside, Program, Unit, Written,
};
use siox::resolve::{CrateIdentity, DefId, Resolved};
use siox::syntax::ast::Item;
use siox::syntax::macros::MacroExpansion;
use siox::syntax::Module;
use siox::types::Typed;

fn compiler() -> Compiler {
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
}

/// Compile up to and with checking, and no further.
fn request(input: SourceInput) -> CompileRequest {
    let nothing = Emit::Object {
        top: Some("no such entity".into()),
    };
    CompileRequest::new(input, nothing)
        .with_tests(true)
        .with_written(true)
}

fn checked(source: &str) -> Compilation {
    let compilation = compiler().compile(request(SourceInput::memory("/demo.siox", source)));
    let errors = compilation.diagnostics.has_errors();
    assert!(!errors, "{}", compilation.render_diagnostics());
    compilation
}

fn unit(name: &str) -> Unit {
    Unit {
        identity: CrateIdentity::new(name, ""),
        target: "here".into(),
        cfg: Vec::new(),
        dependencies: Vec::new(),
    }
}

fn read(bytes: &[u8], base: Offsets, outside: &Outside) -> Result<Library, LibraryError> {
    let expected = Expected {
        target: "here",
        ..Expected::default()
    };
    decode(bytes, &expected, base, outside)
}

/// What the stages after checking work from.
#[derive(Default)]
struct Session {
    sources: SourceMap,
    modules: Vec<Module>,
    resolved: Resolved,
    typed: Typed,
    expansions: Vec<MacroExpansion>,
    written: Vec<Written>,
}

impl Session {
    fn of(compilation: Compilation) -> Self {
        Self {
            sources: compilation.sources,
            modules: compilation.modules,
            resolved: compilation.resolved.expect("resolved"),
            typed: compilation.typed.expect("checked"),
            expansions: compilation.macro_expansions,
            written: compilation.written,
        }
    }

    fn program(&self) -> Program<'_> {
        Program {
            sources: &self.sources,
            modules: &self.modules,
            resolved: &self.resolved,
            typed: &self.typed,
            expansions: &self.expansions,
            written: &self.written,
        }
    }

    fn base(&self) -> Offsets {
        Offsets {
            files: self.sources.iter().len() as u32,
            definitions: self.resolved.defs().len() as u32,
            expansions: self.expansions.len() as u32,
        }
    }

    fn outside(&self) -> Outside {
        Outside::of(&self.program())
    }

    fn add(&mut self, mut library: Library) {
        self.written.append(&mut library.written);
        let added = library
            .append_to(
                &mut self.sources,
                &mut self.modules,
                &mut self.resolved,
                &mut self.typed,
            )
            .unwrap();
        self.expansions.extend(
            added
                .into_iter()
                .map(|Expansion { name, call }| MacroExpansion {
                    name,
                    definition: call,
                    call,
                    parent: None,
                    depth: 0,
                    text: String::new(),
                }),
        );
    }

    /// Everything the later stages make of the tests, or of one entity: hierarchy,
    /// IR, LLVM text and messages.
    fn output(&self, top: Option<&str>, directory: &Path) -> String {
        let mut sink = DiagnosticSink::new();
        let Self {
            sources,
            modules,
            resolved,
            typed,
            expansions,
            written: _,
        } = self;
        for MacroExpansion { call, name, .. } in expansions {
            sink.record_expansion(*call, name.as_str());
        }
        let (hierarchy, plan) = match top {
            Some(top) => {
                let made = siox::elab::elaborate_top(modules, resolved, typed, &mut sink, top);
                (made, None)
            }
            None => {
                let (made, plan) = siox::testbench::elaborate(modules, resolved, typed, &mut sink);
                (made, Some(plan))
            }
        };
        assert!(top.is_none() || !hierarchy.roots.is_empty(), "no {top:?}");
        let design = siox::ir::lower_in(
            modules,
            resolved,
            typed,
            &hierarchy,
            plan.as_ref(),
            &mut sink,
            directory,
            false,
        );
        let mut output = hierarchy.to_tree_string() + &design.to_ir_string();
        if !sink.has_errors() {
            output += &match plan {
                Some(_) => siox::llvm::emit_test_module_ir(&design, sources, false),
                None => siox::llvm::emit_module_ir(&design),
            }
            .unwrap_or_else(|error| error);
        }
        for diagnostic in sink.diagnostics() {
            output += &diagnostic.render(sources);
        }
        output
    }
}

/// The trees and the public tables, as text; the order of hash maps aside.
fn described(session: &Session) -> String {
    let mut modules = session.modules.clone();
    let mut text = String::new();
    for module in &mut modules {
        let mut calls: Vec<_> = std::mem::take(&mut module.macro_args).into_iter().collect();
        calls.sort_by_key(|(span, _)| (span.file.0, span.expansion, span.start, span.end));
        text += &format!("{module:#?}{calls:?}");
    }
    for written in &session.written {
        let mut written = written.clone();
        let mut calls: Vec<_> = written.module.macro_args.drain().collect();
        calls.sort_by_key(|(span, _)| (span.file.0, span.start, span.end));
        text += &format!("{written:#?}{calls:?}");
    }
    let Session { resolved, .. } = session;
    text += &format!("{:?}", resolved.defs());
    for id in (0..resolved.defs().len() as u32).map(DefId) {
        let names = (resolved.persistent_id(id), resolved.qualified_name(id));
        text += &format!("{names:?} {:?}\n", resolved.lang_of(id));
    }
    for file in session.sources.iter() {
        text += &format!("{} {:?}\n{}", file.name, file.path, file.text);
    }
    text
}

/// Panics naming the first line that differs, not the megabytes around it.
fn same_text(what: &str, left: &str, right: &str) {
    if left != right {
        let line = left.lines().zip(right.lines()).find(|(l, r)| l != r);
        panic!("{what} differs: {line:?}");
    }
}

/// Run where the compiler runs: these stages recurse along value chains.
fn with_stack<T: Send>(run: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(COMPILER_STACK)
            .spawn_scoped(scope, run)
            .unwrap()
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// The output with the session's numbers moved back by `base`, or without them.
/// LLVM text names a source file by an `i32` among others, which cannot be told.
fn unnumbered(output: &str, base: Option<Offsets>) -> String {
    let after = |text: &str, prefix: &str, base: Option<u32>| {
        let mut parts = text.split(prefix);
        let mut text = parts.next().unwrap_or_default().to_string();
        for part in parts {
            let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
            text += prefix;
            // Expansion 0 is none.
            if let (Some(base), Ok(number @ 1..)) = (base, part[..part.len() - rest.len()].parse())
            {
                text += &u32::checked_sub(number, base).expect(prefix).to_string();
            } else if base.is_some() {
                text += "0";
            }
            text += rest;
        }
        text
    };
    let text = after(output, "DefId(", base.map(|base| base.definitions));
    let text = after(&text, "FileId(", base.map(|base| base.files));
    let text = after(&text, "expansion: ", base.map(|base| base.expansions));
    let text = after(&text, "i32 ", None);
    // The table of those numbers is written otherwise when all are zero.
    let kept = |line: &&str| !line.starts_with("@sx_source_location_files");
    text.lines().filter(kept).collect::<Vec<_>>().join("\n")
}

/// Write and read a whole program, at the same numbers and behind another program.
fn round_trip(session: &Session, directory: &Path) {
    let bytes = encode(&session.program(), None, &unit("demo")).unwrap();
    let again = encode(&session.program(), None, &unit("demo")).unwrap();
    assert!(bytes == again, "two runs wrote other bytes");
    let original = session.output(None, directory);

    let mut copy = Session::default();
    copy.add(read(&bytes, copy.base(), &Outside::default()).unwrap());
    let again = encode(&copy.program(), None, &unit("demo")).unwrap();
    assert!(bytes == again, "the read program is written otherwise");
    same_text("the tree", &described(session), &described(&copy));
    assert!(session.typed.expr_types() == copy.typed.expr_types());
    assert!(session.typed.promotions() == copy.typed.promotions());
    same_text("the output", &original, &copy.output(None, directory));

    // Every number moves: files, definitions and expansions of something else first.
    let mut shifted = Session::of(checked(
        "module pad; macro one() { 1 } struct Pad { pub x: integer }
         fn f() -> integer { return one!() + one!(); }",
    ));
    shifted.modules.clear();
    shifted.typed = Typed::default();
    let first = shifted.base();
    assert!(first.files > 0 && first.definitions > 0 && first.expansions > 0);
    shifted.add(read(&bytes, first, &Outside::default()).unwrap());
    let moved = shifted.output(None, directory);
    same_text(
        "the moved output",
        &unnumbered(&original, Some(Offsets::default())),
        &unnumbered(&moved, Some(first)),
    );
}

/// Different parts of the language, among them what is generated: tuples, sum
/// types, derived impls, macros, entity methods.
const PROGRAMS: &[(&str, &str)] = &[
    (
        "one line",
        "module demo; #[test] entity Tb {} impl Tb { process { assert!(1 + 1 == 2); } }",
    ),
    (
        "generated declarations",
        r#"module demo;
use std::bits::{unsigned, signed};
macro twice($x: expr) { $x + $x }
#[derive(Eq, Ord)]
pub struct Point { pub x: integer, pub y: integer }
pub enum Shape { Round(integer), Box { w: integer, h: integer }, Flat }
fn area(s: Shape) -> integer {
    return match s {
        Shape::Round(r) => 3 * r * r,
        Shape::Box { w, h } => w * h,
        Shape::Flat => 0
    };
}
fn swap(p: (integer, Bool)) -> (Bool, integer) { return (p.1, p.0); }
#[allow(unused_signal)]
#[test] entity Tb {}
impl Tb { process {
    let p: Point = { .x = twice!(4), .y = -1 };
    let t: (Bool, integer) = swap((p.x, true));
    assert!(area(Shape::Box { .w = 2, .h = t.1 }) == 16, "area");
    let big: unsigned<100> = 0x1234_5678_9abc_def0_1234;
    let names: Vec<String> = ["a", "b"];
    for i in 0..1 { print!("{} {} {}\n", p, names[i], big); }
    let r: real = 0.0015;
    print!("{} {}\n", r, signed<8>(-3));
} }
"#,
    ),
    (
        "hardware",
        r#"module demo;
use std::bits::unsigned;
struct Stream { pub valid: Logic, pub data: unsigned<8> }
view Source for Stream { valid out, data out }
view Sink for Stream { valid in, data in }
enum State { Idle, Busy = 3, Done }
entity Producer<N: natural> { clk: Logic in, bus: Stream Source }
impl<N: natural> Producer<N> {
    let count: unsigned<8> = 0;
    let state: State = State::Idle;
    bus.data = count;
    bus.valid = '1';
    process {
        if clk.rising() {
            count = count + N;
            state = match state { State::Idle => State::Busy, _ => State::Done };
        }
    }
}
entity Consumer { clk: Logic in, bus: Stream Sink, sum: unsigned<8> out }
impl Consumer {
    process { if clk.rising() and bus.valid == '1' { sum = bus.data[7..0]; } }
}
#[test] entity Tb {}
impl Tb {
    let clk: Logic = '0';
    let bus: Stream;
    let sum: unsigned<8>;
    let p: Producer<3> = { .clk = clk, .bus = bus };
    let c: Consumer = { .clk = clk, .bus = bus, .sum = sum };
    clk = not clk after 5ns;
    process { await 32ns; assert!(sum == 6, "sum"); }
}
"#,
    ),
];

#[test]
fn a_program_is_the_same_after_writing_and_reading() {
    for (name, source) in PROGRAMS {
        println!("{name}");
        let session = Session::of(checked(source));
        with_stack(|| round_trip(&session, Path::new("/")));
        // Another run of the compiler has other hash maps.
        let [first, second] = [session, Session::of(checked(source))]
            .map(|session| encode(&session.program(), None, &unit("demo")).unwrap());
        assert!(
            first == second,
            "{name}: two compilations wrote other bytes"
        );
    }
}

/// A compiled library's own test: `lib` alone is written and read into a session
/// that has only `core` and `std`, numbered otherwise.
#[test]
fn one_crate_is_read_into_another_session() {
    let lib = "module lib;
use std::bits::unsigned;
#[derive(Eq)]
pub struct Pair { pub low: unsigned<4>, pub high: unsigned<4> }
macro add($a: expr, $b: expr) { $a + $b }
pub enum Step { By(integer), Stop }
impl BinaryOperator<\"plus3\", unsigned<8>, unsigned<8>> for unsigned<8> {
    attr precedence = 55;
    fn apply(rhs: unsigned<8>) -> unsigned<8> { return self + rhs + 3; }
}
fn next(value: unsigned<8>) -> unsigned<8> { return add!(value, 1); }
pub entity Counter { clk: Logic in, q: unsigned<8> out, pair: Pair out }
impl Counter {
    let count: unsigned<8> = 0;
    process { if clk.rising() { count = next(count); } }
    q = count;
    pair.low = count[3..0];
    pair.high = count[7..4];
}
";
    let uses = "use std::bits::unsigned;";
    let input = |text: String| SourceInput::memory("/app.siox", text);
    let source = format!(
        "module app; {uses} use lib::{{Counter, Pair}};
         entity Top {{ clk: Logic in, q: unsigned<8> out, pair: Pair out }}
         impl Top {{ let c: Counter = {{ .clk = clk, .q = q, .pair = pair }}; }}"
    );
    let compilation = compiler().compile(
        request(input(source)).with_module_sources([ModuleSource::new(
            "lib",
            SourceInput::memory("/lib.siox", lib),
        )
        .with_crate_identity(CrateIdentity::new("lib", "1.0"))]),
    );
    let errors = compilation.diagnostics.has_errors();
    assert!(!errors, "{}", compilation.render_diagnostics());
    let program = Session::of(compilation);
    let chosen: HashSet<usize> = (0..program.modules.len())
        .filter(|index| program.modules[*index].path.segments[0].text == "lib")
        .collect();
    let bytes = encode(&program.program(), Some(&chosen), &unit("lib")).unwrap();
    let whole = encode(&program.program(), None, &unit("lib")).unwrap();
    assert!(bytes.len() * 10 < whole.len(), "{}", bytes.len());

    let rest = format!(
        "module other; {uses} struct Before {{ pub x: integer }}
         #[derive(Eq)] struct Derived {{ pub y: integer }}
         entity E {{ clk: Logic in, y: unsigned<3> out }}
         impl E {{ process {{ if clk.rising() {{ y = 1; }} }} }}"
    );
    let mut session = Session::of(checked(&rest));
    let base = session.base();
    let library = read(&bytes, base, &session.outside()).unwrap();
    let added = library.modules.len();
    // As parsed, it still has what the passes before resolution take from it.
    let [written] = &library.written[..] else {
        panic!("{:?}", library.written)
    };
    let kept = |find: fn(&Item) -> bool| written.module.items.iter().any(find);
    assert!(kept(|item| matches!(item, Item::Macro(_))));
    assert!(kept(
        |item| matches!(item, Item::Enum(e) if e.variants[0].payload.is_some())
    ));
    let plus3 = written
        .operators
        .iter()
        .find(|known| known.symbol == "plus3");
    assert_eq!(plus3.unwrap().precedence, 55);
    assert!(written.operators.len() > 1);
    // The head says what a build has to find before it reads the rest.
    let Interface { modules, standard } = &library.header.interface;
    let [ModuleHead { name, operators }] = &modules[..] else {
        panic!("{modules:?}")
    };
    assert_eq!((name.as_str(), operators), ("lib", &written.operators));
    assert!(standard.iter().any(|file| file.module == "std::bits"));
    assert!(standard.iter().all(|file| file.module != "app"));
    session.add(library);

    // Written again from the other session it is the same file.
    let last = session.modules.len() - added..session.modules.len();
    let copy = encode(&session.program(), Some(&last.collect()), &unit("lib")).unwrap();
    assert!(bytes == copy, "the library changed by moving");
    let outputs = [&program, &session]
        .map(|session| with_stack(|| session.output(Some("Counter"), Path::new("/"))))
        .map(|output| unnumbered(&output, None));
    assert!(outputs[0].contains("define"), "{}", outputs[0]);
    same_text("the output", &outputs[0], &outputs[1]);

    // Without the rest it cannot be read, and says what is missing.
    let missing = read(&bytes, Offsets::default(), &Outside::default()).unwrap_err();
    let LibraryError::MissingDefinition(_) = missing else {
        panic!("{missing}")
    };
    let mut other = Session::of(checked("module other; struct X { pub a: integer }"));
    let base = other.base();
    let library = read(&bytes, base, &session.outside()).unwrap();
    other.sources.add("one more", "");
    let error = library
        .append_to(
            &mut other.sources,
            &mut other.modules,
            &mut other.resolved,
            &mut other.typed,
        )
        .unwrap_err();
    assert_eq!(error, LibraryError::OtherSession);
}

fn programs(directory: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            programs(&path, into);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "siox")
        {
            into.push(path);
        }
    }
}

/// Whether the program's own modules can be written and read as one library, or why
/// they cannot yet.
fn without_the_library(session: &Session) -> String {
    let own = (0..session.modules.len())
        .filter(|index| {
            let root = &session.modules[*index].path.segments[0].text;
            !matches!(root.as_str(), "core" | "std")
        })
        .collect();
    let result = encode(&session.program(), Some(&own), &unit("demo"))
        .and_then(|bytes| read(&bytes, session.base(), &session.outside()));
    match result {
        Ok(_) => "read".into(),
        Err(error) => error.to_string(),
    }
}

#[test]
#[ignore = "needs SIOX_LIBRARY_CORPUS, a directory of programs"]
fn every_program_of_a_corpus_is_the_same() {
    let directory = std::env::var("SIOX_LIBRARY_CORPUS").expect("SIOX_LIBRARY_CORPUS");
    let mut paths = Vec::new();
    programs(Path::new(&directory), &mut paths);
    paths.sort();
    let (mut same, mut rejected, mut failed) = (0, 0, Vec::new());
    let mut alone = BTreeMap::<String, usize>::new();
    for path in &paths {
        let compilation = compiler().compile(request(SourceInput::path(path)));
        if compilation.diagnostics.has_errors() || compilation.typed.is_none() {
            println!("does not check: {}", path.display());
            rejected += 1;
            continue;
        }
        let session = Session::of(compilation);
        *alone.entry(without_the_library(&session)).or_default() += 1;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_stack(|| round_trip(&session, path.parent().unwrap()));
            let again = Session::of(compiler().compile(request(SourceInput::path(path))));
            let [first, second] = [&session, &again]
                .map(|session| encode(&session.program(), None, &unit("demo")).unwrap());
            if first != second {
                same_text("two compilations", &described(&session), &described(&again));
                panic!("two compilations wrote other tables");
            }
        }));
        match result {
            Ok(()) => same += 1,
            Err(_) => failed.push(path.display().to_string()),
        }
    }
    println!(
        "{} programs: {same} the same, {rejected} do not check, {} differ",
        paths.len(),
        failed.len()
    );
    println!("written without `core` and `std`: {alone:#?}");
    assert!(same > 0 && failed.is_empty(), "{failed:#?}");
}

/// The middle of some runs.
fn median(mut run: impl FnMut() -> Duration) -> Duration {
    let mut times: Vec<_> = (0..9).map(|_| run()).collect();
    times.sort();
    times[times.len() / 2]
}

#[test]
#[ignore = "a measurement, for a release build"]
fn measure() {
    let mut large = "module blocks; use std::bits::unsigned;\n".to_string();
    for n in 0..400 {
        large += &format!(
            "pub entity Block{n} {{
    clk: Logic in,
    reset: Logic in,
    a: unsigned<16> in,
    b: unsigned<16> in,
    q: unsigned<16> out,
    full: Logic out
}}
impl Block{n} {{
    let count: unsigned<16> = {n};
    let last: unsigned<16> = 0;
    let busy: Logic = '0';
    process {{
        if clk.rising() {{
            if reset == '1' {{
                count = 0;
                last = 0;
                busy = '0';
            }} else {{
                last = count;
                count = count + a + {n};
                if count == b {{
                    busy = '1';
                }}
            }}
        }}
    }}
    q = count + last;
    full = busy;
}}
"
        );
    }
    let uses = "module demo; use blocks::Block7; use std::bits::unsigned;
        #[test] entity Tb {} impl Tb { let dut: Block7; process { assert!(1 + 1 == 2); } }";
    let blocks = ModuleSource::new("blocks", SourceInput::memory("/blocks.siox", large));
    for (name, source, modules, alone) in [
        ("one line, everything", PROGRAMS[0].1, vec![], false),
        (
            "400 entities, everything",
            uses,
            vec![blocks.clone()],
            false,
        ),
        ("400 entities, their module", uses, vec![blocks], true),
    ] {
        let checked = || {
            let input = SourceInput::memory("/demo.siox", source);
            compiler().compile(request(input).with_module_sources(modules.clone()))
        };
        let frontend = median(|| {
            let start = Instant::now();
            checked();
            start.elapsed()
        });
        let compilation = checked();
        let errors = compilation.diagnostics.has_errors();
        assert!(!errors, "{}", compilation.render_diagnostics());
        let session = Session::of(compilation);
        let own = (0..session.modules.len())
            .filter(|index| session.modules[*index].path.segments[0].text == "blocks")
            .collect();
        let write = || encode(&session.program(), alone.then_some(&own), &unit("demo")).unwrap();
        let written = write();
        let encoding = median(|| {
            let start = Instant::now();
            write();
            start.elapsed()
        });
        let index = median(|| {
            let start = Instant::now();
            session.outside();
            start.elapsed()
        });
        let outside = session.outside();
        let mut adding = Vec::new();
        let decoding = median(|| {
            let mut copy = Session::default();
            let start = Instant::now();
            let library = read(&written, copy.base(), &outside).unwrap();
            let time = start.elapsed();
            let start = Instant::now();
            copy.add(library);
            adding.push(start.elapsed());
            time
        });
        println!(
            "{name}: {} bytes, frontend of the program {frontend:?}, encode {encoding:?}, \
             decode {decoding:?}, add to an empty session {:?}, index of a session {index:?}",
            written.len(),
            adding.iter().min().unwrap(),
        );
        for entry in siox::library::header(&written).unwrap().contents {
            println!("  {:?}: {:?}", entry.section, entry.length);
        }
    }
}

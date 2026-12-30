//! The processes of the instances of an entity share their entry: the
//! scheduler calls one function for all of them and hands it the list of the
//! signals of the one it runs. An instance adds a list for each of its
//! processes and no function.
//!
//! An entry for each process was a call target for each, which a processor
//! cannot guess: nearly every call of 1,000 counters was guessed wrong.
#![cfg(feature = "llvm")]

/// The LLVM IR of `source`, before LLVM's own passes.
fn ir(source: &str) -> String {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory("entries.siox", source), Emit::Ir),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    siox::llvm::emit_module_ir(&compilation.design.expect("digital IR")).unwrap()
}

/// `count` counters on one clock, each with a register and its output.
fn counters(count: usize) -> String {
    let mut source = String::from(
        "module m;\nuse std::logic::Bit;\nuse std::bits::unsigned;\n\
         entity Count { clk: Bit in, q: unsigned<8> out }\n\
         impl Count { let r: unsigned<8> = 0; process { if clk.rising() { r = r + 1; } } q = r; }\n\
         #[test] entity T {}\nimpl T {\nlet clk: Bit = '0';\n",
    );
    for at in 0..count {
        source +=
            &format!("let q{at}: unsigned<8>; let u{at}: Count = {{ .clk = clk, .q = q{at} }};\n");
    }
    source
        + &format!(
            "process {{ clk = '1'; await 1ns; print!(\"{{}}\", q{}); }}\n}}\n",
            count - 1
        )
}

/// The functions `ir` defines.
fn functions(ir: &str) -> usize {
    ir.lines().filter(|line| line.starts_with("define")).count()
}

/// The lists of signals `ir` has for the processes that share an entry.
fn lists(ir: &str) -> usize {
    (ir.lines())
        .filter(|line| line.starts_with("@sx.process.given."))
        .count()
}

/// The functions the scheduler calls for the processes of `ir`.
fn entries(ir: &str) -> Vec<&str> {
    let table = (ir.lines())
        .find(|line| line.starts_with("@sx_process_entries ="))
        .expect("the entries of the processes");
    let (_, entries) = table.split_once("] [").expect("a list of entries");
    (entries.trim_end_matches(']').split(", "))
        .map(|entry| entry.trim_start_matches("ptr "))
        .collect()
}

#[test]
fn an_instance_adds_lists_and_no_function() {
    let (few, many) = (ir(&counters(3)), ir(&counters(30)));
    assert_eq!(functions(&few), functions(&many), "{many}");
    // The register and the output of each counter.
    assert_eq!(lists(&few), 6, "{few}");
    assert_eq!(lists(&many), 60, "{many}");
}

#[test]
fn the_scheduler_has_one_target_for_the_instances_of_an_entity() {
    let ir = ir(&counters(30));
    let entries = entries(&ir);
    let mut targets = entries.clone();
    targets.sort_unstable();
    targets.dedup();
    // The register of a counter and its output.
    assert_eq!(targets.len(), 2, "{targets:?}");
    let shared = (entries.iter())
        .filter(|target| target.starts_with("@sx.process.run."))
        .count();
    assert_eq!(shared, 60, "{entries:?}");
    // Each process is handed its own list.
    let contexts = (ir.lines())
        .find(|line| line.starts_with("@sx_process_contexts ="))
        .expect("what each entry is called with");
    assert_eq!(contexts.matches("@sx.process.given.").count(), 60);
}

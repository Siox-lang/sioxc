//! `sioxc` process entry point.

mod driver;

/// Lowering recurses along value chains, one level per link: a thousand
/// chained writes to one local overflowed the main thread's 8 MiB and aborted
/// with no diagnostic. `Compiler::compile` runs on its own large stack; the
/// driver's own AST walks (`--emit tree`, pretty-printing) get one here too.
use siox::compiler::COMPILER_STACK;

/// Entry point for the `sioxc` binary. All behavior lives in the `driver`
/// module; this only forwards the process exit code.
fn main() -> std::process::ExitCode {
    std::thread::Builder::new()
        .name("sioxc".into())
        .stack_size(COMPILER_STACK)
        .spawn(driver::run)
        .expect("start the compiler thread")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

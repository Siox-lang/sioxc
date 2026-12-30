//! A library is for the platform whose facts `cfg` had, under the name every build of the
//! compiler has for it: LLVM's own would keep a language server without LLVM from reading
//! what `sioxc` wrote.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput, ToolchainInfo};

#[test]
fn a_library_names_the_host_as_a_build_without_llvm_does() {
    let file = std::env::temp_dir().join(format!("siox_target_{}.smeta", std::process::id()));
    let source = SourceInput::memory("one.siox", "module one; pub const ONE: integer = 1;");
    let compiled = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(source, Emit::Metadata)
            .with_library(true)
            .with_output(&file),
    );
    assert!(compiled.succeeded(), "{}", compiled.render_diagnostics());
    let bytes = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let header = siox::library::header(&bytes).unwrap();
    assert_eq!(header.unit.target, ToolchainInfo::current().host);
}

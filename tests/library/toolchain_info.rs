use siox::compiler::{FileArtifact, ToolchainInfo};
use std::path::Path;

#[test]
fn toolchain_identity_and_backend_availability_are_build_owned() {
    let info = ToolchainInfo::current();
    assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(info.host, env!("SIOX_HOST"));
    assert!(!info.host.is_empty());
    assert!(info
        .host_cfg
        .contains(&format!("target_arch={:?}", std::env::consts::ARCH)));
    assert!(info
        .host_cfg
        .contains(&format!("target_os={:?}", std::env::consts::OS)));
    assert!(info.host_cfg.contains(&format!(
        "target_pointer_width={:?}",
        usize::BITS.to_string()
    )));
    assert_eq!(info.host_cfg.contains(&"unix".to_owned()), cfg!(unix));
    assert_eq!(info.host_cfg.contains(&"windows".to_owned()), cfg!(windows));
    assert_eq!(info.native_target.is_some(), cfg!(feature = "llvm"));
    assert_eq!(info.llvm_version.is_some(), cfg!(feature = "llvm"));
}

#[test]
fn default_artifact_paths_preserve_the_input_directory_and_stem() {
    let input = Path::new("nested/my.design.siox");
    assert_eq!(
        FileArtifact::Object.default_path(input),
        Path::new("nested/my.design.o")
    );
    assert_eq!(
        FileArtifact::TestExecutable.default_path(input),
        Path::new("nested/my.design.test")
    );
}

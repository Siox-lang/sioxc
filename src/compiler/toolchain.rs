//! Compiler-owned tool information; querying it does not load source or std.

/// Identity and actual native backend information for this compiler build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolchainInfo {
    /// Sioxc release version, independent of the Rust toolchain building it.
    pub version: &'static str,
    /// Platform this compiler executable was built to run on.
    pub host: &'static str,
    /// Conditional platform facts for this compiler's execution host, not cross targets.
    pub host_cfg: Vec<String>,
    /// LLVM's default design target, absent in frontend-only library builds.
    pub native_target: Option<String>,
    /// Version of the linked LLVM library, absent without the backend.
    pub llvm_version: Option<(u32, u32, u32)>,
}

impl ToolchainInfo {
    /// Known inherited inputs for the precompiled Clang/GNU native link path.
    #[cfg(feature = "llvm")]
    pub fn native_linker_environment() -> &'static [&'static str] {
        // shortcut: arbitrary wrapper/plugin inputs are not enumerated; extend this contract before claiming complete native cache identity.
        &[
            "CLANG_NO_DEFAULT_CONFIG",
            "COLLECT_NO_DEMANGLE",
            "COMPILER_PATH",
            "GNUTARGET",
            "HOME",
            "LDEMULATION",
            "LD_AUDIT",
            "LD_LIBRARY_PATH",
            "LD_PRELOAD",
            "LD_RUN_PATH",
            "LIBRARY_PATH",
            "PATH",
        ]
    }

    /// Select the native test linker driver using this process's PATH and cwd.
    /// Object emission does not require this external tool.
    #[cfg(feature = "llvm")]
    pub fn native_linker() -> Result<std::path::PathBuf, String> {
        let path = std::env::var_os("PATH").ok_or("no PATH for native linker selection")?;
        let program = format!("clang{}", std::env::consts::EXE_SUFFIX);
        for directory in std::env::split_paths(&path) {
            let candidate = std::path::absolute(directory.join(&program))
                .map_err(|error| format!("cannot resolve native linker: {error}"))?;
            let Ok(metadata) = candidate.metadata() else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {
                    continue;
                }
            }
            return Ok(candidate);
        }
        Err(format!("no executable {program} in native linker PATH"))
    }

    /// Query this compiler build without loading source, std or a project.
    pub fn current() -> Self {
        #[cfg(feature = "llvm")]
        let (native_target, llvm_version) = (
            Some(
                inkwell::targets::TargetMachine::get_default_triple()
                    .as_str()
                    .to_string_lossy()
                    .into_owned(),
            ),
            Some(inkwell::support::get_llvm_version()),
        );
        #[cfg(not(feature = "llvm"))]
        let (native_target, llvm_version) = (None, None);

        let mut host_cfg = Vec::new();
        for (name, value) in [
            ("target_arch", env!("SIOX_HOST_ARCH")),
            ("target_os", env!("SIOX_HOST_OS")),
            ("target_env", env!("SIOX_HOST_ENV")),
            ("target_vendor", env!("SIOX_HOST_VENDOR")),
            ("target_endian", env!("SIOX_HOST_ENDIAN")),
            ("target_pointer_width", env!("SIOX_HOST_POINTER_WIDTH")),
        ] {
            host_cfg.push(format!("{name}={value:?}"));
        }
        for family in env!("SIOX_HOST_FAMILY")
            .split(',')
            .filter(|family| !family.is_empty())
        {
            host_cfg.push(format!("target_family={family:?}"));
            if matches!(family, "unix" | "windows") {
                host_cfg.push(family.to_owned());
            }
        }
        host_cfg.sort();
        Self {
            version: env!("CARGO_PKG_VERSION"),
            host: env!("SIOX_HOST"),
            host_cfg,
            native_target,
            llvm_version,
        }
    }
}

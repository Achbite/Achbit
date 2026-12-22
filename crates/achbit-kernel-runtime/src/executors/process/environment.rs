use super::*;

use portable_pty::CommandBuilder;
use std::ffi::OsString;

const AGENT_SHELL_ENV_ALLOWLIST: &[&str] = &[
    "AR",
    "CARGO_HOME",
    "CARGO_TARGET_DIR",
    "CC",
    "CPATH",
    "CPLUS_INCLUDE_PATH",
    "CXX",
    "DEVELOPER_DIR",
    "GOPATH",
    "GOROOT",
    "HOME",
    "USERPROFILE",
    "SystemRoot",
    "COMSPEC",
    "PATHEXT",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
    "JAVA_HOME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LIBRARY_PATH",
    "LOGNAME",
    "MACOSX_DEPLOYMENT_TARGET",
    "NPM_CONFIG_CACHE",
    "NVM_DIR",
    "PATH",
    "PKG_CONFIG_PATH",
    "PNPM_HOME",
    "PYENV_ROOT",
    "RUSTC_WRAPPER",
    "RUSTFLAGS",
    "RUSTUP_HOME",
    "SDKROOT",
    "SHELL",
    "USER",
    "VIRTUAL_ENV",
    "VOLTA_HOME",
    "PYTHONUTF8",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    // Windows system locations and machine facts that ordinary tools read.
    "windir",
    "SystemDrive",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    "ProgramData",
    "ALLUSERSPROFILE",
    "PUBLIC",
    "PSModulePath",
    "PROCESSOR_ARCHITECTURE",
    "PROCESSOR_IDENTIFIER",
    "PROCESSOR_LEVEL",
    "PROCESSOR_REVISION",
    "NUMBER_OF_PROCESSORS",
    "OS",
    "USERNAME",
    "USERDOMAIN",
    "COMPUTERNAME",
];

pub(super) struct AgentShellEnvironment {
    /// Workspace Shells start from the allowlist instead of the Host environment.
    pub(super) clear: bool,
    pub(super) values: Vec<(OsString, OsString)>,
}

// Host-scope Shell inherits ordinary user settings; its explicit management
// CLI resolves a private connection from --host-data-dir after Host approval.
pub(super) const PRIVATE_HOST_ENV: [&str; 3] = [
    achbit_kernel_abi::HOST_SHELL_TOKEN_ENV,
    achbit_kernel_abi::HOST_UI_TOKEN_ENV,
    "ACHBIT_LOCAL_AGENT_TOKEN",
];

impl AgentShellEnvironment {
    pub(super) fn apply_to_command(self, command: &mut Command) {
        if self.clear {
            command.env_clear();
        }
        command.envs(self.values);
        for key in PRIVATE_HOST_ENV {
            command.env_remove(key);
        }
    }

    pub(super) fn apply_to_terminal(self, command: &mut CommandBuilder) {
        if self.clear {
            command.env_clear();
        }
        for (key, value) in self.values {
            command.env(key, value);
        }
        for key in PRIVATE_HOST_ENV {
            command.env_remove(key);
        }
    }

    /// The offline support fixture needs no proxy credentials, compiler flags or
    /// real user HOME. Keep only the constructed fixture paths and OS startup inputs.
    pub(super) fn retain_probe_environment(&mut self) {
        self.values.retain(|(key, _)| match key.to_str() {
            Some(
                "HOME"
                | "SHELL"
                | "PATH"
                | "TERM"
                | "TMP"
                | "TEMP"
                | "TMPDIR"
                | "LANG"
                | "LC_ALL"
                | "LC_CTYPE"
                | "XDG_CONFIG_HOME"
                | "XDG_CACHE_HOME"
                | "ACHBIT_WORKSPACE_ROOT"
                | "ACHBIT_AGENT_SHELL"
                | "NO_COLOR"
                | "CLICOLOR",
            ) => true,
            Some(
                "SystemRoot"
                | "windir"
                | "SystemDrive"
                | "COMSPEC"
                | "PATHEXT"
                | "ProgramFiles"
                | "ProgramFiles(x86)"
                | "ProgramW6432"
                | "CommonProgramFiles"
                | "CommonProgramFiles(x86)"
                | "CommonProgramW6432"
                | "ProgramData"
                | "PSModulePath"
                | "PROCESSOR_ARCHITECTURE"
                | "OS"
                | "USERPROFILE"
                | "APPDATA"
                | "LOCALAPPDATA",
            ) => cfg!(windows),
            _ => false,
        });
    }
}

/// The single environment of every Shell launch path (pipes, PTY and Windows
/// LPAC) on every platform. Paths use the spelling programs understand.
pub(super) fn agent_shell_environment(
    bash_program: &Path,
    execution_scope: &str,
    terminal: bool,
    execution_path: &str,
    workspace_root: &Path,
    temporary: &Path,
    files: &crate::file_access::FileAccessScope,
) -> KernelResult<AgentShellEnvironment> {
    use crate::file_access::process_visible_path as visible;
    let workspace = execution_scope == "workspace";
    let mut values: Vec<(OsString, OsString)> = Vec::new();
    let mut set = |key: &str, value: OsString| {
        // Windows environment names are case-insensitive; Unix names are not.
        values.retain(|(existing, _)| {
            if cfg!(windows) {
                !existing.eq_ignore_ascii_case(key)
            } else {
                existing != key
            }
        });
        values.push((key.into(), value));
    };
    if workspace {
        for key in AGENT_SHELL_ENV_ALLOWLIST
            .iter()
            .filter(|key| **key != "PATH")
        {
            if let Some(value) = std::env::var_os(key) {
                set(key, value);
            }
        }
        // Network approval belongs to this call. Offline workspace commands
        // must not receive a previous call's proxy settings or credentials.
        if files.network_access {
            let mappings = std::env::var("WSLENV").unwrap_or_default();
            for key in crate::shell_environment::PROXY_VARIABLES {
                let mut value = std::env::var_os(key);
                // WSL can import only the exact Windows spelling and leave
                // the other alias empty. Only fill paired /u mappings.
                if cfg!(target_os = "linux") && value.as_ref().is_none_or(|v| v.is_empty()) {
                    let upper = key.to_ascii_uppercase();
                    let lower = key.to_ascii_lowercase();
                    let mapped = |name: &str| {
                        mappings
                            .split(':')
                            .any(|entry| entry.strip_suffix("/u") == Some(name))
                    };
                    if mapped(&upper) && mapped(&lower) {
                        value = std::env::var_os(if key == upper { lower } else { upper });
                    }
                }
                if let Some(value) = value {
                    set(key, value);
                }
            }
        }
    }
    set("PATH", execution_path.into());
    set(
        "TERM",
        if terminal { "xterm-256color" } else { "dumb" }.into(),
    );
    set("SHELL", bash_program.into());
    set("NO_COLOR", "1".into());
    set("CLICOLOR", "0".into());
    set("ACHBIT_AGENT_SHELL", "1".into());
    set("ACHBIT_WORKSPACE_ROOT", visible(workspace_root).into());
    for key in ["TMPDIR", "TMP", "TEMP"] {
        set(key, visible(temporary).into());
    }
    // A tool command has no person at a prompt: fail instead of waiting for one.
    set("GIT_TERMINAL_PROMPT", "0".into());
    set("GCM_INTERACTIVE", "never".into());
    // UTF-8 output on every platform, including Windows ANSI code pages.
    if std::env::var_os("PYTHONUTF8").is_none() {
        set("PYTHONUTF8", "1".into());
    }
    if workspace {
        let home = files.home.as_deref().unwrap_or(temporary);
        fs::create_dir_all(home)
            .map_err(|error| KernelError::Other(format!("Create Agent home: {error}")))?;
        set("HOME", visible(home).into());
        set("XDG_CONFIG_HOME", visible(&home.join("config")).into());
        set("GIT_OPTIONAL_LOCKS", "0".into());
        #[cfg(windows)]
        {
            for (key, directory) in [
                ("APPDATA", home.join("AppData").join("Roaming")),
                ("LOCALAPPDATA", home.join("AppData").join("Local")),
            ] {
                fs::create_dir_all(&directory).map_err(|error| {
                    KernelError::Other(format!("Create Agent application data: {error}"))
                })?;
                set(key, visible(&directory).into());
            }
            set("USERPROFILE", visible(home).into());
        }
        match files.cache.as_deref() {
            Some(cache) => {
                for (key, value) in shared_cache_environment(cache)? {
                    set(key, visible(&value).into());
                }
            }
            None => set("XDG_CACHE_HOME", visible(&home.join("cache")).into()),
        }
        for (key, path) in crate::shell_environment::toolchain_homes() {
            set(key, visible(&path).into());
        }
    }
    Ok(AgentShellEnvironment {
        clear: workspace,
        values,
    })
}

/// Package caches shared by workspace Shells of every Session. Cargo receives
/// the user's registry configuration (mirrors), never credentials.
fn shared_cache_environment(cache: &Path) -> KernelResult<Vec<(&'static str, PathBuf)>> {
    let entries = [
        ("XDG_CACHE_HOME", cache.join("xdg")),
        ("NPM_CONFIG_CACHE", cache.join("npm")),
        ("YARN_CACHE_FOLDER", cache.join("yarn")),
        ("PIP_CACHE_DIR", cache.join("pip")),
        ("GOMODCACHE", cache.join("go").join("mod")),
        ("GOCACHE", cache.join("go").join("build")),
        ("NUGET_PACKAGES", cache.join("nuget")),
        ("CARGO_HOME", cache.join("cargo")),
    ];
    for (_, directory) in &entries {
        fs::create_dir_all(directory).map_err(|error| {
            KernelError::Other(format!(
                "Create shared Shell cache {}: {error}",
                directory.display()
            ))
        })?;
    }
    let user_cargo = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|home| PathBuf::from(home).join(".cargo"))
        });
    cargo_config::refresh(user_cargo.as_deref(), &cache.join("cargo")).map_err(|error| {
        KernelError::Other(format!(
            "Prepare workspace Cargo registry settings: {error}"
        ))
    })?;
    Ok(entries.into_iter().collect())
}

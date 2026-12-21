use crate::executors::WorkspaceWriteTarget;
use achbit_kernel_abi::{KernelError, KernelResult};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Check the captured kind and canonical path before adding a project Skill to a call's read scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillReadScope {
    Entry(PathBuf),
    Bundle(PathBuf),
}

impl SkillReadScope {
    pub fn current_path(&self) -> Option<&Path> {
        let (path, directory) = match self {
            Self::Entry(path) => (path, false),
            Self::Bundle(path) => (path, true),
        };
        let meta = std::fs::symlink_metadata(path).ok()?;
        ((if directory {
            meta.is_dir()
        } else {
            meta.is_file()
        }) && path.canonicalize().ok()?.as_path() == path)
            .then_some(path.as_path())
    }
}

/// A Kernel-generated binding, not part of the agent's input schema. Use text
/// for volume/file identities so a JSON round trip never rounds a 64-bit ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitTagGrant {
    pub metadata: PathBuf,
    pub directory_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creation: Option<GitTagCreation>,
}

/// Exact create-only transaction. No options, quoting, shell expressions,
/// abbreviated object names, nested refs or replacement of existing refs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GitTagCreation {
    pub name: String,
    pub oid: String,
}

impl GitTagCreation {
    pub fn from_invocation(
        input: &achbit_kernel_tools::kernel_internal::KernelCanonicalInvocation,
    ) -> Option<Self> {
        use achbit_kernel_tools::kernel_internal::KernelCanonicalInvocation::*;
        match input {
            ProcessShell {
                command,
                workspace_mode,
                execution_scope,
                terminal: None,
                request_host_permission: None,
                ..
            }
            | ProcessPowerShell {
                command,
                workspace_mode,
                execution_scope,
                terminal: None,
                request_host_permission: None,
                ..
            } if workspace_mode.as_str() == "read" && execution_scope.as_str() == "workspace" => {
                Self::parse(command)
            }
            _ => None,
        }
    }

    pub fn parse(command: &str) -> Option<Self> {
        let words: Vec<_> = command.split(' ').collect();
        let (name, oid) = match words.as_slice() {
            ["git", "tag", name, oid] => (*name, *oid),
            ["git", "update-ref", reference, oid, "0000000000000000000000000000000000000000"] => {
                (reference.strip_prefix("refs/tags/")?, *oid)
            }
            _ => return None,
        };
        let base = name.split('.').next()?.to_ascii_uppercase();
        if !name.as_bytes().first()?.is_ascii_alphanumeric()
            || name.len() > 128
            || name.contains("..")
            || name.ends_with('.')
            || name.to_ascii_lowercase().ends_with(".lock")
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            || matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (base.len() == 4
                && (base.starts_with("COM") || base.starts_with("LPT"))
                && base.as_bytes()[3].is_ascii_digit())
            || oid.len() != 40
            || !oid.bytes().all(|b| b.is_ascii_hexdigit())
            || oid.bytes().all(|b| b == b'0')
        {
            return None;
        }
        Some(Self {
            name: name.into(),
            oid: oid.to_ascii_lowercase(),
        })
    }
}

#[cfg(test)]
#[test]
fn tag_creation_only_accepts_a_literal_new_ref_and_full_object_name() {
    let id = "f".repeat(40);
    let valid = GitTagCreation::parse(&format!("git tag v1.0-rc_2 {id}")).unwrap();
    assert_eq!(
        GitTagCreation::parse(&format!(
            "git update-ref refs/tags/v1.0-rc_2 {id} {}",
            "0".repeat(40)
        )),
        Some(valid)
    );
    for name in [
        "", "a.lock", "-f", "foo..bar", "a/b", "a\\b", "foo:bar", "a.", "a.LOCK", "nul",
        "COM1.txt", "x;y", "$env:T", "lpt2", "..", "x\n",
    ] {
        assert!(GitTagCreation::parse(&format!("git tag {name} {id}")).is_none());
    }
    for s in [
        format!("git tag v1 {id}; echo bad"),
        format!("git update-ref refs/tags/v1 {id}"),
        format!("git tag v1 {}", "0".repeat(40)),
        "git tag v1 HEAD".into(),
    ] {
        assert!(GitTagCreation::parse(&s).is_none());
    }
}

/// Resolved by Kernel admission; model requests are not execution grants.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileAccessScope {
    /// Kernel-selected backend; also transported to a WSL worker with this scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_backend: Option<String>,
    #[serde(default)]
    pub network_access: bool,
    /// Captured by admission, for distinct non-propagating Windows metadata grants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_tag_grant: Option<GitTagGrant>,
    pub read: Vec<PathBuf>,
    pub write: Vec<WorkspaceWriteTarget>,
    pub read_only: Vec<PathBuf>,
    pub home: Option<PathBuf>,
    /// Entries of `read` that only help programs start (PATH, toolchain homes,
    /// runtime roots). A platform that cannot grant one skips it instead of
    /// refusing the whole Shell; the skipped path is reported.
    #[serde(default)]
    pub best_effort_read: Vec<PathBuf>,
    /// Shared, writable tool cache for workspace Shells (npm, pip, cargo, ...).
    /// It is also one of `write`; this field only names it for the environment.
    #[serde(default)]
    pub cache: Option<PathBuf>,
}

impl FileAccessScope {
    pub fn workspace(root: &Path) -> KernelResult<Self> {
        let mut scope = Self {
            read: std::iter::once(root.to_path_buf())
                .chain(system_read_paths())
                .collect(),
            read_only: git_metadata(root)?,
            ..Self::default()
        };
        scope.read.extend(scope.read_only.clone());
        Ok(scope)
    }

    pub fn protects(&self, path: &Path) -> bool {
        self.read_only.iter().any(|root| path.starts_with(root))
    }

    /// Check that the admitted Kernel scope can be implemented with positive
    /// sandbox grants. This does not approve resources or inspect Shell scripts.
    pub(crate) fn validate_sandbox_write_roots<'a>(
        &self,
        writes: impl IntoIterator<Item = &'a Path>,
    ) -> KernelResult<()> {
        if self.read_only.is_empty() {
            return Ok(());
        }
        for path in writes {
            let path = resolve_path(path)?;
            for protected in &self.read_only {
                let protected = resolve_path(protected)?;
                let covers_protected = protected != path && protected.starts_with(&path);
                let unapproved_inside = path.starts_with(&protected)
                    && !self.write.iter().any(|grant| {
                        path == grant.path || (grant.directory && path.starts_with(&grant.path))
                    });
                if covers_protected || unapproved_inside {
                    return Err(KernelError::Structured {
                        code: "workspace_shell_write_scope_protected",
                        stage: "execution",
                        message: "The admitted write scope overlaps a protected path and cannot be enforced by the sandbox. Narrow the write scope to directories that do not contain protected subtrees.".into(),
                        details: serde_json::json!({"writePath": path, "protectedPath": protected}),
                    });
                }
            }
        }
        Ok(())
    }
}

/// The spelling of a canonical path handed to programs (environment, argv, cwd).
/// Windows canonical paths are verbatim (`\\?\C:\...`); shells and many tools
/// treat that as a UNC location, so pass the equivalent Win32 path instead.
/// Permission checks keep using the canonical path.
pub fn process_visible_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            let text = path.to_string_lossy();
            match prefix.kind() {
                Prefix::VerbatimDisk(_) => return PathBuf::from(&text[4..]),
                Prefix::VerbatimUNC(_, _) => return PathBuf::from(format!(r"\\{}", &text[8..])),
                _ => {}
            }
        }
    }
    path.to_path_buf()
}

pub fn resolve_path(path: &Path) -> KernelResult<PathBuf> {
    if !path.is_absolute() {
        return Err(KernelError::InvalidCommand(
            "File access requires an absolute path.".into(),
        ));
    }
    canonicalize_with_missing_tail(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            KernelError::InvalidCommand(format!("Cannot resolve {}", path.display()))
        } else {
            KernelError::Other(format!("Resolve {}: {error}", path.display()))
        }
    })
}

pub(crate) fn canonicalize_with_missing_tail(path: &Path) -> std::io::Result<PathBuf> {
    let mut existing = path;
    let mut tail = Vec::new();
    loop {
        match existing.canonicalize() {
            Ok(mut resolved) => {
                for part in tail.iter().rev() {
                    resolved.push(part);
                }
                return Ok(resolved);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let (Some(name), Some(parent)) = (existing.file_name(), existing.parent()) else {
                    return Err(error);
                };
                // Windows reports PATH_NOT_FOUND for a child of a regular file.
                // Only a missing directory chain can be a future write target.
                #[cfg(windows)]
                match parent.metadata() {
                    Ok(meta) if !meta.is_dir() => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::NotADirectory,
                            error,
                        ));
                    }
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
                tail.push(name.to_os_string());
                existing = parent;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Whole .git, refs/replace, objects/info, configuration, hooks and credentials
/// are deliberately absent. File replacement directly under .git requires a
/// separate design: never grant the containing directory for a lock file.
pub fn git_metadata_area(area: &str) -> bool {
    achbit_kernel_tools::kernel_internal::WINDOWS_GIT_METADATA_AREAS.contains(&area)
}

pub fn git_metadata(root: &Path) -> KernelResult<Vec<PathBuf>> {
    let entry = root.join(".git");
    if !entry.exists() {
        return Ok(Vec::new());
    }
    let mut paths = vec![entry.clone()];
    let git_dir = if entry.is_file() {
        let text = std::fs::read_to_string(&entry)
            .map_err(|error| KernelError::Other(format!("Read .git: {error}")))?;
        let path = text
            .trim()
            .strip_prefix("gitdir: ")
            .ok_or_else(|| KernelError::InvalidCommand("Invalid .git file.".into()))?;
        resolve_path(&root.join(path))?
    } else {
        entry
            .canonicalize()
            .map_err(|error| KernelError::Other(error.to_string()))?
    };
    paths.push(git_dir.clone());
    match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(path) => paths.push(resolve_path(&git_dir.join(path.trim()))?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(KernelError::Other(format!(
                "Read Git common directory: {error}"
            )))
        }
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// Platform files needed to start ordinary command-line tools, excluding user data.
pub fn system_read_paths() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    return macos_system_read_paths();
    #[cfg(target_os = "linux")]
    let paths = [
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
        "/lib64",
        "/etc/ld.so.cache",
        "/etc/alternatives",
        "/etc/ssl/certs",
        "/etc/ssl/openssl.cnf",
        "/etc/hosts",
        "/etc/resolv.conf",
        "/etc/services",
        "/etc/passwd",
        "/etc/group",
        "/etc/nsswitch.conf",
        "/etc/localtime",
    ];
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let paths: [&str; 0] = [];
    #[cfg(not(target_os = "macos"))]
    paths
        .into_iter()
        .map(PathBuf::from)
        .filter(|path| path.exists())
        .collect()
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn macos_system_read_paths() -> Vec<PathBuf> {
    [
        "/System",
        "/usr",
        "/bin",
        "/sbin",
        "/Library/Apple",
        "/Library/Developer",
        "/private/etc/passwd",
        "/private/etc/group",
        "/private/etc/gitconfig",
        "/private/etc/localtime",
        "/private/etc/ssl/cert.pem",
        "/private/etc/ssl/openssl.cnf",
        "/private/etc/hosts",
        "/private/etc/resolv.conf",
        "/private/etc/services",
        "/private/var/db/dyld",
        "/private/var/select",
        "/private/var/select/developer_dir",
        "/dev",
    ]
    .into_iter()
    .flat_map(|path| macos_path_spellings(Path::new(path)))
    // Missing system files are legitimate probes: return ENOENT rather than
    // rejecting the read before the tool can apply its normal missing-file logic.
    .collect()
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn macos_path_spellings(path: &Path) -> Vec<PathBuf> {
    // SBPL always consumes POSIX paths, including when testing on Windows.
    fn spelling(root: &str, suffix: &Path) -> PathBuf {
        let mut path = std::ffi::OsString::from(root);
        if !suffix.as_os_str().is_empty() {
            path.push("/");
            path.push(suffix);
        }
        PathBuf::from(path)
    }

    let mut paths = vec![path.to_path_buf()];
    for (canonical, alias) in [
        ("/private/etc", "/etc"),
        ("/private/var", "/var"),
        ("/private/tmp", "/tmp"),
    ] {
        if let Ok(suffix) = path.strip_prefix(canonical) {
            paths.push(spelling(alias, suffix));
        } else if let Ok(suffix) = path.strip_prefix(alias) {
            paths.push(spelling(canonical, suffix));
        }
    }
    paths
}

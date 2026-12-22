//! Keep a live reference to the exact scratch directory through command cleanup.
use super::combine_shell_results;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use super::shell_guardian;
use achbit_kernel_abi::{KernelError, KernelResult};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

// Some shared mounts recycle inode numbers between lookups, even across chmod.
// Hold this handle in each owner until cleanup, including after a Host exit.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn pin_directory(path: &Path) -> std::io::Result<(fs::File, (u64, u64))> {
    let directory = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    let meta = directory.metadata()?;
    Ok((directory, (meta.dev(), meta.ino())))
}

pub(super) struct AgentShellTempDir {
    path: PathBuf,
    pub(super) scope: String,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(super) identity: (u64, u64),
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    directory: fs::File,
    active: bool,
}

impl AgentShellTempDir {
    #[cfg(any(windows, target_os = "macos", test))]
    pub(super) fn create(root: Option<&Path>, process_scope_id: &str) -> KernelResult<Self> {
        Self::create_traced(root, process_scope_id, None)
    }

    pub(super) fn create_traced(
        root: Option<&Path>,
        process_scope_id: &str,
        mut trace: Option<&mut super::Trace<'_>>,
    ) -> KernelResult<Self> {
        if let Some(trace) = trace.as_deref_mut() {
            trace.at(super::Phase::Resolve, "createScratch");
        }
        let root = root
            .map(Path::to_path_buf)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&root).map_err(|error| {
            KernelError::Other(format!(
                "create shell temporary root {}: {error}",
                root.display()
            ))
        })?;
        let path = root.join(format!("achbit-agent-shell-{process_scope_id}"));
        #[cfg(unix)]
        let created = fs::DirBuilder::new().mode(0o700).create(&path);
        #[cfg(not(unix))]
        let created = fs::create_dir(&path);
        created.map_err(|error| {
            KernelError::Other(format!(
                "create bash temporary directory {}: {error}",
                path.display()
            ))
        })?;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let (directory, identity) = pin_directory(&path)
            .map_err(|e| KernelError::Other(format!("read Shell scratch identity: {e}")))?;
        let mut temporary = Self {
            path,
            scope: process_scope_id.to_owned(),
            active: true,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            identity,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            directory,
        };
        let initialized = (|| {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            temporary
                .directory
                .set_permissions(fs::Permissions::from_mode(0o700))
                .map_err(|error| {
                    KernelError::Other(format!(
                        "secure bash temporary directory {}: {error}",
                        temporary.path.display()
                    ))
                })?;
            temporary.path = temporary.path.canonicalize().map_err(|error| {
                KernelError::Other(format!(
                    "canonicalize bash temporary directory {}: {error}",
                    temporary.path.display()
                ))
            })?;
            Ok(())
        })();
        if let Err(error) = initialized {
            let cleanup = temporary.cleanup();
            if let Some(trace) = trace {
                trace.at(super::Phase::Launch, "initializeScratch");
                trace.record_temp_cleanup(&cleanup);
            }
            return combine_shell_results(Err(error), cleanup).map(|(value, ())| value);
        }
        if let Some(trace) = trace {
            trace.at(super::Phase::Launch, "prepare");
        }
        Ok(temporary)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn remove(&mut self) -> std::io::Result<()> {
        if self.active {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            let removed =
                shell_guardian::remove_owned(&self.path, self.identity.0, self.identity.1);
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            let removed = fs::remove_dir_all(&self.path);
            match removed {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            self.active = false;
        }
        Ok(())
    }

    pub(super) fn cleanup(&mut self) -> KernelResult<()> {
        self.remove().map_err(|error| {
            KernelError::Other(format!(
                "remove bash temporary directory {}: {error}",
                self.path.display()
            ))
        })
    }
}

impl Drop for AgentShellTempDir {
    fn drop(&mut self) {
        if let Err(error) = self.cleanup() {
            eprintln!("{error}");
        }
    }
}

#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn invalid_scratch_root_fails_before_any_directory_or_child_is_owned() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut trace = super::super::Trace::prepared("windows-mxc", false);
        let result =
            AgentShellTempDir::create_traced(Some(file.path()), "invalid", Some(&mut trace));
        let error = trace.error(result.err().unwrap());
        assert!(error.to_string().contains("create shell temporary root"));
        let KernelError::Structured { details, .. } = error else {
            panic!("{error}")
        };
        let facts = &details["sandbox"];
        assert_eq!(facts["operation"], "createScratch");
        assert_eq!(facts["commandStarted"], "no");
        assert!(facts.get("tempCleanup").is_none());
        assert!(file.path().is_file());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn scratch_cleanup_is_idempotent_when_another_owner_has_finished() {
        let scope = super::super::new_process_scope_id();
        let mut temp = AgentShellTempDir::create(None, &scope).unwrap();
        let (handle, identity) = pin_directory(temp.path()).unwrap();
        assert_eq!(identity, temp.identity);
        assert_eq!(handle.metadata().unwrap().mode() & 0o777, 0o700);
        fs::write(temp.path().join("output"), "done").unwrap();
        shell_guardian::remove_owned(temp.path(), identity.0, identity.1).unwrap();
        temp.cleanup().unwrap();
        assert!(!temp.path().exists());
    }
}

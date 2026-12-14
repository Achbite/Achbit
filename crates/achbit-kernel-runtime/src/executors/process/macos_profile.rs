use super::*;

#[cfg(any(target_os = "macos", test))]
pub(super) fn macos_workspace_profile(
    workspace_root: &Path,
    temporary_root: &Path,
    process_scope_id: &str,
    workspace_mode: &str,
    writable_targets: Option<&[WorkspaceWriteTarget]>,
    files: &crate::file_access::FileAccessScope,
    system_temporary: Option<&Path>,
) -> KernelResult<String> {
    crate::workspace_sandbox::validate_write_scope(
        workspace_root,
        workspace_mode,
        writable_targets,
        temporary_root,
        files,
    )?;
    let escaped_workspace = macos_sandbox_path(workspace_root, "workspace")?;
    let escaped_temporary = macos_sandbox_path(temporary_root, "temporary directory")?;
    if process_scope_id.is_empty()
        || !process_scope_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
    {
        return Err(KernelError::InvalidCommand(
            "bash scope identity is invalid".to_string(),
        ));
    }
    let workspace_write_rule = match workspace_mode {
        "read" => String::new(),
        "write" => match writable_targets {
            None => format!("\n(allow file-write* (subpath \"{escaped_workspace}\"))"),
            Some(targets) => {
                let mut rules = String::new();
                for target in targets {
                    let path = macos_sandbox_path(&target.path, "Plan write target")?;
                    let matcher = if target.directory {
                        "subpath"
                    } else {
                        "literal"
                    };
                    rules.push_str(&format!("\n(allow file-write* ({matcher} \"{path}\"))"));
                }
                rules
            }
        },
        _ => {
            return Err(KernelError::InvalidCommand(
                "bash workspaceMode must be read or write".to_string(),
            ))
        }
    };
    let mut rules = String::new();
    // Traversal may inspect ancestors, but grants no reads of their other children.
    let ancestors: std::collections::BTreeSet<_> = files
        .read
        .iter()
        .map(PathBuf::as_path)
        .chain(files.write.iter().map(|target| target.path.as_path()))
        .chain(std::iter::once(temporary_root))
        .flat_map(|path| path.ancestors().skip(1))
        .collect();
    for path in ancestors {
        let escaped = macos_sandbox_path(path, "resource ancestor")?;
        rules.push_str(&format!(
            "\n(allow file-read-metadata (literal \"{escaped}\"))"
        ));
    }
    for path in &files.read {
        let escaped = macos_sandbox_path(path, "read path")?;
        let matcher = if path.is_dir() { "subpath" } else { "literal" };
        rules.push_str(&format!("\n(allow file-read* ({matcher} \"{escaped}\"))"));
    }
    for target in &files.write {
        let escaped = macos_sandbox_path(&target.path, "write path")?;
        let matcher = if target.directory {
            "subpath"
        } else {
            "literal"
        };
        rules.push_str(&format!(
            "\n(allow file-read* file-write* ({matcher} \"{escaped}\"))"
        ));
    }
    for path in &files.read_only {
        let escaped = macos_sandbox_path(path, "read-only path")?;
        let matcher = if path.is_dir() { "subpath" } else { "literal" };
        let mut exceptions = String::new();
        for grant in files
            .write
            .iter()
            .filter(|grant| grant.path.starts_with(path))
        {
            let target = macos_sandbox_path(&grant.path, "approved write path")?;
            let kind = if grant.directory {
                "subpath"
            } else {
                "literal"
            };
            exceptions.push_str(&format!(" ({kind} \"{target}\")"));
        }
        let filter = if exceptions.is_empty() {
            format!("({matcher} \"{escaped}\")")
        } else {
            format!(
                "(require-all ({matcher} \"{escaped}\") (require-not (require-any{exceptions})))"
            )
        };
        rules.push_str(&format!("\n(deny file-write* {filter})"));
    }
    if let Some(directory) = system_temporary {
        // xcrun locates its cache through confstr, independently of TMPDIR.
        // It owns these shared toolchain cache files; other host scratch stays
        // inaccessible and is never cleaned up by an Agent command lifecycle.
        for path in crate::file_access::macos_path_spellings(directory) {
            for ancestor in path.ancestors() {
                let escaped = macos_sandbox_path(ancestor, "toolchain cache ancestor")?;
                rules.push_str(&format!(
                    "\n(allow file-read-metadata (literal \"{escaped}\"))"
                ));
            }
            let pattern = macos_xcrun_cache_pattern(&path)?;
            // SBPL regex literals preserve regex escapes; ordinary string
            // escaping would turn an escaped path character into a backslash.
            let escaped = pattern.replace('"', "\\\"");
            let directory = macos_sandbox_path(&path, "toolchain cache")?;
            let cache = directory.trim_end_matches('/');
            rules.push_str(&format!(
                "\n(allow file-read* file-write* (literal \"{cache}/xcrun_db\") (regex #\"{escaped}\"))"
            ));
        }
    }
    let base = include_str!("../macos_workspace.sbpl").replace(
        "(deny network*)",
        if files.network_access {
            ""
        } else {
            "(deny network*)"
        },
    );
    Ok(format!(
        "{base}{workspace_write_rule}{rules}\n(allow file-read* file-write* (subpath \"{escaped_temporary}\"))\n(deny mach-lookup (global-name \"{process_scope_id}\"))"
    ))
}

#[cfg(target_os = "macos")]
pub(super) fn macos_user_temporary_directory() -> KernelResult<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let size = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, std::ptr::null_mut(), 0) };
    if size == 0 {
        return Err(KernelError::Other(format!(
            "Read macOS user temporary directory: {}",
            std::io::Error::last_os_error()
        )));
    }
    let mut buffer = vec![0u8; size];
    let written = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buffer.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size || buffer.last() != Some(&0) {
        return Err(KernelError::Other(
            "macOS user temporary directory changed during lookup".into(),
        ));
    }
    let path = Path::new(std::ffi::OsStr::from_bytes(&buffer[..size - 1]));
    crate::file_access::resolve_path(path)
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn macos_xcrun_cache_pattern(directory: &Path) -> KernelResult<String> {
    macos_sandbox_path(directory, "toolchain cache directory")?;
    let directory = directory.to_str().expect("validated UTF-8 path");
    Ok(format!(
        "^{}/xcrun_db-[^/]+$",
        regex::escape(directory.trim_end_matches('/'))
    ))
}

#[cfg(any(target_os = "macos", test))]
fn macos_sandbox_path(path: &Path, label: &str) -> KernelResult<String> {
    let path = path.to_str().ok_or_else(|| {
        KernelError::InvalidCommand(format!("bash {label} path is not valid UTF-8"))
    })?;
    if path.chars().any(char::is_control) {
        return Err(KernelError::InvalidCommand(format!(
            "bash {label} path contains control characters"
        )));
    }
    Ok(path.replace('\\', "\\\\").replace('"', "\\\""))
}

use std::path::{Path, PathBuf};

/// Codex InstallContext locates the runtime using codex-package.json and the
/// official package's bin/ or codex-resources/ helper. Bind individual files so
/// other contents of a package or its enclosing application stay private.
pub(super) fn runtime_files(executable: &Path) -> Vec<PathBuf> {
    let Some(dir) = executable.parent() else {
        return Vec::new();
    };
    let package = if executable.ends_with("CodexCLI.app/Contents/MacOS/codex") {
        dir.ancestors().nth(3)
    } else if executable.ends_with("bin/codex") || executable.ends_with("codex-resources/codex") {
        dir.parent()
    } else {
        None
    };
    let Some(root) = package.filter(|root| root.join("codex-package.json").is_file()) else {
        return confined_file(dir, "codex-code-mode-host")
            .into_iter()
            .collect();
    };
    [
        "codex-package.json",
        "bin/codex-code-mode-host",
        "codex-resources/codex-code-mode-host",
        "CodexCLI.app/Contents/MacOS/codex",
    ]
    .iter()
    .filter_map(|name| confined_file(root, name))
    .collect()
}

fn confined_file(root: &Path, name: &str) -> Option<PathBuf> {
    let path = root.join(name);
    let resolved = path.canonicalize().ok()?;
    (resolved.starts_with(root) && resolved.is_file()).then_some(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn codex_signed_bundle_exposes_manifest_and_real_sidecar_only() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("release");
        let bin = root.join("bin");
        let mac = root.join("CodexCLI.app/Contents/MacOS");
        let resources = root.join("codex-resources");
        for dir in [&bin, &mac, &resources] {
            fs::create_dir_all(dir).unwrap();
        }
        let exe = mac.join("codex");
        let manifest = root.join("codex-package.json");
        let helper = bin.join("codex-code-mode-host");
        let stray = temp.path().join("outside");
        for path in [&exe, &manifest, &helper, &stray, &bin.join("unrelated")] {
            fs::write(path, b"fixture").unwrap();
        }
        symlink(stray, resources.join("codex-code-mode-host")).unwrap();
        let expected = vec![manifest, helper, exe.clone()];
        assert_eq!(runtime_files(&exe), expected);
        assert_eq!(runtime_files(&bin.join("codex")), expected);
    }
}

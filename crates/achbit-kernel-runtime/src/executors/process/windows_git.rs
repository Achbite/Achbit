//! Product-owned Git for native offline Windows workspace calls. Never discover this tool in
//! a workspace, an environment override, the current directory, or the registry.
use crate::file_access::{process_visible_path, FileAccessScope};
use achbit_kernel_abi::{KernelError, KernelResult};
use std::ffi::OsStr;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

fn invalid() -> KernelError {
    KernelError::InvalidCommand("Missing or redirected packaged Windows workspace Git. Repair the Achbit installation; no alternative execution target was selected.".into())
}

pub(super) fn bundled_bin(image: &Path) -> KernelResult<Option<PathBuf>> {
    if !image
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("achbit-kernel.exe"))
    {
        // Cargo and test executables have no distribution resources.
        return Ok(None);
    }
    let mut path = image.parent().ok_or_else(invalid)?.to_path_buf();
    for component in ["libexec", "workspace-git", "bin", "git.exe"] {
        path.push(component);
        let meta = std::fs::symlink_metadata(&path).map_err(|_| invalid())?;
        const REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & REPARSE_POINT != 0
            || if component == "git.exe" {
                !meta.is_file()
            } else {
                !meta.is_dir()
            }
        {
            return Err(invalid());
        }
    }
    Ok(path.parent().map(Path::to_path_buf))
}

pub(super) fn prepare(
    scope: &str,
    files: &mut FileAccessScope,
    prepared: &str,
) -> KernelResult<Option<String>> {
    if scope != "workspace" || files.network_access {
        return Ok(None);
    }
    let image = std::env::current_exe().map_err(|_| invalid())?;
    let Some(bin) = bundled_bin(&image)? else {
        return Ok(None);
    };
    // Only this bin directory is required for executable discovery. No read of
    // its installation parent, user Git config or credentials is added here.
    let visible = process_visible_path(&bin);
    let path = std::env::join_paths(
        std::iter::once(visible.clone())
            .chain(std::env::split_paths(OsStr::new(prepared)).filter(|p| *p != visible)),
    )
    .map_err(|_| invalid())?
    .into_string()
    .map_err(|_| invalid())?;
    if !files.read.contains(&bin) {
        files.read.push(bin);
    }
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packaged_lookup_is_required_and_anchored_but_source_builds_have_no_bundle() {
        let temp =
            std::env::temp_dir().join(format!("achbit-workspace-git-{}", std::process::id()));
        std::fs::create_dir(&temp).unwrap();
        let kernel = temp.join("achbit-kernel.exe");
        assert!(bundled_bin(&temp.join("cargo-test.exe")).unwrap().is_none());
        assert!(bundled_bin(&kernel).is_err());
        let bin = temp.join("libexec/workspace-git/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("git.exe"), b"fixture").unwrap();
        assert_eq!(bundled_bin(&kernel).unwrap(), Some(bin));
        std::fs::remove_dir_all(temp).unwrap();
    }
}

//! Cache invalidation for the two programs used by the Darwin support check.
//! File identity is a freshness hint, never an authorization or a signature.
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Executable {
    device: u64,
    inode: u64,
    size: u64,
    mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Executable {
    fn inspect(path: &Path, label: &str) -> Result<Self, String> {
        let meta = path
            .metadata()
            .map_err(|error| format!("Cannot inspect {label}: {error}"))?;
        if !meta.is_file() || meta.mode() & 0o111 == 0 {
            return Err(format!("{label} is not an executable file"));
        }
        Ok(Self {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
            mode: meta.mode(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

#[cfg(target_os = "macos")]
pub(super) fn probe_programs(shell: &Path) -> Result<[Executable; 2], String> {
    let launcher = super::MACOS_SANDBOX_EXEC;
    Ok([
        Executable::inspect(Path::new(launcher), launcher)?,
        Executable::inspect(shell, "selected workspace shell")?,
    ])
}

#[cfg(test)]
#[test]
fn replace_or_remove_a_program_at_the_same_path_invalidates_its_check() {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let program = tmp.path().join("bash");
    let replacement = tmp.path().join("replacement");
    let inspect = || Executable::inspect(&program, "probe executable");
    assert!(inspect().unwrap_err().contains("probe executable"));
    for file in [&program, &replacement] {
        fs::write(file, b"fixture").unwrap();
        fs::set_permissions(file, Permissions::from_mode(0o700)).unwrap();
    }
    let cached = inspect().unwrap();
    assert_eq!(inspect().unwrap(), cached);
    fs::rename(replacement, &program).unwrap();
    assert_ne!(inspect().unwrap(), cached);
    fs::set_permissions(&program, Permissions::from_mode(0o600)).unwrap();
    assert!(inspect().unwrap_err().contains("not an executable"));
    fs::remove_file(program.as_path()).unwrap();
    assert!(inspect().is_err());
}

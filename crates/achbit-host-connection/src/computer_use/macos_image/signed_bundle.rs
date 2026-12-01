//! Signed enclosing App validation and publication under the launch slot lock.
use std::{
    ffi::CString,
    fs, io,
    os::unix::ffi::OsStrExt,
    path::Path,
    process::{Command, Output},
};

#[derive(PartialEq, Eq)]
pub(super) struct Signature {
    container: String,
    helper: Option<String>,
}

impl Signature {
    pub(super) fn verified(root: &Path, helper: &Path) -> io::Result<Self> {
        if !fs::symlink_metadata(root)?.is_dir() {
            return Err(io::Error::other("launch bundle must be a directory"));
        }
        checked_output(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "--deep", "--strict"])
                .arg(root),
        )?;
        let container = cdhash(root)?;
        // The parent's designated requirement for nested code can permit
        // another version from the same signer. Match the helper itself too.
        let helper = if helper.as_os_str().is_empty() {
            None
        } else {
            Some(cdhash(&root.join(helper))?)
        };
        Ok(Self { container, helper })
    }
}

fn cdhash(path: &Path) -> io::Result<String> {
    let output = checked_output(
        Command::new("/usr/bin/codesign")
            .args(["--display", "--verbose=3"])
            .arg(path),
    )?;
    let detail = String::from_utf8_lossy(&output.stderr);
    let mut hashes = detail
        .lines()
        .filter_map(|line| line.strip_prefix("CDHash="));
    match (hashes.next(), hashes.next()) {
        (Some(hash), None) if hash.len() == 40 && hash.bytes().all(|c| c.is_ascii_hexdigit()) => {
            Ok(hash.to_owned())
        }
        _ => Err(io::Error::other(format!(
            "invalid code signature hash for {}",
            path.display()
        ))),
    }
}

fn checked_output(command: &mut Command) -> io::Result<Output> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "{} exited with {}: {}",
            command.get_program().to_string_lossy(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output)
}

pub(super) fn stage(source: &Path, staged: &Path) -> io::Result<()> {
    checked_output(Command::new("/bin/cp").arg("-ac").arg(source).arg(staged))?;
    Ok(())
}

pub(super) fn publish(staged: &Path, root: &Path) -> io::Result<()> {
    if !root.try_exists()? {
        return fs::rename(staged, root);
    }
    let src = CString::new(staged.as_os_str().as_bytes())?;
    let dest = CString::new(root.as_os_str().as_bytes())?;
    if unsafe { libc::renamex_np(src.as_ptr(), dest.as_ptr(), libc::RENAME_SWAP) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(libc::ENOTSUP) {
        return Err(error);
    }
    // Without atomic exchange the preparation and executable locks still
    // exclude all readers. The next preparation restores .previous after a crash in the gap.
    let previous = staged.with_file_name(".previous");
    fs::rename(root, &previous)?;
    if let Err(error) = fs::rename(staged, root) {
        fs::rename(&previous, root).map_err(|restore| {
            io::Error::other(format!(
                "publish failed: {error}; restore failed: {restore}"
            ))
        })?;
        return Err(error);
    }
    Ok(())
}

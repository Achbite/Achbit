//! File writes proposed by a sandboxed CLI are published by the Host only after a decision.
use super::{fail, Failure, R};
#[cfg(unix)]
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
#[cfg(unix)]
use serde_json::json;
use serde_json::Value;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::{ffi::OsStr, fs::File, io::Write};

pub(super) fn canonical_target(path: &str) -> R<PathBuf> {
    let path = Path::new(path);
    let name = path
        .file_name()
        .filter(|_| path.is_absolute())
        .ok_or_else(|| Failure("file_write_requires_absolute_file".into()))?;
    let parent = path
        .parent()
        .ok_or_else(|| Failure("file_write_missing_parent".into()))?
        .canonicalize()
        .map_err(io)?;
    Ok(parent.join(name))
}

fn io(e: impl std::fmt::Display) -> Failure {
    Failure(format!("file_write_io: {e}"))
}

#[cfg(unix)]
fn open_parent(path: &Path) -> R<(File, &OsStr)> {
    let name = path
        .file_name()
        .ok_or_else(|| Failure("file_write_missing_name".into()))?;
    let parent = path
        .parent()
        .ok_or_else(|| Failure("file_write_missing_parent".into()))?;
    let fd = fs::open(
        parent,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io)?;
    Ok((fd.into(), name))
}

#[cfg(unix)]
fn observed(parent: &File, name: &OsStr) -> R<Value> {
    let directory = fs::fstat(parent).map_err(io)?;
    let file = match fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(meta) => {
            if FileType::from_raw_mode(meta.st_mode) != FileType::RegularFile {
                return fail("file_write_requires_regular_target");
            }
            json!([
                meta.st_dev,
                meta.st_ino,
                meta.st_size,
                meta.st_ctime,
                meta.st_ctime_nsec,
                meta.st_mode
            ])
        }
        Err(rustix::io::Errno::NOENT) => Value::Null,
        Err(e) => return Err(io(e)),
    };
    Ok(json!({"directory":[directory.st_dev,directory.st_ino],"file":file}))
}

#[cfg(unix)]
pub(super) fn snapshot(path: &Path) -> R<Value> {
    let (parent, name) = open_parent(path)?;
    observed(&parent, name)
}

#[cfg(unix)]
pub(super) fn publish(path: &Path, expected: &Value, content: &str, id: &str) -> R<()> {
    let (parent, name) = open_parent(path)?;
    if observed(&parent, name)? != *expected {
        return fail("file_write_target_changed");
    }
    let temporary = format!(".achbit-write-{id}");
    let mut file = File::from(
        fs::openat(
            &parent,
            temporary.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(io)?,
    );
    let result = (|| {
        file.write_all(content.as_bytes()).map_err(io)?;
        if let Some(mode) = expected["file"].get(5).and_then(Value::as_u64) {
            fs::fchmod(&file, Mode::from_raw_mode((mode & 0o777) as _)).map_err(io)?;
        }
        file.sync_all().map_err(io)?;
        if observed(&parent, name)? != *expected {
            return fail("file_write_target_changed");
        }
        if expected["file"].is_null() {
            fs::linkat(&parent, temporary.as_str(), &parent, name, AtFlags::empty()).map_err(io)?;
        } else {
            fs::renameat(&parent, temporary.as_str(), &parent, name).map_err(io)?;
        }
        Ok(())
    })();
    let _ = fs::unlinkat(&parent, temporary.as_str(), AtFlags::empty());
    result
}
#[cfg(all(not(unix), not(all(windows, feature = "debug-control"))))]
pub(super) fn snapshot(_: &Path) -> R<Value> {
    fail("external_file_write_platform_unavailable")
}
#[cfg(all(not(unix), not(all(windows, feature = "debug-control"))))]
pub(super) fn publish(_: &Path, _: &Value, _: &str, _: &str) -> R<()> {
    fail("external_file_write_platform_unavailable")
}

// Only Debug distributions expose the Host-side create candidate. This does not
// admit official member tool calls or change the release fallback.
#[cfg(all(windows, feature = "debug-control"))]
#[path = "write_target_windows.rs"]
mod windows;
#[cfg(all(windows, feature = "debug-control"))]
pub(super) fn snapshot(path: &Path) -> R<Value> {
    windows::snapshot(path)
}
#[cfg(all(windows, feature = "debug-control"))]
pub(super) fn publish(path: &Path, expected: &Value, content: &str, id: &str) -> R<()> {
    windows::publish(path, expected, content, id)
}

//! Create private directories and remove only recorded children of Host-owned storage.
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, ErrorKind};
use std::path::Path;

#[cfg(target_os = "macos")]
pub(crate) mod macos;

pub(crate) fn create_private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    std::fs::create_dir(path)
}

pub(crate) enum Action<'a> {
    Identify,
    Verify(&'a str),
    Remove(Option<&'a str>),
}

fn changed() -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        "private directory identity or type has changed",
    )
}

fn verify(actual: &str, action: &Action<'_>) -> io::Result<()> {
    match action {
        Action::Identify => Ok(()),
        Action::Verify(expected) | Action::Remove(Some(expected)) if actual == *expected => Ok(()),
        _ => Err(changed()),
    }
}

pub(crate) fn access(
    runtime: &Path,
    root: &Path,
    action: Action<'_>,
) -> io::Result<Option<String>> {
    let bucket = root
        .parent()
        .and_then(Path::file_name)
        .ok_or_else(changed)?;
    let name = root.file_name().ok_or_else(changed)?;
    // Callers independently rebuild these roots from the same Session and registered catalog facts.
    platform::access(runtime, bucket, name, action)
}

#[cfg(unix)]
mod platform {
    use super::*;
    use rustix::fs::{self as at, AtFlags, Dir, FileType, Mode, OFlags};
    use rustix::io::Errno;
    use std::ffi::CStr;
    use std::os::fd::OwnedFd;

    const DIRECTORY: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    fn clear(directory: &File) -> io::Result<()> {
        for entry in Dir::read_from(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if name == c"." || name == c".." {
                continue;
            }
            remove_entry(directory, name)?;
        }
        Ok(())
    }

    fn remove_entry(parent: &File, name: &CStr) -> io::Result<()> {
        match at::openat(parent, name, DIRECTORY, Mode::empty()) {
            Ok(child) => {
                if at::fstat(&child)?.st_dev != at::fstat(parent)?.st_dev {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "private directory crosses a filesystem boundary",
                    ));
                }
                clear(&File::from(child))?;
                at::unlinkat(parent, name, AtFlags::REMOVEDIR)?;
            }
            Err(Errno::NOTDIR | Errno::LOOP) => {
                at::unlinkat(parent, name, AtFlags::empty())?;
            }
            Err(Errno::NOENT) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    pub(super) fn access(
        runtime: &Path,
        bucket: &OsStr,
        name: &OsStr,
        action: Action<'_>,
    ) -> io::Result<Option<String>> {
        let anchor = at::open(runtime, DIRECTORY, Mode::empty())?;
        let store = match at::openat(&anchor, bucket, DIRECTORY, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let child: OwnedFd = match at::openat(&store, name, DIRECTORY, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let directory = File::from(child);
        let initial = at::fstat(&directory)?;
        #[cfg(target_os = "macos")]
        let key = {
            if at::fstat(&anchor)?.st_dev != initial.st_dev
                || at::fstat(&store)?.st_dev != initial.st_dev
            {
                return Err(changed());
            }
            macos::verified_key(&directory, initial.st_dev, initial.st_ino, &action)?
        };
        #[cfg(not(target_os = "macos"))]
        let key = {
            let key = format!("{}:{}", initial.st_dev, initial.st_ino);
            verify(&key, &action)?;
            key
        };
        if matches!(action, Action::Remove(_)) {
            clear(&directory)?;
            let now = at::statat(&store, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if FileType::from_raw_mode(now.st_mode) != FileType::Directory
                || now.st_dev != initial.st_dev
                || now.st_ino != initial.st_ino
            {
                return Err(changed());
            }
            at::unlinkat(&store, name, AtFlags::REMOVEDIR)?;
        }
        Ok(Some(key))
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::*;

    fn open_dir(path: &Path, delete: bool) -> io::Result<File> {
        let share = FILE_SHARE_READ;
        let file = File::options()
            .access_mode(FILE_READ_ATTRIBUTES | if delete { DELETE } else { 0 })
            .share_mode(share)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(changed());
        }
        Ok(file)
    }

    pub(super) fn access(
        runtime: &Path,
        bucket: &OsStr,
        name: &OsStr,
        action: Action<'_>,
    ) -> io::Result<Option<String>> {
        let _anchor = open_dir(runtime, false)?;
        let store = runtime.join(bucket);
        let _store = match open_dir(&store, false) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let path = store.join(name);
        // Pin and verify the exact target before removing children. The parent directories
        // cannot be renamed or replaced by reparse points while their handles are held.
        let child = match open_dir(&path, matches!(action, Action::Remove(_))) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut info = FILE_ID_INFO::default();
        if unsafe {
            GetFileInformationByHandleEx(
                child.as_raw_handle(),
                FileIdInfo,
                (&mut info as *mut FILE_ID_INFO).cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let key = format!("{}:{:x?}", info.VolumeSerialNumber, info.FileId.Identifier);
        verify(&key, &action)?;
        if matches!(action, Action::Remove(_)) {
            for entry in std::fs::read_dir(&path)? {
                let entry = entry?;
                if entry.file_type()?.is_dir()
                    || entry.file_type()?.is_symlink() && entry.path().is_dir()
                {
                    std::fs::remove_dir_all(entry.path())?;
                } else {
                    std::fs::remove_file(entry.path())?;
                }
            }
            let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
            if unsafe {
                SetFileInformationByHandle(
                    child.as_raw_handle(),
                    FileDispositionInfo,
                    (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                    std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Some(key))
    }
}

/// Pin every directory from the Host's runtime through the profile before asking
/// a vendor to remove anything. The scope must be the *same directory* that
/// was captured at admission, not a new profile created at the old path.
#[cfg(all(windows, test, feature = "debug-control"))]
pub(crate) fn pin_cleanup_profile(
    catalog: &Path,
    scope: &str,
    profile: &Path,
) -> Result<Vec<File>, String> {
    use crate::{conversation_catalog::catalog_connection, external_agent::session_home_path};
    let runtime = catalog.parent().ok_or("missing_catalog_directory")?;
    let captured = session_home_path(runtime, scope);
    let root = runtime.canonicalize().map_err(|e| e.to_string())?;
    let owned = session_home_path(&root, scope);
    if !profile.starts_with(&owned) {
        return Err("external_cleanup_profile_outside_scope".into());
    }
    let mut path = root.clone();
    let mut pins = vec![crate::windows_publish::pin_directory(&root).map_err(|e| e.to_string())?];
    for part in profile
        .strip_prefix(&root)
        .map_err(|e| e.to_string())?
        .components()
    {
        let std::path::Component::Normal(name) = part else {
            return Err("external_cleanup_profile_invalid".into());
        };
        path.push(name);
        pins.push(crate::windows_publish::pin_directory(&path).map_err(|e| e.to_string())?);
    }
    let db = catalog_connection(catalog)?;
    let key: Option<String> = db
        .query_row(
            "SELECT file_key FROM session_cleanup_directory_identity
        WHERE session_id=?1 AND path=?2",
            rusqlite::params![scope, captured.to_string_lossy()],
            |r| r.get(0),
        )
        .map_err(|_| "external_cleanup_owner_receipt_missing".to_owned())?;
    if key.is_none()
        || access(runtime, &captured, Action::Identify).map_err(|e| e.to_string())? != key
    {
        return Err("external_cleanup_owner_changed".into());
    }
    Ok(pins)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "achbit-deletion-root-{}-{}-{}",
                std::process::id(),
                crate::now_millis(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn recovery_accepts_removed_roots_and_refuses_new_or_exchanged_directories() {
        let fixture = Fixture::new();
        let runtime = &fixture.0;
        let bucket = runtime.join("attachments");
        let root = bucket.join("member");
        assert_eq!(access(runtime, &root, Action::Identify).unwrap(), None);
        assert_eq!(access(runtime, &root, Action::Remove(None)).unwrap(), None);
        fs::create_dir_all(&root).unwrap();
        assert!(access(runtime, &root, Action::Remove(None)).is_err());
        let identity = access(runtime, &root, Action::Identify).unwrap().unwrap();
        let keep = bucket.join("original");
        fs::rename(&root, &keep).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("sentinel"), b"other owner").unwrap();
        assert!(access(runtime, &root, Action::Remove(Some(&identity))).is_err());
        assert_eq!(fs::read(root.join("sentinel")).unwrap(), b"other owner");
        fs::rename(&root, bucket.join("other")).unwrap();
        fs::rename(keep, &root).unwrap();
        access(runtime, &root, Action::Remove(Some(&identity))).unwrap();
        assert_eq!(
            access(runtime, &root, Action::Remove(Some(&identity))).unwrap(),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn removal_never_follows_a_redirected_store_root_or_nested_link() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::new();
        let runtime = fixture.0.join("agent-runtime");
        let bucket = runtime.join("attachments");
        let root = bucket.join("member");
        let external = fixture.0.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(external.join("member")).unwrap();
        let sentinel = external.join("member/keep");
        fs::write(&sentinel, b"outside").unwrap();
        let identity = access(&runtime, &root, Action::Identify).unwrap().unwrap();
        let original = runtime.join("original-store");
        fs::rename(&bucket, &original).unwrap();
        symlink(&external, &bucket).unwrap();
        assert!(access(&runtime, &root, Action::Remove(Some(&identity))).is_err());
        fs::remove_file(&bucket).unwrap();
        fs::rename(original, &bucket).unwrap();
        let original = bucket.join("original");
        fs::rename(&root, &original).unwrap();
        symlink(external.join("member"), &root).unwrap();
        assert!(access(&runtime, &root, Action::Remove(Some(&identity))).is_err());
        fs::remove_file(&root).unwrap();
        fs::rename(original, &root).unwrap();
        symlink(&external, root.join("nested")).unwrap();
        access(&runtime, &root, Action::Remove(Some(&identity))).unwrap();
        assert!(!root.exists());
        assert_eq!(fs::read(sentinel).unwrap(), b"outside");
    }
}

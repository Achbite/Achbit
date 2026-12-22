//! Publish a single, approved lightweight ref. Never lend the verifier a
//! writable refs directory. Keep repository pins until the lock is closed.
use super::*;
use crate::file_access::GitTagCreation;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write as _};
use std::mem::{offset_of, size_of, size_of_val};
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};

pub(crate) struct TagTransaction<'a> {
    _pins: Vec<Handle>,
    metadata: &'a Path,
    tag: &'a GitTagCreation,
}

#[derive(Debug)]
pub(crate) struct PublishError {
    pub(crate) message: String,
    pub(crate) cancelled: bool,
    pub(crate) cleanup_failed: bool,
}

impl From<String> for PublishError {
    fn from(message: String) -> Self {
        Self {
            message,
            cancelled: false,
            cleanup_failed: false,
        }
    }
}

impl PublishError {
    fn cancelled(message: &str) -> Self {
        Self {
            message: message.into(),
            cancelled: true,
            cleanup_failed: false,
        }
    }
}

fn reject_entry(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(format!(
            "Tag transaction cannot replace or use {}",
            path.display()
        )),
        Err(e) => Err(format!("Check tag destination: {e}")),
    }
}

impl<'a> TagTransaction<'a> {
    pub(crate) fn bind(root: &Path, grant: &'a GitTagGrant) -> Result<Self, String> {
        let tag = grant
            .creation
            .as_ref()
            .ok_or("Missing exact tag creation")?;
        if root.join(".git") != grant.metadata
            || GitTagCreation::parse(&format!("git tag {} {}", tag.name, tag.oid)).as_ref()
                != Some(tag)
        {
            return Err("Tag transaction does not match the selected project or tag".into());
        }
        let (pins, ids) = pin(&grant.metadata, false)?;
        if ids != grant.directory_ids {
            return Err("The approved tag directory identity changed".into());
        }
        let tx = Self {
            _pins: pins,
            metadata: &grant.metadata,
            tag,
        };
        tx.check_layout()?;
        Ok(tx)
    }

    fn check_layout(&self) -> Result<(), String> {
        for name in ["commondir", "reftable"] {
            reject_entry(&self.metadata.join(name))?;
        }
        let objects =
            fs::symlink_metadata(self.metadata.join("objects")).map_err(|e| e.to_string())?;
        if !objects.is_dir() || objects.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err("Missing or redirected Git object store".into());
        }
        reject_entry(&self.metadata.join("refs/tags").join(&self.tag.name))
    }

    /// A loose ref would shadow a packed one. Keep the packed file stable
    /// while publishing. Never create a repository-wide lock for this call.
    fn check_packed(&self) -> Result<Option<File>, String> {
        let mut file = match OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.metadata.join("packed-refs"))
        {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other.map_err(|e| format!("Check packed refs: {e}"))?,
        };
        let meta = file.metadata().map_err(|e| e.to_string())?;
        const LIMIT: u64 = 16 * 1024 * 1024;
        if !meta.is_file()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || meta.len() > LIMIT
        {
            return Err("Unsupported packed refs file".into());
        }
        let mut contents = Vec::new();
        (&mut file)
            .take(LIMIT + 1)
            .read_to_end(&mut contents)
            .map_err(|e| e.to_string())?;
        if contents.len() as u64 > LIMIT {
            return Err("Packed refs exceed size limit".into());
        }
        let wanted = format!("refs/tags/{}", self.tag.name);
        for line in contents.split(|b| *b == b'\n') {
            if matches!(line.first(), None | Some(b'#' | b'^')) {
                continue;
            }
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.get(40) != Some(&b' ') || !line[..40].iter().all(u8::is_ascii_hexdigit) {
                return Err("Expected ordinary SHA-1 packed refs".into());
            }
            let reference = &line[41..];
            if reference.eq_ignore_ascii_case(b"refs/tags")
                || (reference.len() >= wanted.len()
                    && reference[..wanted.len()].eq_ignore_ascii_case(wanted.as_bytes())
                    && matches!(reference.get(wanted.len()), None | Some(b'/')))
            {
                return Err("An existing packed ref conflicts with this tag".into());
            }
        }
        Ok(Some(file))
    }

    pub(crate) fn publish(self, cancelled: impl Fn() -> bool) -> Result<(), PublishError> {
        if cancelled() {
            return Err(PublishError::cancelled(
                "Tag creation cancelled before locking",
            ));
        }
        let dir = self.metadata.join("refs/tags");
        let mut lock = OpenOptions::new()
            .write(true)
            .create_new(true)
            .access_mode(GENERIC_WRITE | DELETE)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir.join(format!("{}.lock", self.tag.name)))
            .map_err(|e| format!("Create exclusive tag lock: {e}"))?;
        let result = (|| {
            self.check_layout()?;
            let _packed = self.check_packed()?;
            lock.write_all(format!("{}\n", self.tag.oid).as_bytes())
                .and_then(|_| lock.sync_all())
                .map_err(|e| format!("Write tag lock: {e}"))?;
            if cancelled() {
                return Err(PublishError::cancelled(
                    "Tag creation cancelled before publication",
                ));
            }
            publish_locked(&lock, &dir.join(&self.tag.name)).map_err(PublishError::from)
        })();
        if let Err(mut reason) = result {
            // Delete only this handle's file. An existing or replacement lock
            // owned by another writer must never be removed by name.
            let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
            if unsafe {
                SetFileInformationByHandle(
                    lock.as_raw_handle(),
                    FileDispositionInfo,
                    (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                    size_of_val(&disposition) as u32,
                )
            } == 0
            {
                reason
                    .message
                    .push_str(&format!(". {}", error("Clean up tag lock")));
                reason.cleanup_failed = true;
            }
            return Err(reason);
        }
        Ok(())
    }
}

fn publish_locked(lock: &File, destination: &Path) -> Result<(), String> {
    let path = wide(destination);
    let bytes = (path.len() - 1) * size_of::<u16>();
    let len = offset_of!(FILE_RENAME_INFO, FileName) + bytes;
    // usize alignment suffices for FILE_RENAME_INFO. A zeroed flags union
    // means ReplaceIfExists = FALSE, including if another writer wins late.
    let mut storage = vec![0usize; len.div_ceil(size_of::<usize>())];
    let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*info).FileNameLength = bytes as u32;
        std::ptr::copy_nonoverlapping(
            path.as_ptr(),
            std::ptr::addr_of_mut!((*info).FileName).cast::<u16>(),
            path.len() - 1,
        );
        if SetFileInformationByHandle(
            lock.as_raw_handle(),
            FileRenameInfo,
            info.cast(),
            len as u32,
        ) == 0
        {
            return Err(error("Publish new tag without replacement"));
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn exact_creation_cleans_its_own_lock_and_never_replaces_a_ref() {
    use std::cell::Cell;
    let root = std::env::temp_dir().join(call_name().unwrap());
    let metadata = root.join(".git");
    let tags = metadata.join("refs/tags");
    fs::create_dir_all(&tags).unwrap();
    fs::create_dir(metadata.join("objects")).unwrap();
    let root = root.canonicalize().unwrap();
    let mut grant = capture_tag_grant(&root.join(".git")).unwrap();
    let oid = "1".repeat(40);
    grant.creation = GitTagCreation::parse(&format!("git tag release {oid}"));
    let tag = tags.join("release");
    let lock = tags.join("release.lock");
    let bind = || TagTransaction::bind(&root, &grant).unwrap();
    let cancelled = bind().publish(|| true).unwrap_err();
    assert!(cancelled.cancelled && !cancelled.cleanup_failed);
    assert!(!tag.exists() && !lock.exists());
    fs::write(&lock, "other").unwrap();
    assert!(bind().publish(|| false).is_err());
    assert_eq!(fs::read(&lock).unwrap(), b"other");
    fs::remove_file(&lock).unwrap();
    let called = Cell::new(false);
    let cancelled = bind().publish(|| called.replace(true)).unwrap_err();
    assert!(cancelled.cancelled && !cancelled.cleanup_failed);
    assert_eq!(
        cancelled.message,
        "Tag creation cancelled before publication"
    );
    assert!(called.get() && !tag.exists() && !lock.exists());
    let packed = metadata.join("packed-refs");
    for conflict in ["release", "release/test", "RELEASE"] {
        fs::write(&packed, format!("{oid} refs/tags/{conflict}\n")).unwrap();
        assert!(bind().publish(|| false).is_err());
        assert!(!tag.exists() && !lock.exists());
    }
    fs::write(&packed, format!("{oid} refs/tags/release1\n")).unwrap();
    // Another creator arrives between the final conflict check and rename.
    assert!(bind()
        .publish(|| {
            if lock.exists() {
                fs::write(&tag, "winner").unwrap();
            }
            false
        })
        .is_err());
    assert_eq!(fs::read(&tag).unwrap(), b"winner");
    assert!(!lock.exists());
    fs::remove_file(&tag).unwrap();
    bind().publish(|| false).unwrap();
    assert_eq!(fs::read_to_string(&tag).unwrap(), format!("{oid}\n"));
    assert!(TagTransaction::bind(&root, &grant).is_err());
    assert!(!lock.exists());
    fs::remove_dir_all(root).unwrap();
}

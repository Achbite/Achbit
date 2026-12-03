//! Open one component at a time relative to the approved NTFS directory handles.
//! The writer can install immutable verified pack files and update one loose ref.
use super::*;
use std::ffi::OsStr;
use std::io;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Component, Prefix};
use windows_sys::{
    Wdk::Foundation::OBJECT_ATTRIBUTES,
    Wdk::Storage::FileSystem as nt,
    Win32::Foundation::{
        RtlNtStatusToDosError, ERROR_NO_MORE_FILES, OBJ_CASE_INSENSITIVE, UNICODE_STRING,
    },
    Win32::Storage::FileSystem::*,
    Win32::System::IO::IO_STATUS_BLOCK,
};

pub(super) type Id = (u64, [u8; 16]);
const PIN_DIRECTORY: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;
const READ_SHARING: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

fn os_status(status: i32) -> io::Result<()> {
    if status < 0 {
        Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ))
    } else {
        Ok(())
    }
}

fn child(
    parent: &File,
    name: &OsStr,
    access: u32,
    share: u32,
    disposition: u32,
    kind: u32,
) -> io::Result<File> {
    let mut words: Vec<u16> = name.encode_wide().collect();
    // No namespace, drive, stream, separator or parent traversal in a relative open.
    if words.is_empty()
        || words.len() > 255
        || words.iter().any(|c| [0, 47, 58, 92].contains(c))
        || name == "."
        || name == ".."
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let length = (words.len() * 2) as u16;
    let mut name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: words.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &mut name,
        Attributes: OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut handle = std::ptr::null_mut();
    let mut result = IO_STATUS_BLOCK::default();
    // All buffers live through this synchronous call. The returned handle has unique ownership.
    os_status(unsafe {
        nt::NtCreateFile(
            &mut handle,
            access | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attributes,
            &mut result,
            std::ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            nt::FILE_OPEN_REPARSE_POINT | nt::FILE_SYNCHRONOUS_IO_NONALERT | kind,
            std::ptr::null(),
            0,
        )
    })?;
    let file = unsafe { File::from_raw_handle(handle) };
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

pub(super) fn id(file: &File) -> Res<Id> {
    let mut info = FILE_ID_INFO::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(LAYOUT);
    }
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

pub(super) fn open_root(path: &Path) -> Res<File> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(LAYOUT);
    };
    let drive = match prefix.kind() {
        Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
        _ => return Err(LAYOUT),
    };
    if !drive.is_ascii_alphabetic() || parts.next() != Some(Component::RootDir) {
        return Err(LAYOUT);
    }
    let root = format!("{}:\\", char::from(drive));
    let wide: Vec<_> = root.encode_utf16().chain(Some(0)).collect();
    if unsafe { GetDriveTypeW(wide.as_ptr()) } != 3 {
        return Err(LAYOUT);
    } // DRIVE_FIXED
    let mut directory = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(root)
        .map_err(|_| LAYOUT)?;
    for part in parts {
        let Component::Normal(name) = part else {
            return Err(LAYOUT);
        };
        directory = child(
            &directory,
            name,
            FILE_LIST_DIRECTORY | FILE_TRAVERSE,
            PIN_DIRECTORY,
            nt::FILE_OPEN,
            nt::FILE_DIRECTORY_FILE,
        )
        .map_err(|_| LAYOUT)?;
    }
    Ok(directory)
}

pub(super) fn dir(parent: &File, name: &str) -> Res<File> {
    child(
        parent,
        name.as_ref(),
        FILE_LIST_DIRECTORY | FILE_TRAVERSE,
        PIN_DIRECTORY,
        nt::FILE_OPEN,
        nt::FILE_DIRECTORY_FILE,
    )
    .map_err(|_| LAYOUT)
}
fn optional(result: io::Result<File>) -> Res<Option<File>> {
    match result {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(LAYOUT),
    }
}
pub(super) fn exists(parent: &File, name: &str) -> Res<bool> {
    Ok(optional(child(
        parent,
        name.as_ref(),
        FILE_READ_ATTRIBUTES,
        READ_SHARING,
        nt::FILE_OPEN,
        0,
    ))?
    .is_some())
}
pub(super) fn file(parent: &File, name: &str) -> Res<Option<File>> {
    optional(child(
        parent,
        name.as_ref(),
        FILE_READ_DATA,
        READ_SHARING,
        nt::FILE_OPEN,
        nt::FILE_NON_DIRECTORY_FILE,
    ))
}
pub(super) fn entries(directory: &File) -> Res<Vec<String>> {
    let mut names = Vec::new();
    // The API emits 64-bit aligned variable-length records and advances the handle's cursor.
    let mut buffer = vec![0u64; 4096];
    let bytes = buffer.len() * size_of::<u64>();
    let mut class = FileIdBothDirectoryRestartInfo;
    loop {
        if unsafe {
            GetFileInformationByHandleEx(
                directory.as_raw_handle(),
                class,
                buffer.as_mut_ptr().cast(),
                bytes as u32,
            )
        } == 0
        {
            return if io::Error::last_os_error().raw_os_error() == Some(ERROR_NO_MORE_FILES as i32)
            {
                Ok(names)
            } else {
                Err(LAYOUT)
            };
        }
        class = FileIdBothDirectoryInfo;
        let mut at = 0;
        loop {
            if at + size_of::<FILE_ID_BOTH_DIR_INFO>() > bytes || at % 8 != 0 {
                return Err(LAYOUT);
            }
            let record = unsafe {
                &*buffer
                    .as_ptr()
                    .cast::<u8>()
                    .add(at)
                    .cast::<FILE_ID_BOTH_DIR_INFO>()
            };
            let len = record.FileNameLength as usize;
            let name_at = at + offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
            if len == 0 || len % 2 != 0 || name_at + len > bytes {
                return Err(LAYOUT);
            }
            let name = unsafe {
                std::slice::from_raw_parts(
                    buffer.as_ptr().cast::<u8>().add(name_at).cast::<u16>(),
                    len / 2,
                )
            };
            let name = String::from_utf16(name).map_err(|_| LAYOUT)?;
            if name != "." && name != ".." {
                names.push(name);
            }
            if names.len() > 8192 {
                return Err(LAYOUT);
            }
            let next = record.NextEntryOffset as usize;
            if next == 0 {
                break;
            }
            if next < name_at + len - at || next > bytes - at {
                return Err(LAYOUT);
            }
            at += next;
        }
    }
}

fn rename(source: &File, parent: &File, name: &str, replace: bool) -> io::Result<()> {
    let wide: Vec<_> = name.encode_utf16().collect();
    let offset = offset_of!(nt::FILE_RENAME_INFORMATION, FileName);
    if wide.is_empty() || wide.len() > 255 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // The WDK requires the full structure plus the filename bytes even for a one-letter ref.
    let bytes = size_of::<nt::FILE_RENAME_INFORMATION>() + wide.len() * 2;
    let mut buffer = vec![0u64; bytes.div_ceil(8)];
    let ptr = buffer.as_mut_ptr().cast::<nt::FILE_RENAME_INFORMATION>();
    let mut result = IO_STATUS_BLOCK::default();
    // NT takes a directory handle and one generated basename. No path is resolved again.
    unsafe {
        (*ptr).Anonymous.ReplaceIfExists = replace;
        (*ptr).RootDirectory = parent.as_raw_handle();
        (*ptr).FileNameLength = (wide.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(
            wide.as_ptr(),
            buffer.as_mut_ptr().cast::<u8>().add(offset).cast(),
            wide.len(),
        );
        os_status(nt::NtSetInformationFile(
            source.as_raw_handle(),
            &mut result,
            ptr.cast(),
            bytes as u32,
            nt::FileRenameInformation,
        ))
    }
}
fn unlink(file: &File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&info as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn finish_write(
    operation: Res<&'static str>,
    leftover: Option<(&File, String, &'static str)>,
) -> WriterReceipt {
    let cleanup_failure =
        leftover.and_then(|(file, name, code)| unlink(file).err().map(|_| (code, name)));
    WriterReceipt {
        operation,
        cleanup_failure,
    }
}

fn checked_digest(file: &File, expected: &str) -> Res<bool> {
    if file.metadata().map_err(|_| LAYOUT)?.len() > MAX_PACK as u64 {
        return Err(LAYOUT);
    }
    Ok(sha(&content(file, MAX_PACK as u64)?) == expected)
}

impl Plan {
    pub(in crate::debug_git_fetch) fn install(
        &self,
        quarantine: &Path,
        verified: &Verified,
        ext: &str,
    ) -> Res<WriterReceipt> {
        self.check()?;
        let expected = match ext {
            "pack" => &verified.pack_digest,
            "idx" => &verified.idx_digest,
            _ => return Err("git_fetch_verify_failed"),
        };
        if !oid(&verified.pack) {
            return Err("git_fetch_verify_failed");
        }
        let name = format!("pack-{}.{ext}", verified.pack);
        let stage = staged_pack_dir(quarantine)?;
        let source = child(
            &stage,
            name.as_ref(),
            FILE_READ_DATA,
            FILE_SHARE_READ,
            nt::FILE_OPEN,
            nt::FILE_NON_DIRECTORY_FILE,
        )
        .map_err(|_| "git_fetch_verified_file_changed")?;
        let bytes =
            content(&source, MAX_PACK as u64).map_err(|_| "git_fetch_verified_file_changed")?;
        if sha(&bytes) != *expected {
            return Err("git_fetch_verified_file_changed");
        }
        // Copy the verified bytes into the target directory so installation inherits
        // the repository DACL and the final rename always stays on the repository volume.
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|_| "git_fetch_import_failed")?;
        let temp_name = format!("tmp_achbit_{:032x}", u128::from_le_bytes(random));
        let mut temp = child(
            &self.packs,
            temp_name.as_ref(),
            FILE_WRITE_DATA | DELETE,
            FILE_SHARE_READ,
            nt::FILE_CREATE,
            nt::FILE_NON_DIRECTORY_FILE,
        )
        .map_err(|_| "git_fetch_import_failed")?;
        let result = (|| {
            temp.write_all(&bytes)
                .and_then(|()| temp.sync_all())
                .map_err(|_| "git_fetch_import_failed")?;
            match rename(&temp, &self.packs, &name, false) {
                Ok(()) => Ok("installed"),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let existing = child(
                        &self.packs,
                        name.as_ref(),
                        FILE_READ_DATA,
                        FILE_SHARE_READ,
                        nt::FILE_OPEN,
                        nt::FILE_NON_DIRECTORY_FILE,
                    )
                    .map_err(|_| CHANGED)?;
                    if checked_digest(&existing, expected)? {
                        Ok("alreadyPresent")
                    } else {
                        Err("git_fetch_object_collision")
                    }
                }
                Err(_) => Err("git_fetch_import_failed"),
            }
        })();
        let leftover = (result != Ok("installed")).then_some((
            &temp,
            temp_name,
            "git_fetch_import_cleanup_failed",
        ));
        Ok(finish_write(result, leftover))
    }

    pub(in crate::debug_git_fetch) fn publish(&self, verified: &Verified) -> Res<WriterReceipt> {
        if !oid(&verified.tip) || !oid(&verified.pack) {
            return Err("git_fetch_verify_failed");
        }
        self.check()?;
        let branch = &self.snapshot.branch;
        let name = format!("{branch}.lock");
        let mut lock = child(
            &self.refs,
            name.as_ref(),
            FILE_WRITE_DATA | DELETE,
            FILE_SHARE_READ,
            nt::FILE_CREATE,
            nt::FILE_NON_DIRECTORY_FILE,
        )
        .map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                "git_fetch_ref_locked"
            } else {
                "git_fetch_ref_write_failed"
            }
        })?;
        let result = (|| {
            self.check()?;
            // Hold both checked files without write/delete sharing through ref publication.
            let mut installed = Vec::new();
            for (ext, expected) in [
                ("pack", &verified.pack_digest),
                ("idx", &verified.idx_digest),
            ] {
                let name = format!("pack-{}.{ext}", verified.pack);
                let file = child(
                    &self.packs,
                    name.as_ref(),
                    FILE_READ_DATA,
                    FILE_SHARE_READ,
                    nt::FILE_OPEN,
                    nt::FILE_NON_DIRECTORY_FILE,
                )
                .map_err(|_| "git_fetch_import_changed")?;
                if !checked_digest(&file, expected)? {
                    return Err("git_fetch_import_changed");
                }
                installed.push(file);
            }
            if self.snapshot.old_oid.as_deref() == Some(verified.tip.as_str()) {
                return Ok("unchanged");
            }
            writeln!(lock, "{}", verified.tip)
                .and_then(|()| lock.sync_all())
                .map_err(|_| "git_fetch_ref_write_failed")?;
            rename(&lock, &self.refs, branch, self.snapshot.old_oid.is_some())
                .map_err(|_| "git_fetch_ref_write_failed")?;
            Ok(if self.snapshot.old_oid.is_some() {
                "fastForwarded"
            } else {
                "created"
            })
        })();
        let leftover = (!matches!(result, Ok("fastForwarded" | "created"))).then_some((
            &lock,
            name,
            "git_fetch_ref_lock_cleanup_failed",
        ));
        Ok(finish_write(result, leftover))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_letter_ref_is_published_and_a_rejected_cleanup_keeps_the_write_error() {
        let temp = tempfile::tempdir().unwrap();
        let parent = open_root(&temp.path().canonicalize().unwrap()).unwrap();
        let mut lock = child(
            &parent,
            "a.lock".as_ref(),
            FILE_WRITE_DATA | DELETE,
            FILE_SHARE_READ,
            nt::FILE_CREATE,
            nt::FILE_NON_DIRECTORY_FILE,
        )
        .unwrap();
        lock.write_all(b"approved").unwrap();
        rename(&lock, &parent, "a", false).unwrap();
        drop(lock);
        assert!(!temp.path().join("a.lock").exists());
        assert_eq!(std::fs::read(temp.path().join("a")).unwrap(), b"approved");

        // A read-only handle lacks the DELETE access needed by FileDispositionInfo.
        let read_only = File::open(temp.path().join("a")).unwrap();
        let receipt = finish_write(
            Err(CHANGED),
            Some((&read_only, "a".into(), "git_fetch_ref_lock_cleanup_failed")),
        );
        assert_eq!(receipt.operation, Err(CHANGED));
        assert_eq!(
            receipt.cleanup_failure,
            Some(("git_fetch_ref_lock_cleanup_failed", "a".into()))
        );
        assert!(temp.path().join("a").is_file());
    }
}

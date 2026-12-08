//! Windows Debug candidate for atomically creating a previously absent file.
//! The production external-member path deliberately remains disabled.
//! Windows name-based replacement cannot bind the rename to an expected
//! destination object. An existing file needs a new, explicit Save As
//! approval to another name; never select a sibling or overwrite implicitly.
use super::{R, fail, io};
use crate::windows_publish::{delete_owned, pin_directory, rename_new};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs::File,
    io::{Error, ErrorKind, Result as IoResult, Write},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::{
    Wdk::{Foundation::OBJECT_ATTRIBUTES, Storage::FileSystem as nt},
    Win32::{
        Foundation::{GENERIC_WRITE, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, UNICODE_STRING},
        Storage::FileSystem::{
            DELETE, FILE_ATTRIBUTE_NORMAL, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
            FILE_SHARE_WRITE, FileIdInfo, GetFileInformationByHandleEx, SYNCHRONIZE,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

fn open(parent: &File, name: &OsStr, create: bool) -> IoResult<File> {
    let words: Vec<u16> = name.encode_wide().collect();
    if words.is_empty() || words.len() > 255 {
        return Err(ErrorKind::InvalidInput.into());
    }
    let length = (words.len() * 2) as u16;
    let relative = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: words.as_ptr().cast_mut(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &relative,
        Attributes: OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut handle = null_mut();
    let mut result = IO_STATUS_BLOCK::default();
    let (access, share, mode, options) = if create {
        (
            GENERIC_WRITE | DELETE,
            0,
            nt::FILE_CREATE,
            nt::FILE_NON_DIRECTORY_FILE,
        )
    } else {
        (
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            nt::FILE_OPEN,
            0,
        )
    };
    // Synchronous, one-component name; the pinned directory and UTF-16 buffer
    // outlive the system call. Reparse targets are observed without traversal.
    let status = unsafe {
        nt::NtCreateFile(
            &mut handle,
            access | SYNCHRONIZE,
            &attributes,
            &mut result,
            null(),
            FILE_ATTRIBUTE_NORMAL,
            share,
            mode,
            options | nt::FILE_OPEN_REPARSE_POINT | nt::FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if status < 0 {
        return Err(Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    // Successful NtCreateFile transferred a uniquely owned file handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn location(parent: &File) -> IoResult<Value> {
    let mut info = FILE_ID_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            parent.as_raw_handle(),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(Error::last_os_error());
    }
    Ok(json!([
        info.VolumeSerialNumber,
        info.FileId.Identifier,
        parent.metadata()?.creation_time()
    ]))
}

fn valid_name(name: &str) -> bool {
    let device = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let numbered_device = ["COM", "LPT"].iter().any(|prefix| {
        device.strip_prefix(prefix).is_some_and(|tail| {
            matches!(
                tail,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    !name.is_empty()
        && !name.ends_with([' ', '.'])
        && !name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        && !matches!(
            device.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !numbered_device
}

fn target(path: &Path) -> R<(File, &str)> {
    let Some(name) = path
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|s| valid_name(s))
    else {
        return fail("file_write_invalid_path");
    };
    let Some(parent) = path.parent().filter(|p| p.is_absolute()) else {
        return fail("file_write_missing_parent");
    };
    Ok((pin_directory(parent).map_err(io)?, name))
}

fn absent(parent: &File, name: &str) -> R<bool> {
    match open(parent, OsStr::new(name), false) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(true),
        Err(e) => Err(io(e)),
    }
}

fn new_file_receipt(parent: &File, name: &str) -> R<Value> {
    // Two absent names have no individual file ID. Bind the reviewed basename
    // as well as the pinned directory so one approval cannot stand in for both.
    Ok(
        json!({"windowsDirectory": location(parent).map_err(io)?, "windowsName": name, "file": null}),
    )
}

pub(super) fn snapshot(path: &Path) -> R<Value> {
    let (parent, name) = target(path)?;
    if !absent(&parent, name)? {
        return fail("file_write_windows_existing_target_unsupported");
    }
    new_file_receipt(&parent, name)
}

pub(super) fn publish(path: &Path, expected: &Value, content: &str, _: &str) -> R<()> {
    let (parent, name) = target(path)?;
    if *expected != new_file_receipt(&parent, name)? || !absent(&parent, name)? {
        return fail("file_write_target_changed");
    }
    let mut entropy = [0u8; 16];
    getrandom::fill(&mut entropy).map_err(io)?;
    let draft = format!(".achbit-write-{:032x}", u128::from_be_bytes(entropy));
    let mut file = open(&parent, OsStr::new(&draft), true).map_err(io)?;
    let result = (|| {
        file.write_all(content.as_bytes()).map_err(io)?;
        file.sync_all().map_err(io)?;
        match rename_new(&file, &parent, name) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => fail("file_write_target_changed"),
            Err(e) => Err(io(e)),
        }
    })();
    if result.is_err() {
        delete_owned(&file).map_err(io)?;
    }
    result
}

#[test]
fn pinned_directory_identity_and_new_file_receipt() {
    let area = tempfile::tempdir().unwrap();
    let dir = area.path().join("project");
    let moved = area.path().join("moved");
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("approved.txt");
    let receipt = snapshot(&file).unwrap();
    std::fs::rename(&dir, &moved).unwrap();
    std::fs::create_dir(&dir).unwrap();
    assert!(publish(&file, &receipt, "not here", "a").is_err());
    assert!(!moved.join("approved.txt").exists() && !file.exists());
    let receipt = snapshot(&file).unwrap();
    publish(&file, &receipt, "approved", "b").unwrap();
    assert!(publish(&file, &receipt, "not approved", "b").is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "approved");
    assert!(snapshot(&dir.join("APPROVED.TXT")).is_err());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    assert!(!valid_name("target.txt:stream"));
    assert!(!valid_name("NUL.txt"));
}

#[test]
fn late_existing_target_does_not_replace_and_owned_draft_is_removed() {
    let area = tempfile::tempdir().unwrap();
    let parent = pin_directory(area.path()).unwrap();
    let draft = OsStr::new(".achbit-write-check");
    let mut file = open(&parent, draft, true).unwrap();
    file.write_all(b"proposed").unwrap();
    let existing = area.path().join("already-here.txt");
    std::fs::write(&existing, "original").unwrap();
    assert_eq!(
        rename_new(&file, &parent, "already-here.txt")
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    delete_owned(&file).unwrap();
    drop(file);
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "original");
    assert_eq!(std::fs::read_dir(area.path()).unwrap().count(), 1);
}

#[test]
fn new_file_approval_is_bound_to_one_basename() {
    let area = tempfile::tempdir().unwrap();
    let approved = area.path().join("approved.txt");
    let sibling = area.path().join("another.txt");
    let receipt = snapshot(&approved).unwrap();
    assert_eq!(
        publish(&sibling, &receipt, "not approved", "a")
            .unwrap_err()
            .0,
        "file_write_target_changed"
    );
    let mut legacy = receipt.clone();
    legacy.as_object_mut().unwrap().remove("windowsName");
    assert_eq!(
        publish(&approved, &legacy, "no named receipt", "a")
            .unwrap_err()
            .0,
        "file_write_target_changed"
    );
    assert_eq!(std::fs::read_dir(area.path()).unwrap().count(), 0);
    publish(&approved, &receipt, "approved only here", "a").unwrap();
    assert!(!sibling.exists());
}

#[test]
fn existing_revision_is_preserved_and_save_as_needs_its_own_approval() {
    let area = tempfile::tempdir().unwrap();
    let original = area.path().join("document.txt");
    let alternative = area.path().join("review-copy.txt");
    let old = snapshot(&original).unwrap();
    std::fs::write(&original, "saved by user").unwrap();
    assert_eq!(
        snapshot(&original).unwrap_err().0,
        "file_write_windows_existing_target_unsupported"
    );
    assert_eq!(
        publish(&original, &old, "proposed", "a").unwrap_err().0,
        "file_write_target_changed"
    );
    assert_eq!(
        publish(&alternative, &old, "proposed", "a").unwrap_err().0,
        "file_write_target_changed"
    );
    assert!(!alternative.exists());
    let fresh = snapshot(&alternative).unwrap();
    publish(&alternative, &fresh, "proposed", "b").unwrap();
    assert_eq!(std::fs::read_to_string(original).unwrap(), "saved by user");
    assert_eq!(std::fs::read_to_string(alternative).unwrap(), "proposed");
    assert_eq!(std::fs::read_dir(area.path()).unwrap().count(), 2);
}

//! Publish a new entry relative to an open Windows directory.
use std::{
    fs::File,
    io,
    mem::{offset_of, size_of},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
};
use windows_sys::{
    Wdk::Storage::FileSystem as nt,
    Win32::{
        Foundation::RtlNtStatusToDosError,
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FileDispositionInfo, SetFileInformationByHandle,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

pub(crate) fn pin_directory(path: &Path) -> io::Result<File> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

// Both the source and destination are selected by held handles. The generated
// basename cannot contain a separator and an existing reply is never replaced.
pub(crate) fn rename_new(file: &File, dir: &File, name: &str) -> io::Result<()> {
    let words: Vec<_> = name.encode_utf16().collect();
    let bytes = size_of::<nt::FILE_RENAME_INFORMATION>() + words.len() * 2;
    let mut storage = vec![0u64; bytes.div_ceil(8)];
    let info = storage.as_mut_ptr().cast::<nt::FILE_RENAME_INFORMATION>();
    let mut result = IO_STATUS_BLOCK::default();
    // The zeroed aligned buffer stays alive until the synchronous call returns.
    let status = unsafe {
        (*info).Anonymous.ReplaceIfExists = false;
        (*info).RootDirectory = dir.as_raw_handle();
        (*info).FileNameLength = (words.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(
            words.as_ptr(),
            storage
                .as_mut_ptr()
                .cast::<u8>()
                .add(offset_of!(nt::FILE_RENAME_INFORMATION, FileName))
                .cast(),
            words.len(),
        );
        nt::NtSetInformationFile(
            file.as_raw_handle(),
            &mut result,
            info.cast(),
            bytes as u32,
            nt::FileRenameInformation,
        )
    };
    if status < 0 {
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    Ok(())
}

pub(crate) fn delete_owned(file: &File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // The handle includes DELETE rights and remains valid through this call.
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

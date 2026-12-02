use super::*;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

pub(super) type Id = (u64, u64);
pub(super) fn open_root(path: &Path) -> Res<File> {
    File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| LAYOUT)
}
pub(super) fn exists(fd: &File, name: &str) -> Res<bool> {
    match at::statat(fd, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(_) => Err(LAYOUT),
    }
}
pub(super) fn id(f: &File) -> Res<Id> {
    let m = f.metadata().map_err(|_| LAYOUT)?;
    Ok((m.dev(), m.ino()))
}
pub(super) fn dir(fd: &File, name: &str) -> Res<File> {
    at::openat(
        fd,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|_| LAYOUT)
}
pub(super) fn file(fd: &File, name: &str) -> Res<Option<File>> {
    match at::openat(
        fd,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    ) {
        Ok(fd) => {
            let f = File::from(fd);
            if !f.metadata().map_err(|_| LAYOUT)?.is_file() {
                return Err(LAYOUT);
            }
            Ok(Some(f))
        }
        Err(Errno::NOENT) => Ok(None),
        Err(_) => Err(LAYOUT),
    }
}
pub(super) fn entries(fd: &File) -> Res<Vec<String>> {
    let mut names = Vec::new();
    for entry in Dir::read_from(fd).map_err(|_| LAYOUT)? {
        let entry = entry.map_err(|_| LAYOUT)?;
        let name = entry.file_name().to_str().map_err(|_| LAYOUT)?;
        if !matches!(name, "." | "..") {
            names.push(name.to_string());
            if names.len() > 8192 {
                return Err(LAYOUT);
            }
        }
    }
    Ok(names)
}

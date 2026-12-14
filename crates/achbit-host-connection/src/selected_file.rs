//! Physical read of a file selected by the user; no Session attachment or model context.
use std::{io::Read, path::Path};

pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    if !path.is_absolute() {
        return Err("file_read_path_invalid: absolute path required".into());
    }
    let file = std::fs::File::open(path).map_err(|error| format!("file_open_failed: {error}"))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("file_metadata_failed: {error}"))?;
    if !metadata.is_file() {
        return Err("file_read_not_regular: select a file".into());
    }
    const LIMIT: u64 = 32 * 1024 * 1024;
    if metadata.len() > LIMIT {
        return Err("file_read_limit_exceeded: 32 MiB".into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("file_read_failed: {error}"))?;
    if bytes.len() as u64 > LIMIT {
        return Err("file_read_limit_exceeded: 32 MiB".into());
    }
    Ok(bytes)
}

/// A bounded hint for a user-initiated open, after resolving the original under
/// the caller's own authority. Never return bytes or treat an I/O error as binary.
pub fn binary_hint(path: &Path) -> Result<bool, String> {
    if !path.is_absolute() {
        return Err("file_read_path_invalid: absolute path required".into());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|e| format!("file_open_failed: {e}"))?;
    if !file
        .metadata()
        .map_err(|e| format!("file_metadata_failed: {e}"))?
        .is_file()
    {
        return Err("file_read_not_regular: select a file".into());
    }
    let mut prefix = Vec::new();
    file.take(8192)
        .read_to_end(&mut prefix)
        .map_err(|e| format!("file_read_failed: {e}"))?;
    Ok(binary_prefix(&prefix))
}

fn binary_prefix(bytes: &[u8]) -> bool {
    // The picker supports BOM-marked UTF-16. Neither NUL padding in UTF-16 nor
    // a decoding error in some other text encoding implies an executable.
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        return false;
    }
    if bytes.contains(&0)
        || bytes.starts_with(b"\x7fELF")
        || bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"\x1f\x8b")
        || bytes.starts_with(b"\x28\xb5\x2f\xfd")
        || bytes.starts_with(b"7z\xbc\xaf\x27\x1c")
        || bytes.starts_with(b"Rar!\x1a\x07")
        || bytes.starts_with(b"!<arch>\n")
        || bytes.starts_with(b"BZh")
            && matches!(bytes.get(3).copied(), Some(b'1'..=b'9'))
            && bytes.get(4..10) == Some(b"1AY&SY")
    {
        return true;
    }
    let controls = bytes
        .iter()
        .filter(|b| matches!(**b, 0x01..=0x08 | 0x0e..=0x1f | 0x7f))
        .count();
    controls > 8 && controls * 100 > bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_hint_only_samples_the_authorized_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("无后缀");
        assert!(binary_hint(&file).is_err());
        assert!(binary_hint(Path::new("relative")).is_err());
        for text in [
            b"".as_slice(),
            b"MZ",
            b"#! /bin/sh\necho ok\n",
            b"\xff\xfeA\0",
            b"\xffA",
            "说明".as_bytes(),
        ] {
            std::fs::write(&file, text).unwrap();
            assert!(!binary_hint(&file).unwrap());
        }
        for binary in [
            b"PK\x03\x04".as_slice(),
            b"\x7fELF",
            b"\x1f\x8b",
            b"BZh91AY&SY",
            b"foo\0bar",
            &[1; 10],
        ] {
            std::fs::write(&file, binary).unwrap();
            assert!(binary_hint(&file).unwrap());
        }
        let mut bytes = vec![b'a'; 8192];
        bytes.push(0);
        std::fs::write(&file, bytes).unwrap();
        assert!(
            !binary_hint(&file).unwrap(),
            "must not read beyond the sample"
        );
    }
}

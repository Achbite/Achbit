//! Only the status projection may reuse a digest. Every request still checks
//! the signed release, revocation, path, receipt and executable permissions.
//! Activation, repair, rollback and execution never use the display cache.
use super::{access, store::Installed, NativePlugin};
use std::path::Path;

pub(super) fn check(plugin: NativePlugin, root: &Path, item: &Installed) -> Result<(), String> {
    let program = access::validate(plugin, root, item, false)?;
    #[cfg(target_os = "linux")]
    return cached::check(plugin, &program, &item.release.executable_sha256);
    #[cfg(not(target_os = "linux"))]
    access::verify_digest(&program, &item.release.executable_sha256)
}

#[cfg(target_os = "linux")]
mod cached {
    use super::*;
    use std::{fs, os::unix::fs::MetadataExt, sync::Mutex};

    #[derive(PartialEq)]
    struct Stamp {
        device: u64,
        inode: u64,
        length: u64,
        changed: (i64, i64),
        modified: (i64, i64),
    }

    impl Stamp {
        fn read(path: &Path) -> Result<Self, String> {
            let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
            if !meta.is_file() {
                return Err("Expected a regular native program".into());
            }
            Ok(Self {
                device: meta.dev(),
                inode: meta.ino(),
                length: meta.len(),
                changed: (meta.ctime(), meta.ctime_nsec()),
                modified: (meta.mtime(), meta.mtime_nsec()),
            })
        }
    }

    // Bound storage to one verified file per registration. Concurrent status
    // refreshes share the read without taking the publication or execution lock.
    const COUNT: usize = NativePlugin::ALL.len();
    static VERIFIED: [Mutex<Option<(Stamp, String)>>; COUNT] = [const { Mutex::new(None) }; COUNT];

    pub(super) fn check(plugin: NativePlugin, path: &Path, expected: &str) -> Result<(), String> {
        let mut slot = VERIFIED[plugin as usize]
            .lock()
            .map_err(|e| e.to_string())?;
        let stamp = Stamp::read(path)?;
        if slot
            .as_ref()
            .is_some_and(|(valid, hash)| valid == &stamp && hash == expected)
        {
            return Ok(());
        }
        *slot = None;
        access::verify_digest(path, expected)?;
        if Stamp::read(path)? != stamp {
            return Err("Native plugin changed during verification".into());
        }
        *slot = Some((stamp, expected.to_owned()));
        Ok(())
    }

    #[test]
    fn status_rejects_same_length_edits_replacements_and_mismatched_digests() {
        use sha2::{Digest, Sha256};
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("plugin");
        let digest = format!("{:x}", Sha256::digest(b"good"));
        let read = || check(NativePlugin::Documents, &path, &digest);
        fs::write(&path, b"good").unwrap();
        read().unwrap();
        read().unwrap();
        assert!(check(NativePlugin::Documents, &path, "bad").is_err());
        read().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
        fs::write(&path, b"evil").unwrap();
        assert!(read().is_err());
        assert!(read().is_err());
        fs::write(&path, b"good").unwrap();
        read().unwrap();
        let other = root.path().join("new");
        fs::write(&other, b"evil").unwrap();
        fs::rename(&other, &path).unwrap();
        assert!(read().is_err());
        assert!(check(NativePlugin::Github, &path, &digest).is_err());
    }
}

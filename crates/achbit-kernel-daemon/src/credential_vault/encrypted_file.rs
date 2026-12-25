//! Sealed values live with the configuration and the instance key in the Host data directory.
use super::{remove_file, sync_directory, HostPaths, Item};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use sha2::{Digest, Sha256};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

const KEY_BYTES: usize = 32;

fn value_directory(paths: &HostPaths) -> PathBuf {
    paths
        .llm_secrets_path
        .with_file_name("encrypted-credentials")
}

fn value_path(paths: &HostPaths, item: &Item) -> PathBuf {
    // Entry IDs are opaque index data, never a filesystem path.
    let name = Sha256::digest(item.id.as_bytes());
    value_directory(paths).join(format!("{name:x}.gcm"))
}

fn key_path(paths: &HostPaths) -> PathBuf {
    paths.directories.data_dir.join("model-credentials.key")
}

fn read_key(path: &Path) -> io::Result<[u8; KEY_BYTES]> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != KEY_BYTES as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid local credential key file format.",
        ));
    }
    if metadata.permissions().mode() & 0o077 != 0 || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Only the current user may read or write the local credential key file.",
        ));
    }
    let mut bytes = [0; KEY_BYTES];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn encryption_key(paths: &HostPaths, create: bool) -> Result<LessSafeKey, String> {
    let path = key_path(paths);
    let bytes = match read_key(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound && create => {
            // Losing the key must never silently replace the key for existing ciphertext.
            let entries = fs::read_dir(value_directory(paths)).map_err(|e| e.to_string())?;
            for entry in entries {
                if entry
                    .map_err(|e| e.to_string())?
                    .path()
                    .extension()
                    .is_some_and(|ext| ext == "gcm")
                {
                    return Err("Local credential key missing. Restore the original key.".into());
                }
            }
            let parent = &paths.directories.data_dir;
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            let mut bytes = [0; KEY_BYTES];
            getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
            let mut file = NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
            file.write_all(&bytes)
                .and_then(|()| file.as_file().sync_all())
                .map_err(|e| e.to_string())?;
            file.persist_noclobber(&path)
                .map_err(|e| e.error.to_string())?;
            sync_directory(parent)?;
            bytes
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err("Local credential key missing. Restore the original key.".into())
        }
        Err(e) => return Err(format!("Failed to read local credential key: {e}")),
    };
    UnboundKey::new(&AES_256_GCM, &bytes)
        .map(LessSafeKey::new)
        .map_err(|_| "Failed to load local credential key.".into())
}

fn check_directory(dir: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err("Use a private credential directory owned by this user (0700).".into());
    }
    Ok(())
}

pub(super) fn write(paths: &HostPaths, item: &Item, value: &str) -> Result<(), String> {
    let dir = value_directory(paths);
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| e.to_string())?;
    check_directory(&dir)?;
    let key = encryption_key(paths, true)?;
    let mut nonce = [0; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
    let mut sealed = value.as_bytes().to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(item.id.as_bytes()),
        &mut sealed,
    )
    .map_err(|_| "Local credential encryption failed.".to_string())?;
    let mut file = NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
    file.write_all(&nonce)
        .and_then(|()| file.write_all(&sealed))
        .and_then(|()| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    file.persist(value_path(paths, item))
        .map_err(|e| e.error.to_string())?;
    sync_directory(&dir)?;
    // Also make the first creation of the ciphertext directory durable before retiring the source.
    sync_directory(dir.parent().expect("credential directory has a parent"))
}

pub(super) fn read(paths: &HostPaths, item: &Item) -> Result<String, String> {
    check_directory(&value_directory(paths))?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(value_path(paths, item))
        .map_err(|e| format!("Failed to open encrypted credential file: {e}"))?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err("Use a private credential file owned by this user (0600).".into());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("Failed to read encrypted credential file: {e}"))?;
    let (nonce, sealed) = bytes
        .split_at_mut_checked(NONCE_LEN)
        .ok_or("Incomplete local credential file.")?;
    let nonce =
        Nonce::try_assume_unique_for_key(nonce).map_err(|_| "Incomplete local credential file.")?;
    let opened = encryption_key(paths, false)?
        .open_in_place(nonce, Aad::from(item.id.as_bytes()), sealed)
        .map_err(|_| {
            "Credential decryption failed. Check the key or restore the credential file."
        })?;
    std::str::from_utf8(opened)
        .map(str::to_owned)
        .map_err(|_| "Invalid local credential encoding.".into())
}

pub(super) fn remove(paths: &HostPaths, item: &Item) -> Result<(), String> {
    let dir = value_directory(paths);
    if !dir.try_exists().map_err(|e| e.to_string())? {
        return Ok(());
    }
    check_directory(&dir)?;
    remove_file(&value_path(paths, item))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credential_vault::{
        account, change, finish, get, index_path, keys, load, native, persist, service, Index,
        Storage,
    };
    use serde_json::json;

    #[test]
    fn old_keyring_item_survives_denial_and_storage_failure_then_migrates_once() {
        let root = tempfile::tempdir().unwrap();
        let paths = HostPaths::at(root.path());
        let legacy = &paths.llm_secrets_path;
        let value = "fixture-secret-private-".repeat(140) + "旧钥匙";
        let mut index = Index::default();
        for (reference, secret) in [("chosen", value.as_str()), ("later", "another fixture")] {
            let item = Item::new(secret, Storage::System).unwrap();
            // Make a native entry using the same writer and chunk contract as the previous Host.
            index.items.insert(reference.into(), item);
        }
        persist(&index_path(legacy), &index).unwrap();
        for (name, item) in &index.items {
            let secret = if name == "chosen" {
                value.as_str()
            } else {
                "another fixture"
            };
            crate::credential_vault::write_verified(&paths, item, secret).unwrap();
        }
        let scope = service(legacy);
        let old = &index.items["chosen"];
        native::lock(&scope, true);
        assert_eq!(keys(legacy).unwrap().len(), 2);
        assert!(get(&paths, "chosen", Storage::EncryptedFile)
            .unwrap_err()
            .contains("locked"));
        assert!(!key_path(&paths).exists());

        native::lock(&scope, false);
        fs::create_dir_all(key_path(&paths)).unwrap();
        assert!(get(&paths, "chosen", Storage::EncryptedFile).is_err());
        assert!(native::get(&scope, &account(old, 0)).is_ok());
        assert!(load(legacy).unwrap().unwrap().items["chosen"]
            .storage
            .is_system());
        fs::remove_dir(key_path(&paths)).unwrap();
        assert_eq!(
            get(&paths, "chosen", Storage::EncryptedFile)
                .unwrap()
                .as_deref(),
            Some(value.as_str())
        );
        let migrated = load(legacy).unwrap().unwrap();
        assert!(migrated.garbage.is_empty() && migrated.items["later"].storage.is_system());
        assert!(native::get(&scope, &account(old, 0)).is_err());
        assert!(!fs::read_to_string(index_path(legacy))
            .unwrap()
            .contains("fixture-secret"));
        let file = value_path(&paths, &migrated.items["chosen"]);
        let sealed = fs::read(&file).unwrap();
        assert!(!sealed.windows(14).any(|w| w == b"fixture-secret"));
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(key_path(&paths)).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // A new reader and a native vault which denies all access still allow read, rotate and delete.
        native::lock(&scope, true);
        let reopened = HostPaths::at(root.path());
        assert_eq!(
            get(&reopened, "chosen", Storage::EncryptedFile)
                .unwrap()
                .as_deref(),
            Some(value.as_str())
        );
        let changes = [("chosen".into(), Some("renewed fixture".into()))].into();
        change(
            &reopened,
            migrated,
            Some(&json!({})),
            changes,
            Storage::EncryptedFile,
        )
        .unwrap();
        assert!(!file.exists());
        assert_eq!(
            get(&reopened, "chosen", Storage::EncryptedFile)
                .unwrap()
                .as_deref(),
            Some("renewed fixture")
        );
        let mut index = load(legacy).unwrap().unwrap();
        finish(&reopened, &mut index).unwrap();
        change(
            &reopened,
            index,
            None,
            [("chosen".into(), None)].into(),
            Storage::EncryptedFile,
        )
        .unwrap();
        assert!(get(&reopened, "chosen", Storage::EncryptedFile)
            .unwrap()
            .is_none());
        assert!(fs::read_dir(value_directory(&paths))
            .unwrap()
            .next()
            .is_none());
    }

    #[test]
    fn corrupt_ciphertext_and_a_missing_key_fail_without_replacing_existing_secrets() {
        let root = tempfile::tempdir().unwrap();
        let paths = HostPaths::at(root.path());
        let item = Item::new("first", Storage::EncryptedFile).unwrap();
        let other = Item::new("second", Storage::EncryptedFile).unwrap();
        write(&paths, &item, "first").unwrap();
        let file = value_path(&paths, &item);
        let original = fs::read(&file).unwrap();
        let mut altered = original.clone();
        *altered.last_mut().unwrap() ^= 1;
        fs::write(&file, &altered).unwrap();
        assert!(read(&paths, &item)
            .unwrap_err()
            .contains("decryption failed"));
        fs::write(&file, &original).unwrap();
        write(&paths, &other, "second").unwrap();
        fs::write(value_path(&paths, &other), &original).unwrap();
        assert!(
            read(&paths, &other).is_err(),
            "ciphertext is bound to its entry"
        );
        fs::remove_file(key_path(&paths)).unwrap();
        assert!(read(&paths, &item)
            .unwrap_err()
            .contains("credential key missing"));
        assert!(write(&paths, &other, "replacement")
            .unwrap_err()
            .contains("credential key missing"));
        assert!(!key_path(&paths).exists());
        assert_eq!(fs::read(file).unwrap(), original);
    }
}

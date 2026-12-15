//! The data-root lease also owns the one retained image on the installation volume.
use super::invalid;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const RECEIPT: &str = "shell-owner.external";
const PREFIX: &str = ".achbit-shell-";
type Identity = (u64, u64);

#[derive(serde::Serialize, serde::Deserialize)]
struct Receipt {
    runtime: Identity,
    directory: PathBuf,
    folder: Identity,
    image: Identity,
}

fn identity(meta: &fs::Metadata) -> Identity {
    (meta.dev(), meta.ino())
}

pub(super) fn retain(runtime: &Path, parent: &Path, binary: &Path) -> io::Result<PathBuf> {
    let dir = tempfile::Builder::new().prefix(PREFIX).tempdir_in(parent)?;
    let receipt = Receipt {
        runtime: identity(&fs::metadata(runtime)?),
        directory: dir.path().to_owned(),
        folder: identity(&fs::symlink_metadata(dir.path())?),
        image: identity(&fs::symlink_metadata(binary)?),
    };
    // Publish ownership before linking. Recovery also handles an empty folder.
    let file = tempfile::NamedTempFile::new_in(runtime)?;
    serde_json::to_writer(file.as_file(), &receipt)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(runtime.join(RECEIPT))?;
    let image = dir.path().join("achbit-kernel");
    fs::hard_link(binary, &image)?;
    let _ = dir.keep();
    Ok(image)
}

pub(super) fn recover(runtime: &Path) -> io::Result<()> {
    let path = runtime.join(RECEIPT);
    let bytes = match fs::read(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    let receipt: Receipt = serde_json::from_slice(&bytes)?;
    let dir = &receipt.directory;
    if identity(&fs::metadata(runtime)?) != receipt.runtime
        || !dir.is_absolute()
        || !dir
            .file_name()
            .is_some_and(|s| s.as_encoded_bytes().starts_with(PREFIX.as_bytes()))
    {
        return Err(invalid());
    }
    match fs::symlink_metadata(dir) {
        Ok(folder) if folder.is_dir() && identity(&folder) == receipt.folder => {
            let image = dir.join("achbit-kernel");
            match fs::symlink_metadata(&image) {
                Ok(meta) if meta.is_file() && identity(&meta) == receipt.image => {
                    fs::remove_file(image)?
                }
                Ok(_) => return Err(invalid()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            fs::remove_dir(dir)?;
        }
        Ok(_) => return Err(invalid()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_only_the_link_owned_by_this_data_root() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        let binary = install.path().join("original");
        fs::write(&binary, "old image").unwrap();
        let image = retain(root.path(), install.path(), &binary).unwrap();
        let sibling = retain(other.path(), install.path(), &binary).unwrap();
        fs::remove_file(&binary).unwrap();
        fs::write(&binary, "new image").unwrap();
        recover(root.path()).unwrap();
        recover(root.path()).unwrap();
        assert!(!image.parent().unwrap().exists());
        assert_eq!(fs::read_to_string(&sibling).unwrap(), "old image");
        assert_eq!(fs::read_to_string(&binary).unwrap(), "new image");
        recover(other.path()).unwrap();
    }

    #[test]
    fn leaves_replaced_files_and_unrelated_contents_in_place() {
        let root = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        let binary = install.path().join("original");
        fs::write(&binary, "old").unwrap();
        let image = retain(root.path(), install.path(), &binary).unwrap();
        fs::remove_file(&image).unwrap();
        fs::write(&image, "unrelated").unwrap();
        assert!(recover(root.path()).is_err());
        assert_eq!(fs::read_to_string(&image).unwrap(), "unrelated");
        fs::rename(&image, image.with_file_name("other")).unwrap();
        assert!(recover(root.path()).is_err());
        assert_eq!(
            fs::read_to_string(image.with_file_name("other")).unwrap(),
            "unrelated"
        );
    }
}

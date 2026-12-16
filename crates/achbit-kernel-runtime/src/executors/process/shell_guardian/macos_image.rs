//! Replacing a macOS App removes the pathname of its running kernel. Keep a
//! second name for the same signed file until this Host finishes serving Shell.
use super::{external_image, invalid, same_executable, ShellOwner, HOST};
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static RETAINED: OnceLock<PathBuf> = OnceLock::new();

impl ShellOwner {
    fn matches(&self, path: &Path) -> io::Result<bool> {
        let meta = fs::symlink_metadata(path)?;
        Ok(meta.is_file() && (meta.dev(), meta.ino()) == self.identity)
    }

    pub(super) fn guardian_binary(&self) -> io::Result<PathBuf> {
        if let Some(path) = RETAINED.get() {
            if self.matches(path).unwrap_or(false) {
                return Ok(path.clone());
            }
        }
        // If a link could not be retained, only the original file may run.
        if self.matches(&self.binary)? {
            return Ok(self.binary.clone());
        }
        Err(io::Error::other(
            "Achbit kernel changed. Restart Achbit to load the update.",
        ))
    }
}

struct ImageLink {
    path: PathBuf,
    external_root: Option<PathBuf>,
}

impl Drop for ImageLink {
    fn drop(&mut self) {
        if let Some(runtime) = &self.external_root {
            if let Err(error) = external_image::recover(runtime) {
                eprintln!("shell_owner_image_cleanup_failed: {error}");
            }
        } else if HOST
            .get()
            .is_some_and(|host| host.matches(&self.path).unwrap_or(false))
        {
            if let Err(error) = fs::remove_file(&self.path) {
                eprintln!("shell_owner_image_cleanup_failed: {error}");
            }
        }
    }
}

/// Call once under the exclusive data-root lease and keep the guard until
/// shutdown. A hard link preserves the original inode, unlike an APFS clone.
pub fn retain_workspace_shell_owner(runtime: &Path) -> io::Result<impl Drop> {
    let host = HOST.get().ok_or_else(invalid)?;
    if RETAINED.get().is_some() || !host.matches(&host.binary)? {
        return Err(invalid());
    }
    if let Err(error) = external_image::recover(runtime) {
        eprintln!("shell_owner_image_recovery_failed: {error}");
    }
    let mut path = runtime.join("shell-owner.image");
    // The only other possible owner of the reserved name was a crashed Host.
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut external_root = None;
    if let Err(error) = fs::hard_link(&host.binary, &path) {
        // When the App is on another volume, hard links cannot cross back to
        // the profile. Use a private sibling on the installation volume.
        if error.raw_os_error() != Some(libc::EXDEV)
            || !host.binary.ends_with("Contents/MacOS/achbit-kernel")
        {
            return Err(error);
        }
        let parent = host.binary.ancestors().nth(4).ok_or_else(invalid)?;
        path = external_image::retain(runtime, parent, &host.binary)?;
        external_root = Some(runtime.to_owned());
    }
    let image = ImageLink {
        path,
        external_root,
    };
    if !host.matches(&image.path)? || !same_executable(std::process::id() as i32, &image.path)? {
        return Err(invalid());
    }
    RETAINED.set(image.path.clone()).map_err(|_| invalid())?;
    Ok(image)
}

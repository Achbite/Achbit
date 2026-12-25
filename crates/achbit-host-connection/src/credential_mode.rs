//! Linux user preference shared by the local CLI and the Host. No credential values.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::str::FromStr;

const NAME: &str = "model-credential-storage";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CredentialMode {
    #[default]
    Auto,
    Keyring,
    File,
    Ephemeral,
}

impl FromStr for CredentialMode {
    type Err = io::Error;

    fn from_str(value: &str) -> io::Result<Self> {
        match value {
            "auto" => Ok(Self::Auto),
            "keyring" => Ok(Self::Keyring),
            "file" => Ok(Self::File),
            "ephemeral" => Ok(Self::Ephemeral),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid credential storage. Choose auto, keyring, file or ephemeral.",
            )),
        }
    }
}

impl CredentialMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Keyring => "keyring",
            Self::File => "file",
            Self::Ephemeral => "ephemeral",
        }
    }

    pub fn read(data_dir: &Path) -> io::Result<Self> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(data_dir.join(NAME))
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::Auto),
            Err(e) => return Err(e),
        };
        let meta = file.metadata()?;
        if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Credential storage preferences must be a private file owned by this user.",
            ));
        }
        let mut value = String::new();
        file.take(32).read_to_string(&mut value)?;
        if value.len() >= 32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid credential storage preference.",
            ));
        }
        value.trim_end().parse()
    }

    pub fn save(self, data_dir: &Path) -> io::Result<()> {
        fs::create_dir_all(data_dir)?;
        let mut file = tempfile::NamedTempFile::new_in(data_dir)?;
        writeln!(file, "{}", self.name())?;
        file.as_file().sync_all()?;
        file.persist(data_dir.join(NAME))?;
        File::open(data_dir)?.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[test]
    fn missing_defaults_to_auto_but_invalid_or_unsafe_preferences_fail_closed() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = dir.join(NAME);
        assert_eq!(CredentialMode::read(dir).unwrap(), CredentialMode::Auto);
        for mode in [
            CredentialMode::Keyring,
            CredentialMode::File,
            CredentialMode::Ephemeral,
            CredentialMode::Auto,
        ] {
            mode.save(dir).unwrap();
            assert_eq!(CredentialMode::read(dir).unwrap(), mode);
        }
        fs::write(&path, "unknown").unwrap();
        assert!(CredentialMode::read(dir).is_err());
        fs::write(&path, "file").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(CredentialMode::read(dir).is_err());
        fs::remove_file(&path).unwrap();
        symlink("missing", &path).unwrap();
        assert!(CredentialMode::read(dir).is_err());
    }
}

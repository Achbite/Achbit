//! Bind a native call to the executable selected when preparing the model request.
use crate::managed_plugins::{verify_bundled_execution, verify_execution};
use achbit_host_connection::plugin_artifact::NativePlugin;
use serde::Serialize;
use sha2::{Digest, Sha256};
#[cfg(any(unix, test))]
use std::fs;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

// Keep the failure code recorded by the original PDF pilot.
pub(crate) fn unavailable_code(plugin: NativePlugin) -> &'static str {
    if plugin == NativePlugin::Pdf {
        "pdf_reader_unavailable"
    } else {
        "native_plugin_unavailable"
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) enum NativeBinding {
    Bundled {
        #[serde(skip)]
        plugin: NativePlugin,
        generation: u64,
    },
    Installed {
        #[serde(skip)]
        plugin: NativePlugin,
        sha256: String,
        generation: u64,
        #[serde(skip)]
        _lease: std::sync::Arc<crate::managed_plugins::ReaderLease>,
    },
}

impl NativeBinding {
    pub(super) fn unavailable(&self, message: String) -> super::McpRuntimeError {
        let plugin = match self {
            Self::Bundled { plugin, .. } | Self::Installed { plugin, .. } => *plugin,
        };
        super::McpRuntimeError::new(unavailable_code(plugin), format!("{message} Ask the user to check {} on the executing Host with achbit-cli plugins status {}.", plugin.name(), plugin.registration_id()))
    }

    pub(super) fn configure_network(
        &self,
        command: &mut Command,
    ) -> Result<(), super::McpRuntimeError> {
        if let Self::Installed { plugin, .. } = self {
            if plugin.descriptor().effect == "networkRead" {
                proxy_environment(command, |key| std::env::var_os(key)).map_err(|message| {
                    super::McpRuntimeError::new("native_proxy_unsupported", message)
                })?;
            }
        }
        Ok(())
    }

    pub(super) fn authorize(&self, executable: &Path) -> Result<(), String> {
        match self {
            Self::Bundled { plugin, generation } => verify_bundled_execution(*plugin, *generation),
            Self::Installed {
                plugin,
                sha256,
                generation,
                ..
            } => verify_execution(*plugin, executable, sha256, *generation),
        }
    }
}

/// The source path can change between registration and approval. Run the verified
/// bytes from a private same-volume directory, never by resolving that path again.
pub(super) struct ReaderImage {
    program: PathBuf,
    _file: File,
    directory: TempDir,
}

impl ReaderImage {
    pub(super) fn prepare(source: &Path, expected: &str) -> io::Result<Self> {
        let plugins = achbit_host_connection::UserDirectories::resolve()?
            .data_dir
            .join("plugins");
        Self::copy_from(source, expected, &plugins)
    }

    fn copy_from(source: &Path, expected: &str, plugins: &Path) -> io::Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix(".reader-")
            .tempdir_in(plugins)?;
        let path = directory
            .path()
            .join(format!("reader{}", std::env::consts::EXE_SUFFIX));
        let max_size = 64 * 1024 * 1024;
        let mut read = File::options();
        read.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            read.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let input = read.open(source)?;
        if !input.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Reader must be a regular file",
            ));
        }
        let mut input = input.take(max_size + 1);
        let mut output = File::create_new(&path)?;
        if io::copy(&mut input, &mut output)? > max_size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Reader exceeds 64 MiB",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(fs::Permissions::from_mode(0o500))?;
        }
        drop(output);

        let mut open = File::options();
        open.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            open.share_mode(1); // FILE_SHARE_READ excludes writes and replacement.
        }
        let mut file = open.open(&path)?;
        #[cfg(target_os = "linux")]
        let path = {
            use std::os::fd::AsRawFd;
            fs::remove_file(&path)?;
            PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
        };
        let mut digest = Sha256::new();
        io::copy(&mut file, &mut digest)?;
        if format!("{:x}", digest.finalize()) != expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Reader content changed",
            ));
        }
        Ok(Self {
            program: path,
            _file: file,
            directory,
        })
    }

    pub(super) fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.current_dir(self.directory.path()).env_clear();
        #[cfg(windows)]
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", system_root);
        }
        command
    }
}

fn valid_exclusions(text: &str) -> bool {
    !text.is_empty()
        && !text.contains(['@', '?', '#'])
        && text.split(',').all(|item| {
            let Some((address, prefix)) = item.trim().split_once('/') else {
                return true;
            };
            match (address.parse::<std::net::IpAddr>(), prefix.parse::<u8>()) {
                (Ok(ip), Ok(bits)) => bits <= if ip.is_ipv4() { 32 } else { 128 },
                _ => false,
            }
        })
}

// A cleared environment must not turn a proxied request into a direct one.
// Only pass routing values, never proxy credentials or unrelated Host secrets.
fn proxy_environment(
    command: &mut Command,
    lookup: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<(), String> {
    for key in [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
    ] {
        let Some(value) = lookup(key).filter(|s| !s.is_empty()) else {
            continue;
        };
        let text = value.to_str().unwrap_or_default();
        let valid = if key.eq_ignore_ascii_case("NO_PROXY") {
            valid_exclusions(text)
        } else {
            reqwest::Url::parse(text).is_ok_and(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.has_host()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.path() == "/"
            })
        };
        if !valid {
            return Err(format!("Cannot safely pass {key} to an independent network plugin. Use an HTTP(S) proxy without embedded credentials."));
        }
        command.env(key, value);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_network_call_keeps_only_public_routing_values() {
        let mut cmd = Command::new("unexecuted");
        proxy_environment(&mut cmd, |key| match key {
            "HTTPS_PROXY" => Some("http://localhost:8080".into()),
            "no_proxy" => Some("127.0.0.1,localhost,10.0.0.0/8, fd00::/8".into()),
            "MODEL_TOKEN" => Some("not-for-readers".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(cmd.get_envs().count(), 2);
        for item in [
            "localhost/secret",
            "10.0.0.0/33",
            "fd00::/129",
            "http://localhost",
            "localhost,alice@host",
        ] {
            assert!(!valid_exclusions(item));
        }
        for value in [
            "http://a:secret@localhost",
            "https://localhost/?key=secret",
            "http://localhost/secret",
        ] {
            let error =
                proxy_environment(&mut cmd, |key| (key == "HTTPS_PROXY").then(|| value.into()))
                    .unwrap_err();
            assert!(!error.contains("secret"));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn spawn_uses_the_pinned_executable_even_after_the_source_disappears() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("program");
        fs::copy("/bin/echo", &source).unwrap();
        let digest = format!("{:x}", Sha256::digest(fs::read(&source).unwrap()));
        let image = ReaderImage::copy_from(&source, &digest, root.path()).unwrap();
        fs::remove_file(&source).unwrap();
        let mut command = image.command();
        command.arg("bound").stdout(std::process::Stdio::piped());
        let mut process =
            achbit_host_connection::process::spawn_owned_host_process(&mut command).unwrap();
        let mut stdout = String::new();
        process
            .child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        assert!(process.child.wait().unwrap().success());
        assert_eq!(stdout.trim(), "bound");
    }

    #[test]
    fn verified_image_is_bound_to_bytes_not_the_original_path() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("reader");
        fs::write(&source, b"one").unwrap();
        let expected = format!("{:x}", Sha256::digest(b"one"));
        let image = ReaderImage::copy_from(&source, &expected, root.path()).unwrap();
        fs::write(&source, b"two").unwrap();
        assert_eq!(fs::read(&image.program).unwrap(), b"one");
        assert!(ReaderImage::copy_from(&source, &expected, root.path()).is_err());
        drop(image);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}

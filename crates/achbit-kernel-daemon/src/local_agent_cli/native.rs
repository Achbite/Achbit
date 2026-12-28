//! Bind a native call to the executable selected when preparing the model request.
use crate::managed_plugins::{verify_execution, Selection};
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
pub(crate) struct NativeBinding {
    #[serde(skip)]
    pub(crate) plugin: NativePlugin,
    pub(crate) sha256: String,
    pub(crate) generation: u64,
    #[serde(skip)]
    pub(crate) _lease: std::sync::Arc<crate::managed_plugins::ReaderLease>,
}

/// A prepared executable is immutable for the life of a model request. Installed
/// bytes stay leased while later requests can pick up a different release.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct NativeExecutable {
    pub executable: PathBuf,
    pub binding: NativeBinding,
}

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const SANDBOX_LIBRARIES: [&str; 4] = [
    "/lib/ld-linux-aarch64.so.1",
    "/lib/aarch64-linux-gnu/libc.so.6",
    "/lib/aarch64-linux-gnu/libm.so.6",
    "/lib/aarch64-linux-gnu/libgcc_s.so.1",
];

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const SYSTEM_BWRAP: &str = "/usr/bin/bwrap";

// Never consult PATH or a workspace for a sandbox. The portable Linux package
// carries the exact helper whose digest was pinned when building this Host.
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
fn github_sandbox() -> Result<Option<(PathBuf, &'static str)>, String> {
    use std::os::unix::fs::PermissionsExt;
    if SANDBOX_LIBRARIES
        .iter()
        .any(|library| !Path::new(library).is_file())
        || fs::read_to_string("/proc/sys/user/max_user_namespaces").is_ok_and(|n| n.trim() == "0")
    {
        return Err("Independent GitHub requires Bubblewrap, user namespaces and the supported Linux ARM64 runtime on this Host.".into());
    }
    if fs::metadata(SYSTEM_BWRAP).is_ok_and(|f| f.is_file() && f.permissions().mode() & 0o111 != 0)
    {
        return Ok(None);
    }
    let digest = option_env!("ACHBIT_BWRAP_SHA256")
        .ok_or("Independent GitHub requires Bubblewrap on this Host.")?;
    let path = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("bwrap");
    verify_sandbox(&path, digest)
        .map_err(|error| format!("Cannot verify packaged Bubblewrap: {error}"))?;
    Ok(Some((path, digest)))
}

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
fn verify_sandbox(path: &Path, expected: &str) -> io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let input = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = input.metadata()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Expected an executable file",
        ));
    }
    let mut digest = Sha256::new();
    let limit = 4 * 1024 * 1024;
    let size = io::copy(&mut input.take(limit + 1), &mut digest)?;
    if size > limit || format!("{:x}", digest.finalize()) != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Bubblewrap helper changed",
        ));
    }
    Ok(())
}

// The isolated executable is created under the user data root even for a
// desktop preload. Check the closest existing parent on a new installation.
#[cfg(target_os = "linux")]
fn check_execution_volume(path: &Path) -> Result<(), String> {
    use rustix::fs::{statvfs, StatVfsMountFlags};
    for dir in path.ancestors() {
        match statvfs(dir) {
            Ok(fs) if fs.f_flag.contains(StatVfsMountFlags::NOEXEC) => {
                return Err("This Host prohibits execution from the plugin data volume (noexec). Reinstalling the plugin will not help. Contact the Host administrator.".into());
            }
            Ok(_) => return Ok(()),
            Err(rustix::io::Errno::NOENT) => continue,
            Err(e) => return Err(format!("Check plugin execution volume: {e}")),
        }
    }
    Err("Missing plugin execution volume".into())
}

impl NativeExecutable {
    /// Discovery may inspect local prerequisites, but must never spawn a process.
    pub(crate) fn check_runtime(plugin: NativePlugin) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        {
            let dirs =
                achbit_host_connection::UserDirectories::resolve().map_err(|e| e.to_string())?;
            check_execution_volume(&dirs.data_dir.join("plugins"))?;
        }
        if plugin != NativePlugin::Github {
            return Ok(());
        }
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        {
            github_sandbox().map(|_| ())
        }
        #[cfg(not(all(target_os = "linux", target_arch = "aarch64")))]
        {
            Err("Independent GitHub requires Bubblewrap, user namespaces and the supported Linux ARM64 runtime on this Host.".into())
        }
    }

    pub(crate) fn from_selection(plugin: NativePlugin, selection: Selection) -> Option<Self> {
        let Selection::Installed {
            executable,
            sha256,
            generation,
            lease,
        } = selection
        else {
            return None;
        };
        Some(Self {
            executable,
            binding: NativeBinding {
                plugin,
                sha256,
                generation,
                _lease: lease,
            },
        })
    }
}

impl NativeBinding {
    pub(super) fn image(&self, executable: &Path) -> Result<ReaderImage, super::McpRuntimeError> {
        ReaderImage::prepare(executable, &self.sha256)
            .map_err(|error| self.unavailable(error.to_string()))
    }

    pub(super) fn unavailable(&self, message: String) -> super::McpRuntimeError {
        super::McpRuntimeError::new(
            unavailable_code(self.plugin),
            format!("{message} The selected {} is unavailable. Use plugin.search to check alternatives if needed. Do not repeat denied requests or run management commands.", self.plugin.name()),
        )
    }

    pub(super) fn configure_network(
        &self,
        command: &mut Command,
    ) -> Result<(), super::McpRuntimeError> {
        if self.plugin.descriptor().effect == "networkRead" {
            proxy_environment(command, |key| std::env::var_os(key)).map_err(|message| {
                super::McpRuntimeError::new("native_proxy_unsupported", message)
            })?;
        }
        Ok(())
    }

    pub(super) fn authorize(&self, executable: &Path) -> Result<(), String> {
        verify_execution(self.plugin, executable, &self.sha256, self.generation)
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
        // A desktop can execute a baseline plugin before its first market
        // installation has created the user store.
        if !plugins.try_exists()? {
            let mut root = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                root.mode(0o700);
            }
            root.recursive(true).create(plugins)?;
        }
        if !plugins.symlink_metadata()?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Expected a plugin directory",
            ));
        }
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let directory = builder.prefix(".reader-").tempdir_in(plugins)?;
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

impl ReaderImage {
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    pub(super) fn github_command(&self) -> Result<Command, super::McpRuntimeError> {
        let portable = github_sandbox()
            .map_err(|error| super::McpRuntimeError::new("github_isolation_unavailable", error))?;
        self.sandboxed_command(
            portable
                .as_ref()
                .map(|(path, digest)| (path.as_path(), *digest)),
        )
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    fn sandboxed_command(
        &self,
        portable: Option<(&Path, &str)>,
    ) -> Result<Command, super::McpRuntimeError> {
        use std::os::{fd::AsRawFd, unix::process::CommandExt};
        let fd = self._file.as_raw_fd();
        if fd < 3 {
            return Err(super::McpRuntimeError::new(
                "github_isolation_unavailable",
                "GitHub requires a working Bubblewrap sandbox on this Host.",
            ));
        }
        let helper = portable
            .map(|(path, digest)| Self::copy_from(path, digest, self.directory.path()))
            .transpose()
            .map_err(|e| {
                super::McpRuntimeError::new("github_isolation_unavailable", e.to_string())
            })?;
        let mut command = Command::new(
            helper
                .as_ref()
                .map_or(Path::new(SYSTEM_BWRAP), |image| image.program.as_path()),
        );
        command
            .current_dir(self.directory.path())
            .env_clear()
            .args([
                "--unshare-all",
                "--die-with-parent",
                "--cap-drop",
                "ALL",
                "--clearenv",
                "--chdir",
                "/",
            ]);
        // Use individual system runtime files. Do not mount /usr, Host /proc,
        // account configuration, the plugin store or the workspace.
        for library in SANDBOX_LIBRARIES {
            command.args(["--ro-bind", library, library]);
        }
        command.args([
            "--perms",
            "0500",
            "--ro-bind-data",
            &fd.to_string(),
            "/plugin",
            "--",
            "/plugin",
        ]);
        // The immutable image was hashed to EOF and unlinked. Only the child
        // grants bwrap this fd, which is consumed before plugin execution.
        unsafe {
            command.pre_exec(move || {
                // Retain the verified helper's executable descriptor through exec.
                let _keep_alive = &helper;
                if libc::lseek(fd, 0, libc::SEEK_SET) < 0 || libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(command)
    }

    #[cfg(not(all(target_os = "linux", target_arch = "aarch64")))]
    pub(super) fn github_command(&self) -> Result<Command, super::McpRuntimeError> {
        Err(super::McpRuntimeError::new(
            "github_isolation_unavailable",
            "Independent GitHub isolation is unavailable on this Host.",
        ))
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
    fn revoked_binding_preserves_failure_and_routes_back_to_discovery() {
        let binding = NativeBinding {
            _lease: crate::managed_plugins::ReaderLease::acquire("test-revoked".into()).unwrap(),
            sha256: "a".repeat(64),
            plugin: NativePlugin::Github,
            generation: 1,
        };
        let error = binding.unavailable("Selection was revoked.".into());
        assert_eq!(error.code, "native_plugin_unavailable");
        assert!(error.message.starts_with("Selection was revoked."));
        assert!(error.message.contains("plugin.search"));
        assert!(!error.message.contains("achbit-cli"));
        assert!(!error.message.contains("Ask the user"));
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    #[test]
    fn portable_sandbox_must_be_the_pinned_program_and_stays_bound() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("bwrap");
        fs::copy(SYSTEM_BWRAP, &path).unwrap();
        let expected = format!("{:x}", Sha256::digest(fs::read(&path).unwrap()));
        verify_sandbox(&path, &expected).unwrap();
        let image = ReaderImage::copy_from(&path, &expected, root.path()).unwrap();
        let env = Path::new("/usr/bin/env");
        let env_digest = format!("{:x}", Sha256::digest(fs::read(env).unwrap()));
        let probe = ReaderImage::copy_from(env, &env_digest, root.path()).unwrap();
        let mut command = probe.sandboxed_command(Some((&path, &expected))).unwrap();
        fs::write(&path, b"tamper").unwrap();
        assert!(probe.sandboxed_command(Some((&path, &expected))).is_err());
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(String::from_utf8(result.stdout)
            .unwrap()
            .lines()
            .all(|line| line == "PWD=/"));
        assert!(verify_sandbox(&path, &expected).is_err());
        assert!(ReaderImage::copy_from(&path, &expected, root.path()).is_err());
        assert!(image
            .command()
            .arg("--version")
            .output()
            .unwrap()
            .status
            .success());
        fs::remove_file(&path).unwrap();
        symlink(SYSTEM_BWRAP, &path).unwrap();
        assert!(verify_sandbox(&path, &expected).is_err());
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    #[test]
    fn github_has_no_host_config_or_network_environment() {
        let root = tempfile::tempdir().unwrap();
        let source = Path::new("/usr/bin/env");
        let expected = format!("{:x}", Sha256::digest(fs::read(source).unwrap()));
        let image = ReaderImage::copy_from(source, &expected, root.path()).unwrap();
        let result = image.github_command().unwrap().output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let env = String::from_utf8(result.stdout).unwrap();
        assert!(env.lines().all(|line| line == "PWD=/"), "{env}");
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    #[test]
    fn isolated_github_cannot_reach_private_files_commands_or_host_loopback() {
        let root = tempfile::tempdir().unwrap();
        let private = root.path().join("private");
        fs::write(&private, b"fixture").unwrap();
        let probe = root.path().join("probe.rs");
        fs::write(&probe,r#"
            fn main() {
                let mut args=std::env::args().skip(1);
                assert!(std::fs::read(args.next().unwrap()).is_err());
                for path in ["/bin/sh","/usr/bin/gh","/proc/1/environ"] {assert!(!std::path::Path::new(path).exists());}
                assert!(std::process::Command::new("gh").output().is_err());
                let addr=args.next().unwrap().parse().unwrap();
                assert!(std::net::TcpStream::connect_timeout(&addr,std::time::Duration::from_millis(100)).is_err());
                println!("isolated");
            }
        "#).unwrap();
        let source = root.path().join("observer");
        assert!(Command::new("rustc")
            .arg(&probe)
            .arg("-o")
            .arg(&source)
            .status()
            .unwrap()
            .success());
        let expected = format!("{:x}", Sha256::digest(fs::read(&source).unwrap()));
        let image = ReaderImage::copy_from(&source, &expected, root.path()).unwrap();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let result = image
            .github_command()
            .unwrap()
            .arg(private)
            .arg(server.local_addr().unwrap().to_string())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(result.stdout, b"isolated\n");
    }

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

    #[cfg(unix)]
    #[test]
    fn a_clean_install_needs_no_existing_user_plugin_storage() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("program");
        fs::write(&source, b"preinstalled").unwrap();
        let expected = format!("{:x}", Sha256::digest(b"preinstalled"));
        let root = dir.path().join("data/plugins");
        let image = ReaderImage::copy_from(&source, &expected, &root).unwrap();
        assert_eq!(
            image
                .directory
                .path()
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o077,
            0
        );
        drop(image);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        let redirect = dir.path().join("redirect");
        symlink(&root, &redirect).unwrap();
        assert!(ReaderImage::copy_from(&source, &expected, &redirect).is_err());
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

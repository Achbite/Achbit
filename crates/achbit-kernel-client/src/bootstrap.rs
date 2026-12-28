use super::*;
use achbit_kernel_abi::{
    HostProcessIdentity, HOST_INSTANCE_ID_ENV, HOST_INSTANCE_ID_PREFIX, HOST_SHELL_TOKEN_PREFIX,
    HOST_TOKEN_ENTROPY_BYTES, KERNEL_DAEMON_SERVICE,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use achbit_host_connection::process::{terminate_owned_process_tree_until, OwnedHostProcess};
use achbit_host_connection::{startup, HostClientLease, HOST_LIFETIME_ENV};
#[cfg(all(test, unix))]
use std::os::unix::process::CommandExt;

#[derive(Clone)]
pub struct KernelBootstrapOptions {
    pub api: Option<String>,
    pub auto_start: bool,
    pub persistent: bool,
    for_shutdown: bool,
    pub host_data_dir: Option<PathBuf>,
    host_shell_token: Option<HostShellToken>,
}

impl fmt::Debug for KernelBootstrapOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KernelBootstrapOptions")
            .field("api", &self.api)
            .field("auto_start", &self.auto_start)
            .field(
                "host_shell_token",
                &self.host_shell_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl KernelBootstrapOptions {
    pub fn new(api: Option<String>) -> Self {
        Self {
            api,
            auto_start: true,
            persistent: false,
            for_shutdown: false,
            host_data_dir: None,
            host_shell_token: None,
        }
    }

    /// Attach to this exact existing instance, independent of the caller's HOME.
    /// Never start a new Host when an explicit data directory is selected.
    pub fn host_data_dir(mut self, directory: Option<PathBuf>) -> Self {
        self.host_data_dir = directory;
        self
    }

    pub fn auto_start(mut self, auto_start: bool) -> Self {
        self.auto_start = auto_start;
        self
    }

    // The environment can opt out, but cannot turn an attach-only request into a launch.
    fn auto_start_allowed(&self, setting: Option<&str>) -> bool {
        self.auto_start
            && self.host_data_dir.is_none()
            && !self.for_shutdown
            && setting.is_none_or(|value| {
                !matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
            })
    }

    /// Explicit stop only targets an already selected local Host; no environment setting
    /// can turn this into a startup or turn failed execution into a healthy client session.
    pub fn for_shutdown(mut self, for_shutdown: bool) -> Self {
        self.for_shutdown = for_shutdown;
        self
    }

    pub fn persistent(mut self, persistent: bool) -> Self {
        self.persistent = persistent;
        self
    }

    pub fn host_shell_token(mut self, token: impl Into<String>) -> Self {
        self.host_shell_token = Some(HostShellToken::new(token));
        self
    }
}

pub struct KernelBootstrap {
    client: HttpKernelClient,
    _guard: KernelBootstrapGuard,
    _client_lease: HostClientLease,
}

impl KernelBootstrap {
    fn attached(
        client: HttpKernelClient,
        mut guard: KernelBootstrapGuard,
        connection: &KernelClientConfig,
        persistent: bool,
        deadline: Instant,
    ) -> KernelClientResult<Self> {
        let token = connection
            .host_shell_token
            .as_ref()
            .ok_or(KernelClientError::HostConnectionTokenMissing)?;
        let lease = HostClientLease::connect_until(
            &client.config.base_url,
            token.expose_to_transport(),
            persistent,
            deadline,
        )
        .map_err(|error| {
            let cleanup = guard
                .process
                .as_mut()
                .and_then(|process| terminate_owned_process_tree_until(process, deadline).err());
            KernelClientError::Bootstrap(format!(
                "Host client registration failed: {error}{}",
                cleanup
                    .map(|error| format!("; owned tree cleanup failed: {error}"))
                    .unwrap_or_default()
            ))
        })?;
        Ok(Self {
            client,
            _guard: guard,
            _client_lease: lease,
        })
    }

    pub async fn connect(mut options: KernelBootstrapOptions) -> KernelClientResult<Self> {
        let mut selected_identity = None;
        if let Some(directory) = &options.host_data_dir {
            // An explicit directory overrides inherited endpoint variables (Host
            // Shell carries these). Only two explicit CLI selectors conflict.
            if options.api.is_some() {
                return Err(KernelClientError::Bootstrap(
                    "--host-data-dir cannot be combined with an explicit API endpoint".into(),
                ));
            }
            let connection = achbit_host_connection::LocalHostConnection::discover_until(
                directory,
                Instant::now() + startup::STARTUP_BUDGET,
            )
            .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?
            .ok_or_else(|| {
                KernelClientError::Bootstrap(format!("No running Host in {}", directory.display()))
            })?;
            options.api = Some(connection.identity.address.clone());
            options.host_shell_token = Some(HostShellToken::new(connection.shell_token()));
            selected_identity = Some(connection.identity);
        }
        let auto_start =
            options.auto_start_allowed(std::env::var("ACHBIT_KERNEL_AUTO_START").ok().as_deref());
        let deadline = Instant::now() + startup::STARTUP_BUDGET;
        let implicit_endpoint = options.api.is_none()
            && std::env::var_os("ACHBIT_API_URL").is_none()
            && std::env::var_os("ACHBIT_PORT").is_none();
        let _shared_start_guard;
        let shared_connection = if implicit_endpoint {
            let directories = achbit_host_connection::UserDirectories::resolve()
                .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?;
            let root = directories.data_dir;
            _shared_start_guard = Some(
                achbit_host_connection::HostStartGuard::acquire_until(&root, deadline)
                    .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?,
            );
            achbit_host_connection::LocalHostConnection::discover_until(&root, deadline)
                .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?
        } else {
            _shared_start_guard = None;
            None
        };
        let mut config = options
            .api
            .map(KernelClientConfig::new)
            .unwrap_or_else(KernelClientConfig::from_env);
        let private_port = implicit_endpoint && auto_start && shared_connection.is_none();
        if let Some(connection) = shared_connection {
            config.base_url = connection.identity.address.clone();
            if !config.has_host_shell_token() {
                config = config.with_host_shell_token(connection.shell_token());
            }
            selected_identity = Some(connection.identity);
        } else if implicit_endpoint && options.for_shutdown {
            return Err(KernelClientError::Bootstrap(
                "No running Host in the selected data directory".into(),
            ));
        }
        if let Some(token) = options.host_shell_token {
            config.host_shell_token = Some(token);
        }
        config.validate_host_shell_token()?;
        let mut address = kernel_address(&config.base_url)?;
        if private_port {
            // Only bind after validating the numeric loopback address. A new
            // shared Host never reuses a listener at its selected endpoint.
            address = private_address(address.ip(), None)?;
        }
        config.base_url = format!("http://{address}");
        if options.for_shutdown {
            let mut client = HttpKernelClient::new(config.clone())?;
            let remaining = || {
                startup::remaining(deadline)
                    .map_err(|error| KernelClientError::Bootstrap(error.to_string()))
            };
            let identity = match selected_identity {
                Some(identity) => identity,
                None => client.host_identity(remaining()?).await?,
            };
            let reply = client
                .http
                .post(client.url("/api/host/update"))
                .timeout(remaining()?)
                .json(&json!({"action":"quitStatus", "expectedIdentity":identity}))
                .send()
                .await?
                .json()
                .await?;
            let status: achbit_kernel_abi::HostQuitStatus = decode_api_data(reply)?;
            if let achbit_kernel_abi::HostQuitStatus::InitializationFailed { code, message } =
                status
            {
                eprintln!("{code}: {message}");
            }
            client.shutdown_identity = Some(identity);
            return Self::attached(
                client,
                KernelBootstrapGuard::external(),
                &config,
                false,
                deadline,
            );
        }
        if private_port {
            return Self::start_owned(config, address, true, options.persistent, deadline);
        }
        if let Some(client) = probe_existing_kernel(&config, deadline).await? {
            return Self::attached(
                client,
                KernelBootstrapGuard::external(),
                &config,
                options.persistent,
                deadline,
            );
        }

        if !auto_start {
            if !config.has_host_shell_token() {
                return Err(KernelClientError::HostConnectionTokenMissing);
            }
            return Err(KernelClientError::DaemonUnavailable {
                base_url: config.base_url.clone(),
                reason: "automatic startup is disabled".to_string(),
            });
        }

        let Some(_start_lock) = acquire_kernel_start_lock(address)? else {
            if !config.has_host_shell_token() {
                return Err(KernelClientError::HostConnectionTokenMissing);
            }
            loop {
                if let Some(client) = probe_existing_kernel(&config, deadline).await? {
                    return Self::attached(
                        client,
                        KernelBootstrapGuard::external(),
                        &config,
                        options.persistent,
                        deadline,
                    );
                }
                if Instant::now() >= deadline {
                    break;
                }
                startup::pause(deadline);
            }
            return Err(KernelClientError::DaemonUnavailable {
                base_url: config.base_url.clone(),
                reason: "another owner is starting the Kernel, but its authenticated health endpoint did not become ready".to_string(),
            });
        };
        if let Some(client) = probe_existing_kernel(&config, deadline).await? {
            return Self::attached(
                client,
                KernelBootstrapGuard::external(),
                &config,
                options.persistent,
                deadline,
            );
        }
        Self::start_owned(config, address, false, options.persistent, deadline)
    }

    fn start_owned(
        mut config: KernelClientConfig,
        mut address: SocketAddr,
        private_port: bool,
        persistent: bool,
        deadline: Instant,
    ) -> KernelClientResult<Self> {
        let kernel_bin = find_kernel_binary()?.ok_or_else(|| {
            KernelClientError::Bootstrap(
                "cannot find achbit-kernel or achbit-kernel-daemon; set ACHBIT_KERNEL_BIN"
                    .to_string(),
            )
        })?;
        let mut conflict = None;
        loop {
            let host = address.ip().to_string();
            let port = address.port().to_string();
            // Fixed endpoints have already passed admission in connect().
            let _private_lock = if private_port {
                Some(acquire_kernel_start_lock(address)?.ok_or_else(|| {
                    KernelClientError::Bootstrap(format!("Host port {port} is already reserved"))
                })?)
            } else {
                None
            };
            let owned_token = generate_local_token(HOST_SHELL_TOKEN_PREFIX)?;
            let owned_instance_id = generate_local_token(HOST_INSTANCE_ID_PREFIX)?;
            let (mut command, log_path) =
                kernel_command(&kernel_bin, &host, &port, &owned_token, &owned_instance_id)?;
            let owned_config = config.clone().with_host_shell_token(owned_token.clone());
            let client = HttpKernelClient::new(owned_config.clone())?;
            let started = startup::start_owned_ready(
                &mut command,
                deadline,
                |process, probe_deadline| {
                    let target = OwnedKernelStartupTarget {
                        address,
                        expected_instance_id: owned_instance_id.clone(),
                        expected_pid: process.child.id(),
                    };
                    let identity = startup_kernel_identity(&target, probe_deadline)?;
                    let request = format!("GET /api/health HTTP/1.1\r\nHost: {address}\r\n{HOST_SHELL_TOKEN_HEADER}: {owned_token}\r\nConnection: close\r\n\r\n");
                    let value = achbit_host_connection::loopback_http::request_loopback_json_until(
                        &host,
                        &port,
                        &request,
                        probe_deadline,
                    )?;
                    let health = decode_health(value).map_err(std::io::Error::other)?;
                    if !health.ok {
                        return Err(std::io::Error::other(
                            "Kernel health endpoint reported an unhealthy state",
                        ));
                    }
                    Ok(identity)
                },
            );
            let process = match started {
                Ok((process, _)) => process,
                Err(error)
                    if private_port
                        && conflict.is_none()
                        && startup::owned_bind_conflict(&error)
                        && startup::remaining(deadline).is_ok() =>
                {
                    // The child and its tree are gone. Only one fresh private
                    // address is allowed, under the original startup deadline.
                    conflict = Some(format!("{}: {error}", config.base_url));
                    address = private_address(address.ip(), Some(address.port()))?;
                    config.base_url = format!("http://{address}");
                    continue;
                }
                Err(error) => {
                    let reason = match conflict {
                        Some(first) => format!("{first}; replacement failed: {error}"),
                        None => error.to_string(),
                    };
                    return Err(KernelClientError::Bootstrap(format!(
                        "{reason}; log: {}",
                        log_path.display()
                    )));
                }
            };
            #[cfg(windows)]
            if let Err(error) = process.job.release_on_close() {
                let mut process = process;
                let cleanup = terminate_owned_process_tree_until(&mut process, deadline).err();
                return Err(KernelClientError::Bootstrap(format!(
                    "{error}; cleanup: {cleanup:?}"
                )));
            }
            return Self::attached(
                client,
                KernelBootstrapGuard::owned(process),
                &owned_config,
                persistent,
                deadline,
            );
        }
    }

    pub fn client(&self) -> &HttpKernelClient {
        &self.client
    }
}

pub struct KernelBootstrapGuard {
    process: Option<OwnedHostProcess>,
}

impl KernelBootstrapGuard {
    fn external() -> Self {
        Self { process: None }
    }

    fn owned(process: OwnedHostProcess) -> Self {
        Self {
            process: Some(process),
        }
    }
}

impl Drop for KernelBootstrapGuard {
    fn drop(&mut self) {
        // The connection lease notifies the Host; only the Host decides whether work permits exit.
        drop(self.process.take());
    }
}

struct OwnedKernelStartupTarget {
    address: SocketAddr,
    expected_instance_id: String,
    expected_pid: u32,
}

#[derive(Deserialize)]
struct HostApiEnvelope<T> {
    ok: bool,
    data: Option<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub service: String,
    pub ok: bool,
    pub raw: Value,
}

/// Absence permits startup; a listener's authentication and health failures do not.
async fn probe_existing_kernel(
    config: &KernelClientConfig,
    deadline: Instant,
) -> KernelClientResult<Option<HttpKernelClient>> {
    if !probe_kernel_tcp(&config.base_url, deadline)? {
        return Ok(None);
    }
    if !config.has_host_shell_token() {
        return Err(KernelClientError::HostConnectionTokenMissing);
    }
    let client = HttpKernelClient::new(config.clone())?;
    let timeout = startup::remaining(deadline)
        .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?;
    let health = async {
        let value = client
            .http
            .get(client.url("/api/health"))
            .timeout(timeout)
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        decode_health(value)
    }
    .await;
    let reason = match health {
        Ok(status) if status.ok => return Ok(Some(client)),
        Ok(_) => "Kernel health endpoint reported an unhealthy state".to_string(),
        Err(KernelClientError::Http(error))
            if error.status() == Some(reqwest::StatusCode::UNAUTHORIZED) =>
        {
            return Err(KernelClientError::HostConnectionRejected {
                base_url: config.base_url.clone(),
            });
        }
        Err(error) => error.to_string(),
    };
    Err(KernelClientError::DaemonUnavailable {
        base_url: config.base_url.clone(),
        reason,
    })
}

fn generate_local_token(prefix: &str) -> KernelClientResult<String> {
    let mut entropy = [0_u8; HOST_TOKEN_ENTROPY_BYTES];
    getrandom::fill(&mut entropy).map_err(|error| {
        KernelClientError::Bootstrap(format!(
            "operating-system CSPRNG could not create a Host connection token: {error}"
        ))
    })?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(prefix.len() + entropy.len() * 2);
    encoded.push_str(prefix);
    for &byte in &entropy {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    entropy.fill(0);
    Ok(encoded)
}

fn private_address(host: IpAddr, previous: Option<u16>) -> KernelClientResult<SocketAddr> {
    let select = || std::net::TcpListener::bind((host, 0));
    let address = select()
        .and_then(|listener| {
            let address = listener.local_addr()?;
            if previous == Some(address.port()) {
                // Keep the duplicate reservation alive while the OS selects a distinct port.
                select()?.local_addr()
            } else {
                Ok(address)
            }
        })
        .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?;
    Ok(address)
}

fn probe_kernel_tcp(base_url: &str, deadline: Instant) -> KernelClientResult<bool> {
    let address = kernel_address(base_url)?;
    let host = address.ip().to_string();
    let port = address.port().to_string();
    let timeout = startup::remaining(deadline)
        .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?
        .min(Duration::from_millis(180));
    match achbit_host_connection::loopback_http::connect_loopback(&host, &port, timeout) {
        Ok(_) => Ok(true),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::TimedOut
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(KernelClientError::Bootstrap(error.to_string())),
    }
}

fn kernel_address(base_url: &str) -> KernelClientResult<SocketAddr> {
    // HostClientLease speaks plain HTTP to one authority. Treat userinfo,
    // paths and malformed bracket suffixes as invalid, never as local aliases.
    let invalid = || KernelClientError::Bootstrap("Expected a local HTTP Host address".into());
    let authority = base_url.strip_prefix("http://").ok_or_else(invalid)?;
    if authority.contains(['@', '/', '?', '#', '\\']) {
        return Err(invalid());
    }
    let (host, port) = if authority.starts_with('[') {
        let (host, tail) = authority.split_at(authority.find(']').ok_or_else(invalid)? + 1);
        let port = if tail.is_empty() {
            "80"
        } else {
            tail.strip_prefix(':').ok_or_else(invalid)?
        };
        (host, port)
    } else {
        authority.split_once(':').unwrap_or((authority, "80"))
    };
    let ip = achbit_host_connection::loopback_http::parse_loopback_host(host)
        .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?;
    if !matches!(
        ip,
        IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) | IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
    ) {
        return Err(invalid());
    }
    let port = achbit_host_connection::loopback_http::parse_port(port)
        .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?;
    Ok(SocketAddr::new(ip, port))
}

fn find_kernel_binary() -> KernelClientResult<Option<PathBuf>> {
    if let Some(path) = achbit_host_connection::configured_path("ACHBIT_KERNEL_BIN")
        .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?
    {
        if path.is_file() {
            return Ok(Some(path));
        }
        return Err(KernelClientError::Bootstrap(format!(
            "ACHBIT_KERNEL_BIN points to a missing file: {}",
            path.display()
        )));
    }

    let executable =
        std::env::current_exe().map_err(|error| KernelClientError::Bootstrap(error.to_string()))?;
    let directory = executable.parent().ok_or_else(|| {
        KernelClientError::Bootstrap("executable directory is unavailable".into())
    })?;
    let candidate = directory.join(format!("achbit-kernel{}", std::env::consts::EXE_SUFFIX));
    Ok(candidate.is_file().then_some(candidate))
}

fn kernel_command(
    kernel_bin: &Path,
    host: &str,
    port: &str,
    host_shell_token: &str,
    host_instance_id: &str,
) -> KernelClientResult<(Command, PathBuf)> {
    port.parse::<u16>().map_err(|_| {
        KernelClientError::Bootstrap("Kernel port is not a valid TCP port".to_string())
    })?;
    let kernel_dir = kernel_bin
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let directories = achbit_host_connection::UserDirectories::resolve()
        .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?;
    let (log_file, log_path) = open_kernel_log_file(&directories.log_dir)?;
    let stderr = log_file.try_clone().map_err(|error| {
        KernelClientError::Bootstrap(format!("failed to clone kernel log handle: {error}"))
    })?;
    let mut command = Command::new(kernel_bin);
    directories.configure_child(&mut command);
    let resources = achbit_host_connection::runtime_root(&kernel_dir)
        .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?;
    achbit_host_connection::configure_runtime_child(&mut command, &resources)
        .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?;
    command
        .current_dir(&kernel_dir)
        .env("ACHBIT_HOST", host)
        .env("ACHBIT_PORT", port)
        .env(HOST_SHELL_TOKEN_ENV, host_shell_token)
        .env(HOST_INSTANCE_ID_ENV, host_instance_id)
        .env(HOST_LIFETIME_ENV, "automatic")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(stderr));

    Ok((command, log_path))
}

fn startup_kernel_identity(
    target: &OwnedKernelStartupTarget,
    deadline: Instant,
) -> std::io::Result<HostProcessIdentity> {
    let request = format!(
        "GET /api/host/identity HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        target.address
    );
    let envelope: HostApiEnvelope<HostProcessIdentity> =
        achbit_host_connection::loopback_http::request_loopback_json_until(
            &target.address.ip().to_string(),
            &target.address.port().to_string(),
            &request,
            deadline,
        )?;
    let identity = envelope.data.filter(|_| envelope.ok).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "owned Kernel identity response is missing data",
        )
    })?;
    if identity.service != KERNEL_DAEMON_SERVICE
        || identity.instance_id != target.expected_instance_id
        || identity.pid != target.expected_pid
        || identity.address != format!("http://{}", target.address)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "owned Kernel public identity did not match its startup target",
        ));
    }
    Ok(identity)
}

fn acquire_kernel_start_lock(
    address: SocketAddr,
) -> KernelClientResult<Option<achbit_host_connection::HostStartGuard>> {
    let temporary = achbit_host_connection::UserDirectories::resolve()
        .map(|directories| directories.temp_dir)
        .map_err(|error| KernelClientError::Bootstrap(error.to_string()))?;
    achbit_host_connection::HostStartGuard::try_acquire_port(
        &temporary,
        &address.ip().to_string(),
        &address.port().to_string(),
    )
    .map_err(|error| KernelClientError::Bootstrap(error.to_string()))
}

fn open_kernel_log_file(log_dir: &Path) -> KernelClientResult<(File, PathBuf)> {
    open_log_in_dir(log_dir).map_err(|error| {
        KernelClientError::Bootstrap(format!(
            "failed to open kernel log at {}: {error}",
            log_dir.display()
        ))
    })
}

fn open_log_in_dir(log_dir: &Path) -> std::io::Result<(File, PathBuf)> {
    std::fs::create_dir_all(log_dir)?;
    let path = log_dir.join("achbit-kernel.log");
    let file = OpenOptions::new().create(true).append(true).open(&path)?;
    Ok((file, path))
}

#[test]
fn startup_requires_an_unambiguous_loopback_authority() {
    for (url, authority) in [
        ("http://localhost:1234", "127.0.0.1:1234"),
        ("http://127.0.0.1", "127.0.0.1:80"),
        ("http://[::1]:4321", "[::1]:4321"),
        ("http://[0:0:0:0:0:0:0:1]", "[::1]:80"),
    ] {
        assert_eq!(kernel_address(url).unwrap().to_string(), authority);
    }
    for url in [
        "http://[::1]evil:80",
        "http://[::1]:80@192.0.2.1",
        "http://192.0.2.1#@localhost",
        "http://localhost.example:80",
        "http://::1:1234",
        "http://0.0.0.0:80",
        "http://[::]:80",
        "http://[::ffff:192.0.2.1]:80",
    ] {
        assert!(kernel_address(url).is_err(), "{url}");
    }
    let error = kernel_address("http://[::1]:65536").unwrap_err();
    assert!(error.to_string().contains("Invalid Host port"));
}

#[test]
fn environment_cannot_enable_launch_for_attach_only_clients() {
    let options = KernelBootstrapOptions::new(None);
    let attach_only = [
        options.clone().auto_start(false),
        options.clone().host_data_dir(Some(PathBuf::from("data"))),
        options.clone().for_shutdown(true),
    ];
    for setting in [None, Some("1"), Some("true"), Some(""), Some("other")] {
        assert!(options.auto_start_allowed(setting));
        for client in &attach_only {
            assert!(!client.auto_start_allowed(setting));
        }
    }
    for setting in ["0", " False ", "NO", "off"] {
        assert!(!options.auto_start_allowed(Some(setting)));
    }
}

#[cfg(all(test, unix))]
mod ownership_tests {
    use super::*;

    #[tokio::test]
    async fn startup_external_health_obeys_remaining_deadline_without_terminating_host() {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let _probe = listener.accept().unwrap();
            let (mut stream, _) = listener.accept().unwrap();
            stream.read_exact(&mut [0; 1]).unwrap();
            std::thread::sleep(Duration::from_millis(250));
            listener
        });
        let token = generate_local_token(HOST_SHELL_TOKEN_PREFIX).unwrap();
        let config =
            KernelClientConfig::new(format!("http://{address}")).with_host_shell_token(token);
        let start = Instant::now();
        let result = probe_existing_kernel(&config, start + Duration::from_millis(100)).await;
        assert!(matches!(
            result,
            Err(KernelClientError::DaemonUnavailable { .. })
        ));
        assert!(start.elapsed() < Duration::from_millis(250));
        let listener = server.join().unwrap();
        assert_eq!(listener.local_addr().unwrap(), address);
    }

    #[test]
    fn closing_a_client_leaves_the_ready_host_running() {
        let child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id() as libc::pid_t;
        let guard = KernelBootstrapGuard::owned(OwnedHostProcess {
            child,
            process_group_id: pid,
        });
        drop(guard);
        let mut status = 0;
        let still_running = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) == 0 };
        // Reclaim only this test's child, including when the assertion fails.
        if still_running {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
                libc::waitpid(pid, &mut status, 0);
            }
        }
        assert!(
            still_running,
            "a client exit must not terminate the shared Host"
        );
    }
}

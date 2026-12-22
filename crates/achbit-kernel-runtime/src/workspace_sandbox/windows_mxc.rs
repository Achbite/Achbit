//! Experimental native Windows workspace Shell. No registry of grants or
//! profile lifecycle is shared with LPAC. The SDK owns the PSEC and its Job.
use super::{
    diagnostics::{Phase, Trace},
    unavailable, windows, windows_policy, SandboxBackend, SandboxProcessRequest, SandboxStatus,
};
use crate::executors::{KernelToolExecutionContext, KernelToolExecutionResult};
use crate::file_access::process_visible_path;
use achbit_kernel_abi::{KernelError, KernelResult};
use mxc_sdk::v1::{
    self,
    configs::{ProcessContainerConfig, ProcessContainerNetwork},
    policy::NetworkRuntimeConfig,
    ContainerRequest, Containment, FilesystemPolicy, NetworkAction, NetworkEgressPolicy,
    NetworkIngressPolicy, NetworkPolicy,
};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

pub(crate) const ID: &str = "windows-mxc";
pub(super) struct Backend;

// Opt-in native launch for affected read-only PSEC builds. Process creation
// supplies the requested cwd without an in-process SetCurrentDirectoryW.
pub(crate) const POWERSHELL_NATIVE: &str = include_str!("windows_mxc/launch_native.ps1");

// PSEC 1.0 can admit the exact directory without admitting the ancestors
// PowerShell walks to initialize its FileSystem provider. Use a process-local
// drive at the actual OS cwd in that case, without granting any parent reads.
pub(crate) const POWERSHELL_CWD: &str = r#"if ($PWD.ProviderPath -ne [Environment]::CurrentDirectory) {
    New-PSDrive -Name Workspace -PSProvider FileSystem -Root ([Environment]::CurrentDirectory) -ErrorAction Stop | Out-Null
    Set-Location -LiteralPath 'Workspace:\' -ErrorAction Stop
    # The FileSystem provider normalizes DOS paths from the volume root and
    # tries to read inaccessible ancestors. Map only absolute paths inside
    # this temporary drive. Keep the real cmdlet for provider semantics.
    function Set-Location {
        [CmdletBinding(DefaultParameterSetName='Path')]
        param(
            [Parameter(Position=0, ParameterSetName='Path', ValueFromPipeline=$true, ValueFromPipelineByPropertyName=$true)]
            [string]$Path,
            [Parameter(Mandatory=$true, ParameterSetName='LiteralPath', ValueFromPipelineByPropertyName=$true)]
            [Alias('PSPath','LP')][string]$LiteralPath,
            [Parameter(ParameterSetName='Stack', ValueFromPipelineByPropertyName=$true)]
            [string]$StackName,
            [switch]$PassThru
        )
        process {
            $key = $PSCmdlet.ParameterSetName
            if ($key -ne 'Stack' -and $PSBoundParameters.ContainsKey($key) -and $PSBoundParameters[$key]) {
                $value = $PSBoundParameters[$key].Replace('/', '\')
                $base = (Get-PSDrive -Name Workspace -PSProvider FileSystem -ErrorAction Stop).Root.TrimEnd('\')
                if ($value.Equals($base, [StringComparison]::OrdinalIgnoreCase) -or
                    $value.StartsWith(($base + '\'), [StringComparison]::OrdinalIgnoreCase)) {
                    $tail = $value.Substring($base.Length)
                    if ($tail -notmatch '(^|\\)\.\.(\\|$)') {
                        $PSBoundParameters[$key] = 'Workspace:\' + $tail.TrimStart('\')
                    }
                }
            }
            Microsoft.PowerShell.Management\Set-Location @PSBoundParameters
        }
    }
}
"#;

impl SandboxBackend for Backend {
    fn id(&self) -> &str {
        ID
    }

    fn probe(&self) -> SandboxStatus {
        SandboxStatus::observed(ID, check_psec(None, None))
    }

    fn check_support(&self, request: &SandboxProcessRequest<'_>, _: u64) -> Result<(), String> {
        if let Some(grant) = &request.context.file_access.git_tag_grant {
            let expected =
                crate::file_access::GitTagCreation::from_invocation(&request.invocation.input);
            if expected.is_none()
                || grant.creation != expected
                || request.context.file_access.network_access
            {
                return Err(
                    "MXC requires a matching, offline one-call Git tag transaction.".into(),
                );
            }
        }
        // Check PSEC against the concrete request at launch, not a cached probe.
        Ok(())
    }

    fn execute(
        &self,
        request: SandboxProcessRequest<'_>,
    ) -> KernelResult<KernelToolExecutionResult> {
        crate::executors::execute_workspace_shell(request)
    }
}

fn check_psec(
    request: Option<&ContainerRequest>,
    trace: Option<&mut Trace<'_>>,
) -> Result<(), String> {
    let probe = v1::probe(request).map_err(sdk_error)?;
    if let Some(trace) = trace {
        trace.mxc_probe = Some(serde_json::json!({
            "tier":probe.tier,
            "denyPaths":probe.probes.base_container_supports_deny_paths,
            "enumeratePaths":probe.probes.base_container_supports_enumerate_paths,
            "hostLoopbackIngress":probe.probes.base_container_supports_ingress_host_loopback_allow,
            "nativeCapture":probe.probes.native_capture_available,
        }));
    }
    if let Some(error) = probe.error {
        return Err(error);
    }
    if probe.tier != Some("base-container") || probe.needs_dacl_augmentation != Some(false) {
        return Err("MXC could not confirm native ProcessContainer without DACL changes.".into());
    }
    if request
        .and_then(|r| r.filesystem.as_ref())
        .is_some_and(|fs| !fs.denied_paths.is_empty())
        && !probe.probes.base_container_supports_deny_paths
    {
        return Err("MXC cannot enforce the workspace parent denial on this Windows build.".into());
    }
    if request.and_then(|r| r.network.as_ref()).is_some_and(|n| {
        n.runtime_config.is_some()
            && matches!(
                n.ingress.as_ref().and_then(|i| i.host_loopback.as_ref()),
                Some(NetworkAction::Allow)
            )
    }) && !probe
        .probes
        .base_container_supports_identityless_loopback_proxy
    {
        return Err(
            "MXC does not support the requested local Debug proxy on this Windows build.".into(),
        );
    }
    Ok(())
}

pub(crate) fn sdk_error(error: v1::Error) -> String {
    let mut message = format!("MXC {}: {}", error.code, error.message);
    if let Some(operation) = error.operation {
        message.push_str(&format!(" (operation: {operation})"));
    }
    if let Some(code) = error.native_code {
        message.push_str(&format!(" (native: {code})"));
    }
    message
}

fn text(value: &OsStr) -> KernelResult<&str> {
    value.to_str().ok_or_else(|| {
        KernelError::InvalidCommand(
            "MXC requires Unicode command, path and environment strings.".into(),
        )
    })
}

fn path(value: &Path) -> KernelResult<String> {
    text(value.as_os_str())?;
    Ok(text(process_visible_path(value).as_os_str())?.into())
}

#[derive(Serialize, Deserialize)]
enum Network {
    Offline,
    Direct,
    LocalProxy { port: u16, peer: Option<String> },
}

impl Network {
    fn for_call(approved: bool) -> Result<Self, String> {
        if !approved {
            return Ok(Self::Offline);
        }
        if !cfg!(feature = "debug-windows-sandbox") {
            return Ok(Self::Direct);
        }
        // The host explicitly selects the development proxy. Never infer a
        // change in loopback policy from a Shell's ambient proxy variables.
        let peer = std::env::var_os("ACHBIT_DEBUG_MXC_PROXY_PEER");
        let Some(endpoint) = std::env::var_os("ACHBIT_DEBUG_MXC_PROXY") else {
            if peer.is_some() {
                return Err("ACHBIT_DEBUG_MXC_PROXY_PEER requires ACHBIT_DEBUG_MXC_PROXY.".into());
            }
            return Ok(Self::Direct);
        };
        let port = endpoint
            .to_str()
            .and_then(|url| url.strip_prefix("http://127.0.0.1:"))
            .map(|s| s.strip_suffix('/').unwrap_or(s))
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|port| *port != 0)
            .ok_or(
                "ACHBIT_DEBUG_MXC_PROXY requires http://127.0.0.1:<port> without credentials.",
            )?;
        let peer = peer
            .map(|name| {
                name.into_string()
                    .ok()
                    .filter(|s| !s.is_empty() && !s.contains(char::is_whitespace))
                    .ok_or("Expected an MXC proxy package family name or AppContainer profile.")
            })
            .transpose()?;
        Ok(Self::LocalProxy { port, peer })
    }

    fn policy(self, config: &mut ProcessContainerConfig) -> NetworkPolicy {
        use NetworkAction::{Allow, Deny};
        let (egress, ingress, loopback, runtime_config) = match self {
            Self::Offline => (Deny, Deny, Deny, None),
            Self::Direct => (Allow, Allow, Deny, None),
            // MXC proxy-only mode enforces this endpoint separately from
            // HTTP_PROXY. It rejects direct rules alongside a runtime proxy.
            Self::LocalProxy { port, peer } => {
                let loopback = if let Some(peer) = peer {
                    let mut network = ProcessContainerNetwork::default();
                    network.allowed_proxy_peer = Some(peer);
                    config.network = Some(network);
                    Deny
                } else {
                    Allow
                };
                let runtime = NetworkRuntimeConfig {
                    network_proxy: Some(format!("http://127.0.0.1:{port}")),
                };
                (Deny, Allow, loopback, Some(runtime))
            }
        };
        NetworkPolicy {
            egress: Some(NetworkEgressPolicy {
                default: Some(egress),
                ..Default::default()
            }),
            ingress: Some(NetworkIngressPolicy {
                default: Some(ingress),
                host_loopback: Some(loopback),
            }),
            runtime_config,
        }
    }
}

// The ConPTY owner must be a separate process. Send only the admitted
// invocation over its private pipe, using one policy builder for both modes.
#[derive(Serialize, Deserialize)]
pub(super) struct Invocation {
    command: String,
    cwd: String,
    environment: Vec<(String, String)>,
    read: Vec<String>,
    write: Vec<String>,
    denied: Vec<String>,
    network: Network,
    powershell: bool,
    #[serde(default)]
    pub(super) bundled_bash: bool,
}

impl Invocation {
    pub(super) fn request(self) -> ContainerRequest {
        let mut config = ProcessContainerConfig::default();
        config.capabilities = windows_policy::capabilities(false)
            .into_iter()
            .map(String::from)
            .collect();
        let mut filesystem = FilesystemPolicy::default();
        filesystem.readonly_paths = self.read;
        filesystem.readwrite_paths = self.write;
        filesystem.denied_paths = self.denied;
        let network = self.network.policy(&mut config);
        ContainerRequest {
            containment: Containment::ProcessContainer(config),
            working_directory: Some(self.cwd),
            environment: Some(self.environment),
            inherit_default_environment: Some(false),
            filesystem: Some(filesystem),
            // PowerShell needs Win32k. Keep the isolated desktop without
            // clipboard, input injection or desktop system control.
            ui: Some(v1::UiPolicy {
                disable: !self.powershell,
                ..Default::default()
            }),
            network: Some(network),
            ..ContainerRequest::new(self.command)
        }
    }
}

pub(crate) enum Prepared {
    Pipes(Box<ContainerRequest>),
    Terminal(Vec<u8>),
}

/// Validate the exact commit without using the project's config, hooks,
/// replacement refs, aliases, or the user's shell and network grants.
pub(crate) fn verify_tag(
    root: &Path,
    temporary: &Path,
    bin: &Path,
    oid: &str,
    tool: &str,
    trace: &mut Trace<'_>,
) -> KernelResult<Prepared> {
    let repo = temporary.join("verify.git");
    let setup = |e: std::io::Error| unavailable(tool, format!("Prepare private Git database: {e}"));
    std::fs::create_dir(&repo).map_err(setup)?;
    std::fs::create_dir_all(repo.join("refs/heads")).map_err(setup)?;
    std::fs::create_dir(repo.join("objects")).map_err(setup)?;
    std::fs::write(repo.join("HEAD"), b"ref: refs/heads/check\n").map_err(setup)?;
    let objects = root.join(".git/objects");
    let environment = vec![
        (
            "SystemRoot".into(),
            std::env::var("SystemRoot")
                .map_err(|_| unavailable(tool, "Missing Windows system root"))?,
        ),
        ("HOME".into(), path(temporary)?),
        ("LOCALAPPDATA".into(), path(temporary)?),
        ("TEMP".into(), path(temporary)?),
        ("TMP".into(), path(temporary)?),
        ("GIT_DIR".into(), path(&repo)?),
        ("GIT_OBJECT_DIRECTORY".into(), path(&objects)?),
        ("GIT_NO_LAZY_FETCH".into(), "1".into()),
        ("GIT_NO_REPLACE_OBJECTS".into(), "1".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("GIT_CONFIG_GLOBAL".into(), "NUL".into()),
        ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
    ];
    let request = Invocation {
        command: format!(
            "{} cat-file -t {}",
            windows::quote(&path(&bin.join("git.exe"))?),
            oid
        ),
        cwd: path(temporary)?,
        environment,
        read: vec![path(&objects)?, path(bin)?],
        write: vec![path(temporary)?],
        denied: root.parent().map(path).transpose()?.into_iter().collect(),
        network: Network::Offline,
        powershell: false,
        bundled_bash: false,
    }
    .request();
    trace.at(Phase::Policy, "mxcTagProbe");
    check_psec(Some(&request), Some(trace)).map_err(|e| unavailable(tool, e))?;
    Ok(Prepared::Pipes(Box::new(request)))
}

pub(crate) fn prepare(
    command: &Command,
    context: &KernelToolExecutionContext,
    root: &Path,
    mode: &str,
    temporary: &Path,
    tool: &str,
    terminal: bool,
    trace: &mut Trace<'_>,
) -> KernelResult<Prepared> {
    windows::check_launch(&context.cancellation)?;
    trace.at(Phase::Policy, "writeScope");
    let files = &context.file_access;
    let executable = Path::new(command.get_program());
    let grants = windows_policy::grants(
        root,
        mode,
        context.workspace_write_targets.as_deref(),
        temporary,
        executable,
        files,
    )?;
    let (mut read, mut write) = (Vec::new(), Vec::new());
    for grant in grants {
        use windows_policy::Access;
        let targets = match grant.access {
            Access::Read => &mut read,
            Access::Write => &mut write,
            // An LPAC traversal hint does not authorize enumerating a parent.
            // PSEC does not need LPAC ACEs. Do not translate these into read grants.
            Access::Traverse => continue,
            Access::GitDirectory => {
                return Err(unavailable(tool, "MXC cannot grant Git tag writes."))
            }
        };
        targets.push(path(&grant.path)?);
    }
    // Keep the prepared executable and arguments. Never run the script text
    // through an additional command interpreter or inherit the Host environment.
    let mut line = windows::quote(&path(executable)?);
    for arg in command.get_args() {
        line.push(' ');
        line.push_str(&windows::quote(text(arg)?));
    }
    let cwd = command
        .get_current_dir()
        .ok_or_else(|| unavailable(tool, "Missing Shell cwd"))?;
    trace.at(Phase::Policy, "mxcNetwork");
    let network = Network::for_call(files.network_access).map_err(|e| unavailable(tool, e))?;
    let mut environment = Vec::new();
    for (name, value) in command.get_envs() {
        if let Some(value) = value {
            // The SDK injects the selected endpoint. A conflicting NO_PROXY,
            // ALL_PROXY or credential-bearing inherited URL must not win.
            if matches!(network, Network::LocalProxy { .. })
                && crate::shell_environment::PROXY_VARIABLES
                    .iter()
                    .any(|key| name.eq_ignore_ascii_case(key))
            {
                continue;
            }
            environment.push((text(name)?.to_owned(), text(value)?.to_owned()));
        }
    }
    // Only the packaged Bash needs its own DLLs, utilities and mount table.
    // User-selected programs keep their existing grants and search path.
    let mut bundled_bash = false;
    if executable
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("bash.exe"))
    {
        if let Some(base) = crate::shell_environment::packaged_msys2()
            .map_err(|e| unavailable(tool, e.to_string()))?
            .filter(|dir| process_visible_path(executable) == dir.join("usr/bin/bash.exe"))
        {
            bundled_bash = true;
            let bin = base.join("usr/bin");
            read.push(path(&bin)?);
            read.push(path(&base.join("etc"))?);
            let mut tools = vec![bin];
            if !files.network_access {
                let offline = base.join("offline");
                read.push(path(&offline)?);
                tools.push(offline);
            }
            if let Some((_, current)) = environment
                .iter_mut()
                .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
            {
                *current = std::env::join_paths(
                    tools
                        .into_iter()
                        .chain(std::env::split_paths(current.as_str())),
                )
                .map_err(|e| unavailable(tool, e.to_string()))?
                .into_string()
                .map_err(|_| unavailable(tool, "Invalid MSYS2 search path"))?;
            }
        }
    }
    // Omitting the parent still exposes its attributes on some PSEC builds.
    // Deny it explicitly. The more specific admitted paths remain accessible.
    // Never infer this boundary from a selected working subdirectory.
    let denied = root.parent().map(path).transpose()?.into_iter().collect();
    let invocation = Invocation {
        command: line,
        cwd: path(cwd)?,
        environment,
        read,
        write,
        denied,
        network,
        powershell: tool == "powershell",
        bundled_bash,
    };
    let frame = terminal
        .then(|| serde_json::to_vec(&invocation))
        .transpose()
        .map_err(|error| unavailable(tool, format!("Encode MXC terminal request: {error}")))?;
    let request = invocation.request();
    trace.at(Phase::Policy, "mxcProbe");
    check_psec(Some(&request), Some(trace)).map_err(|error| unavailable(tool, error))?;
    windows::check_launch(&context.cancellation)?;
    Ok(match frame {
        Some(frame) => Prepared::Terminal(frame),
        None => Prepared::Pipes(Box::new(request)),
    })
}

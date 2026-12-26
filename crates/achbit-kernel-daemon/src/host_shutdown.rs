use crate::api_response::ApiResponse;
use crate::prelude::*;
use crate::{AppState, HostState};
use achbit_kernel_abi::{
    is_valid_host_instance_id, HostProcessIdentity, HostShutdownReceipt, HostShutdownRequest,
    HOST_INSTANCE_ID_ENV, HOST_SHUTDOWN_IDENTITY_CONFLICT, HOST_SHUTDOWN_OWNER,
    KERNEL_DAEMON_SERVICE,
};
use std::future::Future;
use std::sync::OnceLock;
use tokio::sync::{watch, OwnedRwLockWriteGuard};

static HOST_SHUTDOWN_RESULT: OnceLock<watch::Sender<Option<bool>>> = OnceLock::new();
static HOST_PROCESS_IDENTITY: OnceLock<HostProcessIdentity> = OnceLock::new();

fn daemon_identity_from_environment(
    address: SocketAddr,
) -> Result<HostProcessIdentity, &'static str> {
    let instance_id = std::env::var(HOST_INSTANCE_ID_ENV)
        .map_err(|_| "Host instance identity is not configured")?;
    if !is_valid_host_instance_id(&instance_id) {
        return Err("Host instance identity must contain 256 bits of entropy");
    }
    Ok(HostProcessIdentity {
        service: KERNEL_DAEMON_SERVICE.to_string(),
        instance_id,
        pid: std::process::id(),
        address: format!("http://{address}"),
    })
}

pub(crate) fn configure_host_process_identity(address: SocketAddr) -> Result<(), &'static str> {
    let identity = daemon_identity_from_environment(address)?;
    HOST_PROCESS_IDENTITY
        .set(identity)
        .map_err(|_| "Host process identity is already configured")
}

pub(crate) fn host_process_identity() -> &'static HostProcessIdentity {
    HOST_PROCESS_IDENTITY
        .get()
        .expect("Host process identity must be configured before serving")
}

pub(crate) async fn host_identity() -> Json<ApiResponse> {
    ApiResponse::ok(
        serde_json::to_value(host_process_identity())
            .expect("Host process identity must serialize"),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShutdownOptions {
    #[serde(default)]
    cancel_active_runs: bool,
}

pub(crate) async fn host_shutdown(
    State(state): State<HostState>,
    Query(options): Query<ShutdownOptions>,
    Json(request): Json<HostShutdownRequest>,
) -> Response {
    let identity = host_process_identity();
    if request.expected_identity != *identity {
        return (
            StatusCode::CONFLICT,
            ApiResponse::error(
                HOST_SHUTDOWN_IDENTITY_CONFLICT,
                "Host shutdown token does not match the running process identity",
            ),
        )
            .into_response();
    }
    match commit_host_shutdown(state, options.cancel_active_runs, None).await {
        Ok(receipt) => ApiResponse::ok(receipt).into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            ApiResponse::error("host_shutdown_failed", error),
        )
            .into_response(),
    }
}

/// Once verified, quit must outlive the requesting socket. Keep the update
/// barrier through cleanup even if the desktop times out waiting for its receipt.
pub(crate) async fn commit_host_shutdown(
    host: HostState,
    cancel_active_runs: bool,
    update_guard: Option<OwnedRwLockWriteGuard<()>>,
) -> Result<Value, String> {
    let cleanup_complete = if crate::host_lifecycle::begin_host_shutdown() {
        let cleanup = finish_host_shutdown(host, cancel_active_runs);
        tokio::spawn(async move {
            let complete = cleanup.await;
            drop(update_guard);
            complete
        })
        .await
        .map_err(|error| format!("Host shutdown task failed: {error}"))?
    } else {
        // A disconnected caller can retry while the original owner is still disposing.
        wait_for_shutdown(host_shutdown_signal().subscribe()).await
    };
    serde_json::to_value(HostShutdownReceipt {
        accepted: true,
        owner: HOST_SHUTDOWN_OWNER.to_string(),
        identity: host_process_identity().clone(),
        cleanup_complete,
    })
    .map_err(|error| error.to_string())
}

pub(crate) async fn shutdown_owned_host_resources(host: &HostState) -> bool {
    crate::host_lifecycle::begin_host_shutdown();
    host.execution.stop_admission();
    cleanup_owned_resources(host, false).await
}

async fn cleanup_owned_resources(host: &HostState, cancel_active_runs: bool) -> bool {
    let direct_cleanup_ok = host.execution.direct_chats.shutdown().await;
    let gui = host.gui.clone();
    let service_cleanup_ok = match tokio::task::spawn_blocking(move || {
        gui.lock()
            .map_err(|_| "Service plugin state lock poisoned".to_string())?
            .service_plugins
            .shutdown()
    })
    .await
    {
        Ok(Ok(())) => true,
        result => {
            eprintln!("Service plugin shutdown failed: {result:?}");
            false
        }
    };
    let services = match host.execution.wait().await {
        Ok(services) => services,
        // Initialization cleans up its partial resources before publishing errors.
        Err(_) => {
            let reader_ok = match host.reading_service().await {
                Ok(service) => matches!(
                    tokio::task::spawn_blocking(move || service.shutdown()).await,
                    Ok(Ok(()))
                ),
                Err(_) => true,
            };
            return direct_cleanup_ok
                && service_cleanup_ok
                && reader_ok
                && host.execution.initialization_cleanup_complete();
        }
    };
    let state = &AppState {
        local_agent: services.local_agent,
        session_service: services.session_service,
        host: host.clone(),
    };
    crate::conversation_api::shutdown_conversation_titles(state).await;
    let session_service = state.session_service.clone();
    let session_cleanup_ok = match tokio::task::spawn_blocking(move || {
        session_service.shutdown_for_update(cancel_active_runs)
    })
    .await
    {
        Ok(Ok(())) => true,
        Ok(Err(error)) => {
            eprintln!("Session shutdown failed: {}: {}", error.code, error.message);
            false
        }
        Err(error) => {
            eprintln!("Session shutdown task failed: {error}");
            false
        }
    };
    let local_agent = state.local_agent.clone();
    let plugin_cleanup_ok =
        match tokio::task::spawn_blocking(move || local_agent.shutdown_plugins()).await {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                eprintln!("Kernel shutdown failed: {error}");
                false
            }
            Err(error) => {
                eprintln!("Kernel shutdown task failed: {error}");
                false
            }
        };
    direct_cleanup_ok && service_cleanup_ok && session_cleanup_ok && plugin_cleanup_ok
}

fn host_shutdown_signal() -> &'static watch::Sender<Option<bool>> {
    HOST_SHUTDOWN_RESULT.get_or_init(|| watch::channel(None).0)
}

// Only the owner of the lifetime transition publishes a result. A task that
// unwinds or is dropped must also release observers and disconnected retries.
struct ShutdownResult<'a> {
    signal: &'a watch::Sender<Option<bool>>,
    complete: bool,
}

impl Drop for ShutdownResult<'_> {
    fn drop(&mut self) {
        self.signal.send_replace(Some(self.complete));
    }
}

pub(crate) fn finish_host_shutdown(
    host: HostState,
    cancel_active_runs: bool,
) -> impl Future<Output = bool> {
    // Stop admission synchronously, before handing cleanup to the detached task.
    host.execution.stop_admission();
    ShutdownResult {
        signal: host_shutdown_signal(),
        complete: false,
    }
    .run(async move { cleanup_owned_resources(&host, cancel_active_runs).await })
}

impl ShutdownResult<'_> {
    async fn run(mut self, cleanup: impl Future<Output = bool>) -> bool {
        self.complete = cleanup.await;
        self.complete
    }
}

pub(crate) async fn wait_for_host_shutdown() {
    wait_for_shutdown(host_shutdown_signal().subscribe()).await;
}

async fn wait_for_shutdown(mut requested: watch::Receiver<Option<bool>>) -> bool {
    loop {
        if let Some(complete) = *requested.borrow_and_update() {
            return complete;
        }
        requested
            .changed()
            .await
            .expect("Host shutdown signal remains owned for the process lifetime");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_notifies_existing_and_later_waiters() {
        // A local signal avoids changing the irreversible process-global latch.
        for complete in [true, false] {
            check_shutdown_waiters(complete).await;
        }
    }

    #[tokio::test]
    async fn shutdown_result_follows_the_cleanup_future() {
        let (signal, waiter) = watch::channel(None);
        let result = || ShutdownResult {
            signal: &signal,
            complete: false,
        };
        let interrupted = result().run(std::future::pending());
        assert_eq!(*waiter.borrow(), None);
        drop(interrupted);
        assert_eq!(*waiter.borrow(), Some(false));

        let success = result().run(std::future::ready(true));
        assert_eq!(*waiter.borrow(), Some(false));
        assert!(success.await);
        assert_eq!(*waiter.borrow(), Some(true));
    }

    async fn check_shutdown_waiters(complete: bool) {
        let (requested, first) = watch::channel(None);
        let first = tokio::spawn(wait_for_shutdown(first));
        let second = tokio::spawn(wait_for_shutdown(requested.subscribe()));
        tokio::task::yield_now().await;
        assert!(!first.is_finished());
        assert!(!second.is_finished());

        requested.send_replace(Some(complete));
        tokio::time::timeout(Duration::from_secs(1), async {
            assert_eq!(first.await.unwrap(), complete);
            assert_eq!(second.await.unwrap(), complete);
            assert_eq!(wait_for_shutdown(requested.subscribe()).await, complete);
        })
        .await
        .expect("every shutdown waiter must finish without another notification");
    }
}

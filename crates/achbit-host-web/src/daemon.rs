//! The SSH tunnel ends at this proxy. The shared Host behind it can restart
//! independently, publishing a new loopback address and shell credential.
use achbit_host_connection::LocalHostConnection;
use achbit_kernel_abi::HostProcessIdentity;
use std::{io, path::PathBuf, sync::Arc};
use tokio::sync::Mutex;

#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(super) struct Endpoint {
    pub base_url: String,
    pub client: reqwest::Client,
}

impl Endpoint {
    fn new(base_url: String, token: &str) -> Self {
        Self {
            base_url,
            client: super::daemon_client(token),
        }
    }
}

pub(super) struct SharedHost {
    root: PathBuf,
    current: Mutex<Option<(HostProcessIdentity, Endpoint)>>,
}

#[derive(Clone)]
pub(super) enum Target {
    Fixed(Endpoint),
    Ssh(Arc<SharedHost>),
}

impl Target {
    pub fn fixed(base_url: String, token: &str) -> Self {
        Self::Fixed(Endpoint::new(base_url, token))
    }

    pub fn ssh(root: PathBuf) -> Self {
        Self::Ssh(Arc::new(SharedHost {
            root,
            current: Mutex::default(),
        }))
    }

    /// The GUI's regular readiness probe checks the same publication as gui-attach.
    /// Switch the address and authenticated client together. Never replay a request.
    pub async fn endpoint(&self, probe: bool) -> io::Result<Endpoint> {
        let host = match self {
            Self::Fixed(endpoint) => return Ok(endpoint.clone()),
            Self::Ssh(host) => host,
        };
        let mut current = host.current.lock().await;
        if !probe {
            if let Some((_, endpoint)) = current.as_ref() {
                return Ok(endpoint.clone());
            }
        }
        // Discovery checks owner, permissions and live identity. Forget the stale
        // route even when the new Host hasn't published yet or verification fails.
        let previous = current.take();
        let root = host.root.clone();
        let connection = tokio::task::spawn_blocking(move || LocalHostConnection::discover(&root))
            .await
            .map_err(io::Error::other)??
            .ok_or_else(|| io::Error::other("Shared Host is not available for GUI attachment"))?;
        let endpoint = match previous {
            Some((identity, endpoint)) if identity == connection.identity => endpoint,
            _ => Endpoint::new(
                connection.identity.address.clone(),
                connection.shell_token(),
            ),
        };
        *current = Some((connection.identity, endpoint.clone()));
        Ok(endpoint)
    }
}

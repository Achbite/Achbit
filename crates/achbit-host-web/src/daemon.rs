//! The SSH tunnel ends at this proxy. The shared Host behind it can restart
//! independently, publishing a new loopback address and shell credential.
use achbit_host_connection::{HostClientLease, LocalHostConnection};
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
    current: Mutex<Option<AttachedHost>>,
}

struct AttachedHost {
    identity: HostProcessIdentity,
    endpoint: Endpoint,
    _lease: HostClientLease,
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
            if let Some(attached) = current.as_ref() {
                return Ok(attached.endpoint.clone());
            }
        }
        // Discovery checks owner, permissions and live identity. Forget the stale
        // route even when the new Host hasn't published yet or verification fails.
        let previous = current.take();
        let root = host.root.clone();
        let attached = tokio::task::spawn_blocking(move || {
            let connection = LocalHostConnection::discover(&root)?.ok_or_else(|| {
                io::Error::other("Shared Host is not available for GUI attachment")
            })?;
            if let Some(attached) = previous {
                if attached.identity == connection.identity {
                    return Ok::<_, io::Error>(attached);
                }
            }
            // Match gui-attach even if a short-lived CLI started the replacement.
            let address = &connection.identity.address;
            let token = connection.shell_token();
            let lease = HostClientLease::connect(address, token, true)?;
            Ok(AttachedHost {
                endpoint: Endpoint::new(address.clone(), token),
                identity: connection.identity,
                _lease: lease,
            })
        })
        .await
        .map_err(io::Error::other)??;
        let endpoint = attached.endpoint.clone();
        *current = Some(attached);
        Ok(endpoint)
    }
}

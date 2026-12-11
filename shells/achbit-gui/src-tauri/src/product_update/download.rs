//! Retry only interrupted transfers. Tauri still verifies every completed payload.
use std::time::Duration;
use tauri_plugin_updater::{Error, Result, Update, UpdaterBuilder};

// The pinned updater does not propagate UpdaterBuilder::timeout to Update.
// configure_client applies this per-read limit to downloads without imposing
// the short manifest's overall deadline on an actively streaming asset.
pub(super) const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(4)];

pub(super) fn with_idle_timeout(builder: UpdaterBuilder, timeout: Duration) -> UpdaterBuilder {
    builder.configure_client(move |client| client.read_timeout(timeout))
}

pub(super) enum Progress {
    Started,
    Chunk { length: usize, total: Option<u64> },
}

pub(super) async fn fetch(
    update: &Update,
    may_retry: impl Fn() -> bool,
    progress: impl FnMut(Progress),
) -> Result<Vec<u8>> {
    fetch_with_delays(update, may_retry, progress, RETRY_DELAYS).await
}

async fn fetch_with_delays(
    update: &Update,
    may_retry: impl Fn() -> bool,
    mut progress: impl FnMut(Progress),
    delays: impl IntoIterator<Item = Duration>,
) -> Result<Vec<u8>> {
    let mut delays = delays.into_iter();
    loop {
        progress(Progress::Started);
        let error = match update
            .download(
                |length, total| progress(Progress::Chunk { length, total }),
                || {},
            )
            .await
        {
            Err(error) if interrupted(&error) => error,
            result => return result,
        };
        let Some(delay) = delays.next() else {
            return Err(error);
        };
        if !may_retry() {
            return Err(error);
        }
        tokio::time::sleep(delay).await;
        if !may_retry() {
            return Err(error);
        }
        eprintln!(
            "[product-update] retrying download after {delay:?}: {}",
            super::update_error("Download update", error)
        );
    }
}

fn interrupted(error: &Error) -> bool {
    // A truncated Content-Length is exposed by reqwest as a body/decode error,
    // not necessarily as an std::io::Error. Signature errors never reach here.
    matches!(error, Error::Reqwest(request) if request.is_body() || request.is_decode())
        || super::feed::interrupted(error)
}

#[cfg(test)]
mod tests;

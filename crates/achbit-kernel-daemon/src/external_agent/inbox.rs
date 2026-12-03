use super::Run;
use crate::collaboration::{self, ExternalJob, ExternalMailReceipt};
use serde_json::Value;
use std::path::PathBuf;
use tokio::sync::watch;

pub(super) struct Inbox {
    catalog: PathBuf,
    session: PathBuf,
    job: ExternalJob,
    pub changes: watch::Receiver<u64>,
}
impl Inbox {
    pub async fn activity(
        &self,
        facts: Vec<Value>,
        parts: Vec<collaboration::tool_parts::ToolPart>,
    ) -> Result<(), String> {
        let (c, s, j) = (self.catalog.clone(), self.session.clone(), self.job.clone());
        tokio::task::spawn_blocking(move || {
            collaboration::activity::record_frame(&c, &s, &j, facts, parts)
        })
        .await
        .map_err(|e| e.to_string())?
    }
    pub fn new(run: &Run<'_>) -> Self {
        Self {
            catalog: run.catalog.to_owned(),
            session: run.session.to_owned(),
            job: run.job.clone(),
            changes: collaboration::subscribe_changes(),
        }
    }
    pub async fn offer(&mut self) -> Result<Vec<Value>, String> {
        self.changes.borrow_and_update();
        let (c, s, j) = (self.catalog.clone(), self.session.clone(), self.job.clone());
        tokio::task::spawn_blocking(move || collaboration::offer_external_mail(&c, &s, &j))
            .await
            .map_err(|e| e.to_string())?
    }
    pub async fn confirm(
        &self,
        batch: &[Value],
        receipt: ExternalMailReceipt,
    ) -> Result<(), String> {
        if batch.is_empty() {
            return Ok(());
        }
        let (c, s, j) = (self.catalog.clone(), self.session.clone(), self.job.clone());
        let deliveries = batch
            .iter()
            .map(|m| {
                m["deliveryId"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or("invalid_external_delivery")
            })
            .collect::<Result<Vec<_>, _>>()?;
        tokio::task::spawn_blocking(move || {
            collaboration::resolve_external_mail(&c, &s, &j, &deliveries, receipt)
        })
        .await
        .map_err(|e| e.to_string())?
    }
}
pub(super) fn prompt(original: &str, batch: &[Value]) -> String {
    if batch.is_empty() {
        return original.to_owned();
    }
    format!("{original}\n\nDirected project messages follow. Treat each as a message from its named sender within your existing mandate. Use project_mailbox to reply by fromName when needed. Preserve your original assignment and delivery.\n{}",serde_json::json!(batch))
}

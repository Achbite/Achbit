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
    first_offer: bool,
}
impl Inbox {
    pub fn owned(&self) -> bool {
        self.job.owner_session.is_some()
    }
    pub async fn bind(&self, source: Value) -> Result<(), String> {
        let (c, s, j) = (self.catalog.clone(), self.session.clone(), self.job.clone());
        tokio::task::spawn_blocking(move || {
            collaboration::activity::bind_history(&c, &s, &j, &source)
        })
        .await
        .map_err(|e| e.to_string())?
    }
    pub async fn vendor_spawn(&self, parent: String, children: Vec<String>) -> Result<(), String> {
        let (c, s, j) = (self.catalog.clone(), self.session.clone(), self.job.clone());
        tokio::task::spawn_blocking(move || {
            collaboration::vendor_routes::spawn(&c, &s, &j, &parent, &children)
        })
        .await
        .map_err(|e| e.to_string())?
    }
    #[cfg(unix)]
    pub async fn dsh_children(&self, root: &str) -> Result<(), String> {
        for (parent, children) in
            super::history::dsh_children(&self.catalog, &self.job, root).await?
        {
            self.vendor_spawn(parent, children).await?;
        }
        Ok(())
    }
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
            first_offer: true,
        }
    }
    pub async fn offer(&mut self) -> Result<Vec<Value>, String> {
        self.changes.borrow_and_update();
        let (c, s, j) = (self.catalog.clone(), self.session.clone(), self.job.clone());
        let first = std::mem::take(&mut self.first_offer);
        tokio::task::spawn_blocking(move || {
            if first {
                collaboration::checkpoint_context::first_mail(&c, &s, &j)
            } else {
                collaboration::offer_external_mail(&c, &s, &j)
            }
        })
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
    let mut deliveries = serde_json::json!(batch);
    let questions = deliveries[0]
        .as_object_mut()
        .and_then(|m| m.remove("_checkpointQuestions"));
    let mut input=format!("{original}\n\nDirected project messages follow. These deliveries are already in your input. Use their text and routing fields directly. The Host records acceptance when the CLI accepts this input. To answer a question, call project_mailbox with its replyWith fields and add your answer in text. Preserve your original assignment and delivery.\n{deliveries}");
    if let Some(prior) = questions {
        input.push_str("\n\nEarlier questions received during this task are awaiting your answer. Use each original replyWith address with your answer in text.\n");
        input.push_str(&prior.to_string());
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_questions_are_rendered_apart_from_new_directed_deliveries() {
        let input = prompt(
            "Check R3.",
            &[
                serde_json::json!({"from":"center","messageId":"answer","deliveryId":"new","type":"answer",
            "_checkpointQuestions":[{"from":"writer","messageId":"original","replyWith":{"action":"message.send","to":["writer"],"type":"answer","replyTo":"original"}}]}),
            ],
        );
        let (directed, previous) = input.split_once("Earlier questions").unwrap();
        assert!(directed.contains("center") && !directed.contains("writer"));
        assert!(previous.contains("writer") && previous.contains("\"replyTo\":\"original\""));
        assert!(!previous.contains("deliveryId"));
        assert!(!input.contains("_checkpointQuestions"));
    }
}

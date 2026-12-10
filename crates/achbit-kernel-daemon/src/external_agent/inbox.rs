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
    pub fn is_mail_task(&self) -> bool {
        self.job.inbox_wake
    }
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
    pub async fn followup_turn(
        &self,
        session: &str,
        previous: &str,
        next: &str,
    ) -> Result<(), String> {
        let (c, s, j) = (self.catalog.clone(), self.session.clone(), self.job.clone());
        let (session, previous, next) = (session.to_owned(), previous.to_owned(), next.to_owned());
        tokio::task::spawn_blocking(move || {
            collaboration::activity::followup_turn(&c, &s, &j, &session, &previous, &next)
        })
        .await
        .map_err(|e| e.to_string())?
    }
    pub async fn open_input(
        &self,
        session: String,
        turn: String,
        id: Value,
        questions: Vec<Value>,
    ) -> Result<Vec<String>, String> {
        let (c, s, j) = (self.catalog.clone(), self.session.clone(), self.job.clone());
        tokio::task::spawn_blocking(move || {
            collaboration::vendor_inputs::open(&c, &s, &j, &session, &turn, &id, &questions)
        })
        .await
        .map_err(|e| e.to_string())?
    }
    pub async fn answers(&self, ids: Vec<String>) -> Result<Option<Vec<String>>, String> {
        let (c, p, a) = (
            self.catalog.clone(),
            self.job.project_id.clone(),
            self.job.attempt_id.clone(),
        );
        tokio::task::spawn_blocking(move || collaboration::vendor_inputs::answers(&c, &p, &a, &ids))
            .await
            .map_err(|e| e.to_string())?
    }
    pub async fn finish_input(&self, ids: Vec<String>, returned: bool) -> Result<(), String> {
        let (c, s, j) = (self.catalog.clone(), self.session.clone(), self.job.clone());
        tokio::task::spawn_blocking(move || {
            collaboration::vendor_inputs::finish(&c, &s, &j, &ids, returned)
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
use crate::collaboration::model_message;

pub(super) fn prompt(original: &str, batch: &[Value]) -> String {
    if batch.is_empty() {
        return original.to_owned();
    }
    let messages: Vec<_> = batch.iter().map(model_message).collect();
    let mut input = format!("{original}\n\n{}", Value::Array(messages));
    if let Some(previous) = batch[0]["_checkpointQuestions"].as_array() {
        let questions = previous.iter().map(model_message).collect();
        input.push_str(&format!(
            "\n\nEarlier questions awaiting your answer:\n{}",
            Value::Array(questions)
        ));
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
        assert!(!directed.contains("center") && !directed.contains("writer"));
        assert!(!previous.contains("writer") && previous.contains("\"replyTo\":\"original\""));
        assert!(!previous.contains("deliveryId"));
        assert!(!input.contains("_checkpointQuestions"));
    }
}

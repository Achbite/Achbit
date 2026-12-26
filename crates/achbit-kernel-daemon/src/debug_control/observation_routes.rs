//! The Debug controller selects both endpoints. Neither a Session command nor
//! a model-facing tool can create a binding or inject a delivery.
use super::{id, observation_source::ObservationSource, service_error, task_scope, text, Control};
use crate::collaboration::observation_bus::{
    Admission, Bus, Inbox, Journal, Observation, Route, Source,
};
use crate::session_events::SessionNotification;
use crate::AppState;
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tokio::sync::{broadcast, oneshot, watch};

#[derive(Default, Clone)]
pub(super) struct Bindings(Arc<Mutex<Live>>);
#[derive(Default)]
struct Live {
    closed: bool,
    routes: HashMap<String, (String, watch::Sender<bool>)>,
}

impl Bindings {
    pub(super) async fn revoke_all(&self) {
        let routes = {
            let mut live = self.0.lock();
            live.closed = true;
            std::mem::take(&mut live.routes)
        };
        for (_, cancel) in routes.values() {
            cancel.send_replace(true);
        }
        for (_, cancel) in routes.values() {
            cancel.closed().await;
        }
    }

    async fn revoke(&self, target: &str, id: &str) -> bool {
        let cancel = self
            .0
            .lock()
            .routes
            .get(id)
            .filter(|(owner, _)| owner == target)
            .cloned();
        let Some((_, cancel)) = cancel else {
            return false;
        };
        cancel.send_replace(true);
        cancel.closed().await;
        true
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Bind {
    source_root: PathBuf,
    source_instance_id: String,
    source_control_id: String,
    source_session_id: String,
    source_run_id: Option<String>,
    input_budget_tokens: Option<u64>,
}

pub(super) async fn dispatch(
    state: AppState,
    selected: &Control,
    method: &str,
    mut params: Value,
) -> Result<Value, String> {
    let target = text(&params, "sessionId")?.to_owned();
    if let Err(reason) = task_scope(&state, &target, &selected.workspace) {
        // A controller can release its own connection after a workspace edit.
        // It can no longer read Session or subscription metadata.
        if method == "observe.unbind" {
            let binding = text(&params, "bindingId")?;
            if selected.bindings.revoke(&target, binding).await {
                return Ok(json!({"bindingId":binding,"released":true}));
            }
        }
        return Err(reason);
    }
    let journal = Journal {
        path: state
            .gui
            .lock()
            .map_err(|_| "gui_state_lock_failed")?
            .paths
            .catalog_store_path
            .clone(),
        receiver: crate::host_process_identity().instance_id.clone(),
    };
    if method != "observe.bind" {
        let binding = text(&params, "bindingId")?.to_string();
        let status = journal.status(target.clone(), binding.clone()).await?;
        if method == "observe.binding" || status["status"] != "active" {
            return Ok(status);
        }
        selected.bindings.revoke(&target, &binding).await;
        return journal.status(target, binding).await;
    }
    for key in ["sourceInstanceId", "sourceControlId", "sourceSessionId"] {
        text(&params, key)?;
    }
    if params.get("sourceRunId").is_some() {
        text(&params, "sourceRunId")?;
    }
    if params.get("inputBudgetTokens").is_some() && params["inputBudgetTokens"].as_u64().is_none() {
        return Err("observation_budget_invalid".into());
    }
    let fields = params
        .as_object_mut()
        .ok_or("debug_params_must_be_object")?;
    for key in ["controlId", "workspace", "sessionId"] {
        fields.remove(key);
    }
    let input: Bind = serde_json::from_value(params).map_err(|_| "observation_binding_invalid")?;
    if input.source_instance_id == journal.receiver {
        return Err("observation_self_binding".into());
    }
    let inbox = SessionInbox {
        state,
        workspace: selected.workspace.clone(),
    };
    let budget = inbox
        .budget(&target, input.input_budget_tokens.unwrap_or(4096))
        .await?;
    // The upstream estimator accounts for items only. Leave room for origin,
    // delivery ID and JSON escaping in the target's actual model message.
    let source = ObservationSource::open(
        &input.source_root,
        &input.source_instance_id,
        &input.source_control_id,
        &input.source_session_id,
        input.source_run_id.as_deref(),
        (budget / 3).max(256),
    )
    .await?;
    task_scope(&inbox.state, &target, &selected.workspace)?;
    let route = Route {
        target,
        binding: id("observation")?,
        instance: input.source_instance_id,
        session: input.source_session_id,
        run: input.source_run_id,
        subscription: source.subscription_id().to_owned(),
        budget,
    };
    selected.bindings.open(journal, route, source, inbox).await
}

impl Bindings {
    async fn open(
        &self,
        journal: Journal,
        route: Route,
        source: impl Source + Send + 'static,
        inbox: impl Inbox + Send + Sync + 'static,
    ) -> Result<Value, String> {
        let binding = route.binding.clone();
        let (stop, revoke) = watch::channel(false);
        {
            let mut live = self.0.lock();
            if live.closed {
                return Err("observation_controller_closed".into());
            }
            live.routes
                .insert(binding.clone(), (route.target.clone(), stop.clone()));
        }
        // Dropping the request cannot cancel a blocking catalog write. Own it
        // in the registered worker and wait for the caller to take the receipt
        // before allowing any delivery.
        let bindings = self.clone();
        let (ready, receipt) = oneshot::channel();
        let (activate, started) = oneshot::channel();
        tokio::spawn(async move {
            match journal.bind(route.clone()).await {
                Err(reason) => {
                    let _ = ready.send(Err(reason));
                }
                Ok(()) => {
                    let status = journal.status(route.target.clone(), binding.clone()).await;
                    if ready.send(status).is_err() || started.await.is_err() {
                        stop.send_replace(true);
                    }
                    drop(stop);
                    let bus = Bus { route, journal };
                    if let Err(reason) = bus.forward(source, inbox, revoke).await {
                        eprintln!("Observation binding {binding} settlement failed: {reason}");
                    }
                }
            }
            bindings.0.lock().routes.remove(&binding);
        });
        let status = receipt.await.map_err(|_| "observation_worker_stopped")??;
        activate
            .send(())
            .map_err(|_| "observation_worker_stopped")?;
        Ok(status)
    }
}

struct SessionInbox {
    state: AppState,
    workspace: String,
}
impl SessionInbox {
    async fn request(&self, operation: &'static str, data: Value) -> Result<Value, String> {
        let service = self.state.session_service.clone();
        tokio::task::spawn_blocking(move || service.request(operation, data))
            .await
            .map_err(|_| "observation_session_transport_failed")?
            .map_err(service_error)
    }
    async fn budget(&self, target: &str, limit: u64) -> Result<u64, String> {
        let value = self
            .request(
                "debug.observationBudget",
                json!({"sessionId":target,"inputBudgetTokens":limit}),
            )
            .await?;
        value["inputBudgetTokens"]
            .as_u64()
            .filter(|n| (512..=32768).contains(n) && *n <= limit)
            .ok_or_else(|| "observation_budget_invalid".into())
    }
}

impl Inbox for SessionInbox {
    async fn deliver(&self, route: &Route, sequence: i64, body: &str) -> Result<Admission, String> {
        let delivery = format!("{}:{sequence}", route.binding);
        let params = json!({"sessionId":route.target,"sourceId":route.binding,"deliveryId":delivery,
            "text":body,"budgetTokens":route.budget});
        // Subscribe before admission to avoid losing a change between a busy
        // reply and waiting. Backpressure stays on this bounded source stream.
        let mut events = self
            .state
            .session_service
            .subscribe_events()
            .map_err(service_error)?;
        task_scope(&self.state, &route.target, &self.workspace)?;
        let reply = self
            .request("debug.receiveObservation", params)
            .await
            .map_err(|_| "observation_admission_unconfirmed")?;
        if reply["deliveryId"] != delivery {
            return Err("observation_receipt_mismatch".into());
        }
        match reply["status"].as_str() {
            Some("accepted" | "replayed") => {
                Ok(Admission::Accepted(text(&reply, "runId")?.to_string()))
            }
            Some("busy") => {
                let target = route.target.clone();
                Ok(Admission::Busy(Box::pin(async move {
                    loop {
                        match events.recv().await {
                            Ok(
                                SessionNotification::Change { session_id }
                                | SessionNotification::Settled { session_id, .. },
                            ) if session_id == target => return Ok(()),
                            Err(broadcast::error::RecvError::Lagged(_)) => return Ok(()),
                            Err(broadcast::error::RecvError::Closed)
                            | Ok(SessionNotification::Error { .. }) => {
                                return Err("observation_receiver_unavailable".into())
                            }
                            _ => continue,
                        }
                    }
                })))
            }
            _ => Err("observation_rejected".into()),
        }
    }
}

impl Source for ObservationSource {
    async fn receive(&mut self, route: &Route) -> Result<Observation, String> {
        let frame = self.next().await?.ok_or("observation_disconnected")?;
        decode_frame(route, &frame)
    }
}

fn decode_frame(route: &Route, frame: &Value) -> Result<Observation, String> {
    if frame["subscriptionId"] != route.subscription {
        return Err("observation_subscription_changed".into());
    }
    match frame["type"].as_str() {
        Some("observation.wait_timeout" | "observation.heartbeat") => {
            return Ok(Observation::KeepAlive)
        }
        Some("observation.closed") => return Err("observation_source_closed".into()),
        Some("debug.observation") => {}
        _ => return Err("observation_type_invalid".into()),
    }
    let sequence = frame["sequence"]
        .as_i64()
        .filter(|&n| n > 0 && n <= 9_007_199_254_740_991)
        .ok_or("observation_sequence_invalid")?;
    if frame["protocolVersion"] != "achbit.local-agent"
        || frame["sessionId"] != route.session
        || frame["observationId"] != format!("{}:{sequence}", route.subscription)
    {
        return Err("observation_source_mismatch".into());
    }
    if frame["coverage"] != "complete"
        || !matches!(frame["status"].as_str(), Some("active" | "settled"))
    {
        return Err("observation_source_incomplete".into());
    }
    if frame["runId"] != json!(route.run) {
        return Err("observation_run_mismatch".into());
    }
    let items = frame["items"]
        .as_array()
        .ok_or("observation_items_invalid")?;
    let results: Vec<_> = items.iter().filter_map(public_result).collect();
    if let Some(run) = &route.run {
        if results
            .iter()
            .any(|item| !item["runId"].is_null() && item["runId"] != *run)
        {
            return Err("observation_run_mismatch".into());
        }
    }
    Ok(Observation::Batch {
        sequence,
        terminal: frame["status"] == "settled",
        results,
    })
}

// Never forward a raw journal payload. In particular, run snapshots, user
// commands, reasoning, approvals and tool inputs are not observation results.
fn public_result(item: &Value) -> Option<Value> {
    let fields: &[&str] = match item["kind"].as_str()? {
        "text" if !item["text"].as_str()?.is_empty() => &[
            "kind",
            "runId",
            "eventId",
            "eventSequence",
            "providerRequestId",
            "providerAttemptId",
            "outputItemId",
            "phase",
            "range",
            "text",
        ],
        "toolOutput" if !item["bytes"].as_array()?.is_empty() => &[
            "kind",
            "runId",
            "callId",
            "attemptId",
            "stream",
            "range",
            "missingRange",
            "bytes",
        ],
        _ => return None,
    };
    let mut result = json!({});
    for key in fields {
        if let Some(value) = item.get(*key) {
            result[*key] = value.clone();
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Route, Value) {
        let route = Route {
            binding: "route".into(),
            target: "target".into(),
            instance: "source".into(),
            session: "session".into(),
            subscription: "sub".into(),
            run: Some("run".into()),
            budget: 1024,
        };
        let frame = json!({"protocolVersion":"achbit.local-agent","type":"debug.observation",
            "subscriptionId":"sub","observationId":"sub:1","sequence":1,"sessionId":"session","runId":"run",
            "coverage":"complete","status":"active","items":[]});
        (route, frame)
    }

    struct Silent;
    impl Source for Silent {
        async fn receive(&mut self, _: &Route) -> Result<Observation, String> {
            panic!("cancelled subscription started")
        }
    }
    impl Inbox for Silent {
        async fn deliver(&self, _: &Route, _: i64, _: &str) -> Result<Admission, String> {
            panic!("cancelled subscription delivered")
        }
    }

    #[test]
    fn cancelled_binding_cannot_keep_the_route_reserved() {
        use crate::conversation_catalog::{catalog_connection, ConversationCatalog};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.sqlite3");
        ConversationCatalog::load(&path).unwrap();
        catalog_connection(&path).unwrap().execute(
            "INSERT INTO session_catalog(session_id,title,workspace_bindings_json,created_at,updated_at)
             VALUES('target','Test','[]','0','0')", []).unwrap();
        let journal = Journal {
            path,
            receiver: "receiver".into(),
        };
        let (mut route, _) = sample();
        let bindings = Bindings::default();
        tokio::runtime::Builder::new_current_thread().max_blocking_threads(1).enable_all().build().unwrap().block_on(async {
            // Hold the catalog worker until the caller has dropped the request.
            let (release, hold) = std::sync::mpsc::channel();
            let worker = tokio::task::spawn_blocking(move || hold.recv().unwrap());
            tokio::select! {
                biased;
                _ = bindings.open(journal.clone(), route.clone(), Silent, Silent) => panic!("catalog worker should be occupied"),
                _ = tokio::task::yield_now() => {}
            }
            release.send(()).unwrap();
            worker.await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while !bindings.0.lock().routes.is_empty() {
                    tokio::task::yield_now().await;
                }
            }).await.unwrap();
            let status = journal.status(route.target.clone(), route.binding.clone()).await.unwrap();
            assert_eq!(status["status"], "revoked");
            assert_eq!(status["deliveries"], 0);
            route.binding = "next".into();
            journal.bind(route).await.unwrap();
        });
    }

    #[test]
    fn checks_the_source_before_delivery() {
        let (route, frame) = sample();
        for (key, value) in [
            ("sessionId", json!("other")),
            ("subscriptionId", json!("other")),
            ("runId", json!("other")),
            ("sequence", json!(0)),
            ("sequence", json!(9007199254740992_i64)),
            ("observationId", json!("sub:2")),
            ("status", json!("failed")),
            ("coverage", json!("partial")),
            (
                "items",
                json!([{"kind":"text","text":"hello","runId":"other"}]),
            ),
        ] {
            let mut bad = frame.clone();
            bad[key] = value;
            assert!(decode_frame(&route, &bad).is_err(), "{key}");
        }
        for kind in ["observation.wait_timeout", "observation.heartbeat"] {
            let quiet = json!({"subscriptionId":"sub","type":kind,"state":{"text":"ignored"}});
            assert!(matches!(
                decode_frame(&route, &quiet),
                Ok(Observation::KeepAlive)
            ));
        }
    }

    #[test]
    fn forwards_only_public_content_and_preserves_fragment_identity() {
        let (route, mut frame) = sample();
        frame["items"] = json!([
            {"kind":"event","eventType":"message.committed","payload":{"role":"user","content":"private"}},
            {"kind":"event","eventType":"approval.requested","payload":{"content":"private"}},
            {"kind":"eventReference","eventType":"tool.completed","eventSequence":2},
            {"kind":"text","text":""},
            {"kind":"toolOutput","bytes":[]},
            {"kind":"text","runId":"run","range":{"start":1,"end":2},"text":"a","reasoning":"private"},
            {"kind":"toolOutput","bytes":[66],"callId":"call","input":"private"},
            {"kind":"event","eventType":"message.committed","payload":{"role":"assistant","content":"c","extra":"private"}}
        ]);
        let Observation::Batch { results, .. } = decode_frame(&route, &frame).unwrap() else {
            panic!()
        };
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["range"]["start"], 1);
        assert_eq!(results[1]["bytes"], json!([66]));
        assert!(!json!(results).to_string().contains("private"));
    }
}

//! Debug-only Host adapter. Execution facts remain in Kernel / Session / GUI.
mod metrics;

use crate::session_service::{request_service, PendingDebugSubscription};
use crate::ReadyState;
use crate::{ApiResponse, AppState};
use axum::{
    extract::Path,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

#[derive(Clone)]
struct Control {
    id: String,
    workspace: String,
    subscriptions: Subscriptions,
    // A crashed GUI may leave a stale native registration. Keep only one
    // spare receive allocation for the lifetime of this control session.
    metrics: crate::browser_tools::MetricBuffer,
}
#[derive(Clone)]
struct Subscription {
    session_id: String,
    receiver: Arc<tokio::sync::Mutex<crate::session_service::DebugObservationReceiver>>,
}
static CONTROL: LazyLock<Mutex<Option<Control>>> = LazyLock::new(|| Mutex::new(None));
// Taking the table closes admission for every in-flight clone of that
// control. A later attach always owns a new table.
type Subscriptions = Arc<Mutex<Option<HashMap<String, Subscription>>>>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Command {
    method: String,
    #[serde(default)]
    params: Value,
}

fn id(prefix: &str) -> Result<String, String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(format!(
        "{prefix}-{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ))
}
fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("debug_parameter_required: {key}"))
}
fn control(params: &Value) -> Result<Control, String> {
    let requested = text(params, "controlId")?;
    let selected = CONTROL
        .lock()
        .map_err(|_| "debug_control_lock_failed")?
        .as_ref()
        .filter(|entry| entry.id == requested)
        .cloned()
        .ok_or("debug_control_not_attached")?;
    if selected
        .subscriptions
        .lock()
        .map_err(|_| "debug_observation_lock_failed")?
        .is_none()
    {
        return Err("debug_control_not_attached".into());
    }
    Ok(selected)
}
fn data(reply: Json<ApiResponse>) -> Result<Value, String> {
    if reply.0.ok {
        reply
            .0
            .data
            .ok_or_else(|| "debug_response_data_missing".into())
    } else {
        Err(format!(
            "{}: {}",
            reply.0.error.unwrap_or_default(),
            reply.0.message.unwrap_or_default()
        ))
    }
}
fn service_error(error: crate::SessionServiceError) -> String {
    format!("{}: {}", error.code, error.message)
}
fn task_scope(state: &AppState, session_id: &str, workspace: &str) -> Result<(), String> {
    let gui = state.gui.lock().map_err(|_| "gui_state_lock_failed")?;
    let catalog = &gui.conversation_catalog;
    let session = catalog
        .session(session_id)
        .ok_or("debug_session_not_found")?;
    if session.workspace_bindings.is_empty() {
        return Err("debug_session_workspace_required".into());
    }
    let mut matches_root = false;
    for binding in &session.workspace_bindings {
        let bound = catalog
            .workspace(&binding.workspace_id)
            .ok_or("debug_session_workspace_missing")?;
        if bound.canonical_root == workspace {
            matches_root = true;
        } else if bound.owner_session_id.as_deref() != Some(session_id) {
            return Err("debug_session_workspace_scope_mismatch".into());
        }
    }
    if !matches_root {
        return Err("debug_session_workspace_scope_mismatch".into());
    }
    Ok(())
}

fn success(value: Value) -> Response {
    ApiResponse::ok(value).into_response()
}

fn gui_binding(params: &Value) -> Result<Value, String> {
    let hosts = crate::browser_tools::debug_hosts()?;
    let host = match params["guiHostId"].as_str() {
        Some(id) if hosts.iter().any(|host| host == id) => id.to_string(),
        Some(_) => return Err("debug_gui_host_unknown".into()),
        None if hosts.len() == 1 => hosts[0].clone(),
        None if hosts.is_empty() => return Err("debug_gui_not_connected".into()),
        None => return Err("debug_gui_host_required".into()),
    };
    Ok(json!({"hostInstanceId":host,"windowLabel":"main"}))
}

async fn gui_command(action: &str, mut params: Value) -> Result<Response, String> {
    let binding = gui_binding(&params)?;
    params["action"] = json!(action);
    tokio::task::spawn_blocking(move || {
        crate::browser_tools::call(&binding, &params)
            .map(success)
            .map_err(String::from)
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) async fn command(
    ReadyState(state): ReadyState,
    Json(command): Json<Command>,
) -> Response {
    dispatch(state, &command.method, command.params)
        .await
        .unwrap_or_else(|error| ApiResponse::error("debug_command_failed", error).into_response())
}

async fn dispatch(state: AppState, method: &str, mut params: Value) -> Result<Response, String> {
    if !params.is_object() && !params.is_null() {
        return Err("debug_params_must_be_object".into());
    }
    if params.is_null() {
        params = json!({});
    }
    if method == "inspect" || method == "instances" {
        let dirs = state
            .gui
            .lock()
            .map_err(|_| "gui_state_lock_failed")?
            .paths
            .directories
            .clone();
        let attached = CONTROL
            .lock()
            .map_err(|_| "debug_control_lock_failed")?
            .as_ref()
            .map(|c| json!({"controlId":c.id,"workspace":c.workspace}));
        return Ok(success(
            json!({"schemaVersion":"achbit.debug.v1", "buildKind":"debug", "identity":crate::host_process_identity(),
            "directories":dirs,"control":attached,"guiHosts":crate::browser_tools::debug_hosts()?,
            "capabilities":["tools", "operations", "surfaces", "tasks", "observations", "metrics"]}),
        ));
    }
    if method == "attach" {
        if text(&params, "instanceId")? != crate::host_process_identity().instance_id {
            return Err("debug_instance_mismatch".into());
        }
        let path = PathBuf::from(text(&params, "workspace")?)
            .canonicalize()
            .map_err(|e| format!("debug_workspace_invalid: {e}"))?;
        if !path.is_dir() {
            return Err("debug_workspace_not_directory".into());
        }
        let mut attached = CONTROL.lock().map_err(|_| "debug_control_lock_failed")?;
        if attached.is_some() {
            return Err("debug_instance_already_controlled".into());
        }
        let next = Control {
            id: id("control")?,
            workspace: path.to_string_lossy().into_owned(),
            metrics: Default::default(),
            subscriptions: Arc::new(Mutex::new(Some(HashMap::new()))),
        };
        let reply = json!({"controlId":next.id,"workspace":next.workspace,"instanceId":crate::host_process_identity().instance_id});
        *attached = Some(next);
        return Ok(success(reply));
    }
    if method == "gui.stop" {
        if params["expectedIdentity"] != json!(crate::host_process_identity()) {
            return Err("debug_instance_mismatch".into());
        }
        return gui_command("debug:shutdown", params).await;
    }
    let selected = control(&params)?;
    if method == "detach" {
        crate::debug_tools::dispatch(&state, "control.release", params.clone()).await?;
        detach_subscriptions(state.session_service, selected.clone()).await?;
        return Ok(success(json!({"detached":true,"controlId":selected.id})));
    }
    if let Some(workspace) = params.get("workspace") {
        if workspace.as_str() != Some(&selected.workspace) {
            return Err("debug_workspace_scope_mismatch".into());
        }
    }
    params["workspace"] = json!(selected.workspace);
    match method {
        "surfaces.list" => gui_command("debug:surfaces", params).await,
        "surfaces.inspect" => gui_command("debug:inspect", params).await,
        "surfaces.actions" => gui_command("debug:actions", params).await,
        "gui.ready" => gui_command("debug:ready", params).await,
        "action" => gui_command("debug:action", params).await,
        "metrics.query" | "metrics.export" => {
            metrics::dispatch(state, method, params, selected).await
        }
        _ => dispatch_controlled(state, method, params, selected)
            .await
            .map(success),
    }
}

async fn dispatch_controlled(
    state: AppState,
    method: &str,
    params: Value,
    selected: Control,
) -> Result<Value, String> {
    if method == "result.read" && params["sessionId"].is_string() {
        task_scope(&state, text(&params, "sessionId")?, &selected.workspace)?;
        return request_service(state.session_service, "debug.resultRead", params)
            .await
            .map_err(service_error);
    }
    if method.starts_with("tools.")
        || method == "git.fetch"
        || method.starts_with("operation.")
        || method.starts_with("components.")
        || method == "result.read"
    {
        return crate::debug_tools::dispatch(&state, method, params).await;
    }
    if method == "observe.subscribe" {
        let session = text(&params, "sessionId")?.to_string();
        task_scope(&state, &session, &selected.workspace)?;
        let run = params["runId"].as_str().map(str::to_owned);
        let budget = params["inputBudgetTokens"].as_u64();
        let pending = state
            .session_service
            .debug_subscribe(&session, run.as_deref(), budget)
            .await
            .map_err(service_error)?;
        let subscription_id = publish_subscription(&selected, session, pending)?;
        return Ok(json!({"subscriptionId":subscription_id,"delivery":"future-events"}));
    }
    if method == "task.submit" {
        let message = text(&params, "text")?.to_string();
        let session_id = match params["sessionId"].as_str() {
            Some(value) => {
                task_scope(&state, value, &selected.workspace)?;
                value.to_string()
            }
            None => {
                let request = serde_json::from_value(json!({"workspacePaths":[selected.workspace],"profileId":params["profileId"],"recipe":params["recipe"],"subagentSettings":params["subagentSettings"]})).map_err(|e| e.to_string())?;
                let projection = data(
                    crate::conversation_api::conversation_session_create(
                        ReadyState(state.clone()),
                        Json(request),
                    )
                    .await,
                )?;
                text(&projection, "sessionId")?.to_string()
            }
        };
        let budget = params["inputBudgetTokens"].as_u64();
        let pending = state
            .session_service
            .debug_subscribe(&session_id, None, budget)
            .await
            .map_err(service_error)?;
        let mut command = json!({"schemaVersion":"achbit.command.v3","type":"message.submit","commandId":id("debug-input")?,"sessionId":session_id,"text":message});
        for field in ["profileId", "pluginSelections", "guidanceReferences"] {
            if let Some(value) = params.get(field) {
                command[field] = value.clone();
            }
        }
        let submitted = data(
            crate::conversation_api::conversation_command_submit(
                ReadyState(state.clone()),
                Path(session_id.clone()),
                Json(command),
            )
            .await,
        );
        match submitted {
            Ok(reply) if reply["status"] != "rejected" => {
                let subscription_id = publish_subscription(&selected, session_id.clone(), pending)?;
                return Ok(
                    json!({"sessionId":session_id,"subscriptionId":subscription_id,"submission":reply}),
                );
            }
            Err(error) => return Err(error),
            Ok(reply) => return Err(format!("debug_task_rejected: {}", reply["error"])),
        }
    }
    if method == "task.message" || method == "task.cancel" || method == "task.respond" {
        let session = text(&params, "sessionId")?.to_string();
        task_scope(&state, &session, &selected.workspace)?;
        let mut command = if method == "task.respond" {
            params["command"].clone()
        } else if method == "task.message" {
            json!({"type":"message.submit","text":text(&params,"text")?})
        } else {
            json!({"type":"run.cancel","runId":text(&params,"runId")?})
        };
        if !command.is_object() {
            return Err("debug_command_must_be_object".into());
        }
        command["schemaVersion"] = json!("achbit.command.v3");
        command["commandId"] = json!(id("debug-input")?);
        command["sessionId"] = json!(session);
        return data(
            crate::conversation_api::conversation_command_submit(
                ReadyState(state),
                Path(session),
                Json(command),
            )
            .await,
        );
    }
    if method == "task.inspect" {
        let session = text(&params, "sessionId")?.to_string();
        task_scope(&state, &session, &selected.workspace)?;
        return data(
            crate::conversation_api::conversation_projection_get(
                ReadyState(state),
                Path(session),
                axum::http::HeaderMap::new(),
            )
            .await,
        );
    }
    if method == "observe.status" {
        let subscription = text(&params, "subscriptionId")?.to_string();
        return state
            .session_service
            .debug_observation_status(&subscription)
            .await
            .map_err(service_error);
    }
    Err(format!("debug_method_unknown: {method}"))
}

async fn detach_subscriptions(
    service: crate::SessionServiceProcess,
    selected: Control,
) -> Result<(), String> {
    let mut entries = selected
        .subscriptions
        .lock()
        .map_err(|_| "debug_observation_lock_failed")?
        .take()
        .ok_or("debug_control_not_attached")?;
    // Once claimed, finish cleanup even if the HTTP caller disconnects.
    tokio::spawn(async move {
        let mut failures = Vec::new();
        for id in entries.keys().cloned().collect::<Vec<_>>() {
            match service.debug_unsubscribe(&id).await {
                Ok(_) => {
                    entries.remove(&id);
                }
                Err(error) => failures.push(service_error(error)),
            }
        }
        if !failures.is_empty() {
            *selected
                .subscriptions
                .lock()
                .map_err(|_| "debug_observation_lock_failed")? = Some(entries);
            let message = failures.join("\n");
            eprintln!("debug_detach_failed: {message}");
            return Err(message);
        }
        let mut current = CONTROL.lock().map_err(|_| "debug_control_lock_failed")?;
        if current
            .as_ref()
            .is_some_and(|owner| Arc::ptr_eq(&owner.subscriptions, &selected.subscriptions))
        {
            *current = None;
        }
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

fn publish_subscription(
    selected: &Control,
    session_id: String,
    pending: PendingDebugSubscription,
) -> Result<String, String> {
    let mut table = selected
        .subscriptions
        .lock()
        .map_err(|_| "debug_observation_lock_failed")?;
    let entries = table.as_mut().ok_or("debug_control_not_attached")?;
    let (id, receiver) = pending.publish();
    entries.insert(
        id.clone(),
        Subscription {
            session_id,
            receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
        },
    );
    Ok(id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ObserveRequest {
    control_id: String,
    subscription_id: String,
    #[serde(default)]
    follow: bool,
    wait_ms: Option<u64>,
}
struct SubscriptionGuard {
    subscriptions: Subscriptions,
    service: crate::SessionServiceProcess,
    id: String,
    close: bool,
}
impl Drop for SubscriptionGuard {
    fn drop(&mut self) {
        if !self.close {
            return;
        }
        if let Ok(mut table) = self.subscriptions.lock() {
            if table
                .as_mut()
                .and_then(|entries| entries.remove(&self.id))
                .is_none()
            {
                return; // Detach already owns the subscription.
            }
        }
        let service = self.service.clone();
        let id = self.id.clone();
        tokio::spawn(async move {
            if let Err(error) = service.debug_unsubscribe(&id).await {
                eprintln!("debug_subscription_cleanup_failed: {error:?}");
            }
        });
    }
}
pub(crate) async fn observe(
    ReadyState(state): ReadyState,
    Json(request): Json<ObserveRequest>,
) -> Response {
    let result = (|| -> Result<(Subscriptions, Subscription), String> {
        let selected = control(&json!({"controlId":request.control_id}))?;
        let subscription = selected
            .subscriptions
            .lock()
            .map_err(|_| "debug_observation_lock_failed")?
            .as_ref()
            .and_then(|entries| entries.get(&request.subscription_id))
            .cloned()
            .ok_or("debug_subscription_not_available")?;
        Ok((selected.subscriptions, subscription))
    })();
    let (subscriptions, subscription) = match result {
        Ok(s) => s,
        Err(e) => return ApiResponse::error("debug_observe_failed", e).into_response(),
    };
    let mut receiver = match subscription.receiver.clone().try_lock_owned() {
        Ok(receiver) => receiver,
        Err(_) => {
            return ApiResponse::error(
                "debug_observe_busy",
                "This subscription already has a reader",
            )
            .into_response()
        }
    };
    let wait = Duration::from_millis(request.wait_ms.unwrap_or(180_000).clamp(1, 180_000));
    let guard = SubscriptionGuard {
        subscriptions,
        service: state.session_service.clone(),
        id: request.subscription_id.clone(),
        close: request.follow,
    };
    let stream = async_stream::stream! {
        let mut guard=guard;
        loop {
            let frame=match tokio::time::timeout(wait,receiver.recv()).await {
                Ok(Some(value))=>value,
                Ok(None)=> {
                    let service=state.session_service.clone(); let id=request.subscription_id.clone();
                    let status=match service.debug_observation_status(&id).await {
                        Ok(value)=>value,
                        Err(e)=>json!({"status":"failed","error":e.code,"message":e.message}),
                    };
                    guard.close=true;
                    yield Ok::<_,std::io::Error>(bytes::Bytes::from(format!("{}\n",json!({"type":"observation.closed","subscriptionId":request.subscription_id,"state":status}))));
                    break;
                },
                Err(_)=> {
                    let service=state.session_service.clone();let session=subscription.session_id.clone();
                    let snapshot=request_service(service,"snapshot",json!({"sessionId":session})).await;
                    let status=match snapshot {
                        Ok(value)=>json!({"run":value["run"],"revision":value["revision"]}),
                        Err(e)=>json!({"error":e.code,"message":e.message}),
                    };
                    json!({"type":"observation.wait_timeout","subscriptionId":request.subscription_id,"state":status,"modelInput":false})
                }
            };
            let terminal=matches!(frame["status"].as_str(),Some("settled"|"failed"));
            if terminal {guard.close=true;}
            yield Ok::<_,std::io::Error>(bytes::Bytes::from(format!("{frame}\n")));
            if terminal || !request.follow {break;}
        }
    };
    (
        [(axum::http::header::CONTENT_TYPE, "application/x-ndjson")],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}

#[cfg(test)]
mod subscription_tests {
    use super::*;
    use crate::session_service::tests::{held_reads_service, wait_for_requests};

    fn attach(id: &str) -> Control {
        let owner = Control {
            id: id.to_owned(),
            workspace: "/fixture".into(),
            metrics: Default::default(),
            subscriptions: Arc::new(Mutex::new(Some(HashMap::new()))),
        };
        let previous = CONTROL.lock().unwrap().replace(owner.clone());
        assert!(previous.is_none());
        owner
    }

    async fn pending(service: &crate::SessionServiceProcess) -> PendingDebugSubscription {
        let subscriber = service.clone();
        let registration = tokio::spawn(async move {
            subscriber
                .debug_subscribe("session:test", None, None)
                .await
                .unwrap()
        });
        wait_for_requests(service, 1).await;
        service.request("release", json!({})).unwrap();
        registration.await.unwrap()
    }

    #[tokio::test]
    async fn detach_fences_late_registration_preserves_failures_and_leaves_the_new_owner_alone() {
        let service = held_reads_service();
        let old = attach("old");
        publish_subscription(&old, "session:test".into(), pending(&service).await).unwrap();
        let late = pending(&service).await;
        service
            .request("closeMode", json!({"mode":"hold"}))
            .unwrap();
        let close = tokio::spawn(detach_subscriptions(service.clone(), old.clone()));
        wait_for_requests(&service, 1).await;
        let rejected = publish_subscription(&old, "session:test".into(), late);
        service.request("release", json!({})).unwrap();
        close.await.unwrap().unwrap();
        assert!(
            rejected.is_err(),
            "Subscription registered after detach took ownership"
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            while service.request("subscriptions", json!({})).unwrap()["count"] != 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("Late subscription must release its capture");
        let next = attach("next");
        publish_subscription(&next, "session:test".into(), pending(&service).await).unwrap();
        assert!(detach_subscriptions(service.clone(), old).await.is_err());
        assert!(control(&json!({"controlId":"next"})).is_ok());
        service
            .request("closeMode", json!({"mode":"fail"}))
            .unwrap();
        let failure = detach_subscriptions(service.clone(), next.clone())
            .await
            .unwrap_err();
        assert!(
            failure.contains("fixture_close_failed: original close error"),
            "{failure}"
        );
        assert!(control(&json!({"controlId":"next"})).is_ok());
        service
            .request("closeMode", json!({"mode":"hold"}))
            .unwrap();
        let retry = tokio::spawn(detach_subscriptions(service.clone(), next));
        wait_for_requests(&service, 1).await;
        retry.abort();
        assert!(retry.await.unwrap_err().is_cancelled());
        service.request("release", json!({})).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while CONTROL.lock().unwrap().is_some() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("Detach cleanup stopped when the HTTP caller left");
        assert_eq!(
            service.request("subscriptions", json!({})).unwrap()["count"],
            0
        );
        service.shutdown().unwrap();
    }
}

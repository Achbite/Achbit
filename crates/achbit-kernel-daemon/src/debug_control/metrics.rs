//! Choose a measurement source once, before contacting a GUI or reading stored data.
use super::{data, gui_binding, service_error, success, task_scope, text, Control};
use crate::{AppState, ReadyState};
use axum::{
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

#[derive(Debug, PartialEq)]
enum MetricSource {
    Tool,
    Gui,
    Provider,
    Session,
    Run,
    Usage,
}

fn metric_source(params: &Value) -> Result<MetricSource, String> {
    let Some(kind) = params.get("kind") else {
        return Ok(MetricSource::Tool);
    };
    match kind.as_str() {
        Some("tool") => Ok(MetricSource::Tool),
        Some("ui" | "component" | "event") => Ok(MetricSource::Gui),
        Some("provider") => Ok(MetricSource::Provider),
        Some("session") => Ok(MetricSource::Session),
        Some("run") => Ok(MetricSource::Run),
        Some("usage") => Ok(MetricSource::Usage),
        _ => Err("debug_invalid_metric_kind".into()),
    }
}

pub(super) async fn dispatch(
    state: AppState,
    method: &str,
    mut params: Value,
    selected: Control,
) -> Result<Response, String> {
    let source = metric_source(&params)?;
    let value = match source {
        MetricSource::Gui => {
            let binding = gui_binding(&params)?;
            params["action"] = json!("debug:metrics");
            return tokio::task::spawn_blocking(move || {
                crate::browser_tools::debug_metrics(&binding, &params, &selected.metrics)
                    .map(metrics_response)
                    .map_err(String::from)
            })
            .await
            .map_err(|e| e.to_string())?;
        }
        MetricSource::Tool => crate::debug_tools::dispatch(&state, method, params).await?,
        MetricSource::Provider => state.model_usage.debug_records(&params)?,
        MetricSource::Session | MetricSource::Run => {
            session_metrics(state, source, &params, &selected.workspace).await?
        }
        MetricSource::Usage => {
            let query = serde_json::from_value(params["query"].clone())
                .map_err(|e| format!("usage_query_invalid: {e}"))?;
            data(crate::model_usage::query(ReadyState(state), Json(query)).await)?
        }
    };
    Ok(success(value))
}

async fn session_metrics(
    state: AppState,
    source: MetricSource,
    params: &Value,
    workspace: &str,
) -> Result<Value, String> {
    let session = text(params, "sessionId")?.to_string();
    task_scope(&state, &session, workspace)?;
    if source == MetricSource::Session && params.get("commandId").is_some() {
        let command = text(params, "commandId")?.to_string();
        let reader = state.local_agent.journal.reader.clone();
        return tokio::task::spawn_blocking(move || reader.debug_input_trace(&session, &command))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| format!("{}: {}", error.code, error.message));
    }
    let service = state.session_service;
    let run_id = params["runId"].clone();
    tokio::task::spawn_blocking(move || {
        service.request("debug.metrics", json!({"sessionId":session,"runId":run_id}))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(service_error)
}

fn metrics_response(data: bytes::Bytes) -> Response {
    // Keep the existing ApiResponse wire format and length without copying the
    // full validated payload into a second contiguous buffer.
    use axum::{body::Body, http::header};
    use bytes::Bytes;
    let prefix = Bytes::from_static(br#"{"ok":true,"data":"#);
    let suffix = Bytes::from_static(br#","error":null,"message":null}"#);
    let len = prefix.len() + data.len() + suffix.len();
    let body = Body::from_stream(async_stream::stream! {
        for part in [prefix,data,suffix] {
            yield Ok::<_,std::convert::Infallible>(part);
        }
    });
    (
        [
            (header::CONTENT_TYPE, "application/json".to_string()),
            (header::CONTENT_LENGTH, len.to_string()),
        ],
        body,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ApiResponse;

    #[test]
    fn only_an_omitted_metric_kind_defaults_to_tools() {
        assert_eq!(metric_source(&json!({})), Ok(MetricSource::Tool));
        for (kind, expected) in [
            ("tool", MetricSource::Tool),
            ("ui", MetricSource::Gui),
            ("component", MetricSource::Gui),
            ("event", MetricSource::Gui),
            ("provider", MetricSource::Provider),
            ("session", MetricSource::Session),
            ("run", MetricSource::Run),
            ("usage", MetricSource::Usage),
        ] {
            assert_eq!(metric_source(&json!({"kind":kind})), Ok(expected));
        }
        for kind in [
            json!(null),
            json!("componnet"),
            json!(["tool"]),
            json!({"tool":null}),
            json!(""),
        ] {
            assert_eq!(
                metric_source(&json!({"kind":kind})).unwrap_err(),
                "debug_invalid_metric_kind"
            );
        }
    }

    #[tokio::test]
    async fn debug_metric_response_matches_api_envelope() {
        let data = json!({"records":[{"extension":"a\n中文","ok":false}],"coverage":{"droppedComponentMeasurements":12}});
        let payload = serde_json::to_vec(&data).unwrap();
        let response = metrics_response(payload.into());
        let expected = serde_json::to_vec(&ApiResponse::ok(data).0).unwrap();
        assert_eq!(response.headers()["content-type"], "application/json");
        assert_eq!(
            response.headers()["content-length"],
            expected.len().to_string()
        );
        assert_eq!(
            axum::body::to_bytes(response.into_body(), expected.len())
                .await
                .unwrap()
                .as_ref(),
            expected
        );
    }
}

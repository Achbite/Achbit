//! Debug controller adapter for an already attached local Host. The bus owns
//! delivery and acknowledgement. There is no task execution or reconnection here.
use crate::session_service::MAX_FRAME_BYTES;
use achbit_host_connection::{LocalHostConnection, UserDirectories};
use achbit_kernel_abi::HOST_SHELL_TOKEN_HEADER;
use bytes::Bytes;
use reqwest::{header, Client, Response};
use serde_json::{json, Value};
use std::{net::SocketAddr, path::Path, time::Duration};

pub(crate) struct ObservationSource {
    subscription_id: String,
    response: Response,
    chunk: Bytes,
    pending: Vec<u8>,
}

impl ObservationSource {
    pub(crate) async fn open(
        source_root: &Path,
        instance_id: &str,
        control_id: &str,
        session_id: &str,
        run_id: Option<&str>,
        budget: u64,
    ) -> Result<Self, String> {
        if !source_root.is_absolute() {
            return Err("debug_source_root_not_absolute".into());
        }
        let directories = UserDirectories::isolated(source_root);
        let connection = tokio::task::spawn_blocking(move || {
            LocalHostConnection::discover(&directories.data_dir)
        })
        .await
        .map_err(|_| "debug_source_discovery_failed")?
        .map_err(|_| "debug_source_connection_invalid")?
        .ok_or("debug_source_unavailable")?;
        if connection.identity.instance_id != instance_id {
            return Err("debug_source_instance_mismatch".into());
        }

        let source = AttachedHost::new(&connection)?;
        let inspect = source.command("inspect", json!({})).await?;
        if inspect["buildKind"] != "debug" || inspect["identity"] != json!(connection.identity) {
            return Err("debug_source_identity_mismatch".into());
        }
        if inspect["control"]["controlId"] != control_id {
            return Err("debug_source_control_mismatch".into());
        }
        // The source checks this Session against its own controller's workspace.
        let mut params = json!({
            "controlId": control_id, "sessionId": session_id, "inputBudgetTokens": budget,
        });
        if let Some(run) = run_id {
            params["runId"] = json!(run);
        }
        let subscription = source.command("observe.subscribeResults", params).await?;
        let subscription_id = subscription["subscriptionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("debug_source_subscription_invalid")?;
        let selector = json!({"controlId": control_id, "subscriptionId": subscription_id});
        let mut request = selector.clone();
        request["follow"] = json!(true);
        // Once a stream opens, the source's SubscriptionGuard owns cleanup.
        // Before that boundary, undo only the subscription we just acquired.
        let stream = if subscription["publicResultsOnly"] == true {
            source
                .post("observe", request, "application/x-ndjson")
                .await
        } else {
            Err("debug_source_public_results_required".into())
        };
        let response = match stream {
            Ok(response) => response,
            Err(error) => {
                if source
                    .command("observe.unsubscribe", selector)
                    .await
                    .is_err()
                {
                    return Err(format!("{error}: debug_source_unsubscribe_unconfirmed"));
                }
                return Err(error);
            }
        };
        Ok(Self {
            subscription_id: subscription_id.into(),
            response,
            chunk: Bytes::new(),
            pending: vec![],
        })
    }

    pub(crate) fn subscription_id(&self) -> &str {
        &self.subscription_id
    }

    pub(crate) async fn next(&mut self) -> Result<Option<Value>, String> {
        loop {
            if self.chunk.is_empty() {
                match self
                    .response
                    .chunk()
                    .await
                    .map_err(|_| "debug_source_stream_interrupted")?
                {
                    Some(chunk) => self.chunk = chunk,
                    None if self.pending.is_empty() => return Ok(None),
                    None => return Err("debug_source_frame_truncated".into()),
                }
            }
            if let Some(frame) = read_line(&mut self.chunk, &mut self.pending)? {
                return Ok(Some(frame));
            }
        }
    }
}

// Bound each newline-delimited record independently of HTTP chunk boundaries.
fn read_line(chunk: &mut Bytes, pending: &mut Vec<u8>) -> Result<Option<Value>, String> {
    let end = chunk.iter().position(|byte| *byte == b'\n');
    let length = end.unwrap_or(chunk.len());
    if length > MAX_FRAME_BYTES - pending.len() {
        return Err("debug_source_frame_too_large".into());
    }
    pending.extend_from_slice(&chunk.split_to(length));
    if end.is_none() {
        return Ok(None);
    }
    let _ = chunk.split_to(1);
    let frame: Value = serde_json::from_slice(pending).map_err(|_| "debug_source_frame_invalid")?;
    pending.clear();
    if !frame.is_object() {
        return Err("debug_source_frame_invalid".into());
    }
    Ok(Some(frame))
}

struct AttachedHost {
    client: Client,
    address: SocketAddr,
}

impl AttachedHost {
    fn new(connection: &LocalHostConnection) -> Result<Self, String> {
        let address = connection
            .address()
            .map_err(|_| "debug_source_address_invalid")?;
        let mut headers = header::HeaderMap::new();
        let mut token = header::HeaderValue::from_str(connection.shell_token())
            .map_err(|_| "debug_source_credential_invalid")?;
        token.set_sensitive(true);
        headers.insert(HOST_SHELL_TOKEN_HEADER, token);
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(5))
            // The stream emits a wait_timeout after at most 180 seconds of silence.
            .read_timeout(Duration::from_secs(195))
            .build()
            .map_err(|_| "debug_source_transport_unavailable")?;
        Ok(Self { client, address })
    }

    async fn post(&self, route: &str, body: Value, content_type: &str) -> Result<Response, String> {
        let response = self
            .client
            .post(format!("http://{}/api/debug/{route}", self.address))
            .json(&body)
            .send()
            .await
            .map_err(|_| "debug_source_transport_failed")?;
        if response.status() != 200
            || response.remote_addr() != Some(self.address)
            || response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                != Some(content_type)
        {
            return Err("debug_source_response_invalid".into());
        }
        Ok(response)
    }

    async fn command(&self, method: &str, params: Value) -> Result<Value, String> {
        let mut response = self
            .post(
                "command",
                json!({"method": method, "params": params}),
                "application/json",
            )
            .await?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "debug_source_transport_failed")?
        {
            if chunk.len() > MAX_FRAME_BYTES - bytes.len() {
                return Err("debug_source_response_too_large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let mut envelope: Value =
            serde_json::from_slice(&bytes).map_err(|_| "debug_source_response_invalid")?;
        if envelope["ok"] != true {
            return Err(format!("debug_source_command_rejected: {method}"));
        }
        Ok(envelope["data"].take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use achbit_kernel_abi::{HostProcessIdentity, KERNEL_DAEMON_SERVICE};
    use axum::{
        response::IntoResponse,
        routing::{get, post},
        Json, Router,
    };

    #[test]
    fn debug_source_frames_keep_utf8_boundaries_and_reject_invalid_or_oversize_records() {
        let mut pending = vec![];
        let line = "{\"text\":\"甲\"}\n{\"sequence\":2}\n";
        let split = line.find('甲').unwrap() + 1;
        assert!(read_line(
            &mut Bytes::from_static(&line.as_bytes()[..split]),
            &mut pending
        )
        .unwrap()
        .is_none());
        let mut rest = Bytes::from_static(&line.as_bytes()[split..]);
        assert_eq!(
            read_line(&mut rest, &mut pending).unwrap().unwrap(),
            json!({"text":"甲"})
        );
        assert_eq!(
            read_line(&mut rest, &mut pending).unwrap().unwrap(),
            json!({"sequence":2})
        );
        assert!(rest.is_empty());
        for bad in ["\n", "false\n", "{\n"] {
            assert_eq!(
                read_line(&mut Bytes::from_static(bad.as_bytes()), &mut vec![]).unwrap_err(),
                "debug_source_frame_invalid"
            );
        }
        let mut full = Bytes::from(vec![b' '; MAX_FRAME_BYTES]);
        assert!(read_line(&mut full, &mut pending).unwrap().is_none());
        assert_eq!(
            read_line(&mut Bytes::from_static(b"X"), &mut pending).unwrap_err(),
            "debug_source_frame_too_large"
        );
    }

    #[tokio::test]
    async fn debug_source_follows_only_the_attached_instance_and_releases_failed_streams() {
        let root = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let identity = HostProcessIdentity {
            instance_id: format!("acinstance_{}", "11".repeat(32)),
            address: format!("http://{}", listener.local_addr().unwrap()),
            pid: std::process::id(),
            service: KERNEL_DAEMON_SERVICE.into(),
        };
        let saved =
            LocalHostConnection::new(identity.clone(), format!("achost_{}", "22".repeat(32)))
                .unwrap();
        let _publication = saved.publish(&root.path().join("data")).unwrap();
        let host = identity.clone();
        let (send, mut commands) = tokio::sync::mpsc::unbounded_channel();
        let app = Router::new()
            .route("/api/host/identity", get(move || async move { Json(json!({"ok": true, "data":host})) }))
            .route("/api/debug/command", post(move |headers: header::HeaderMap, Json(body): Json<Value>| {
                let host = identity.clone();
                let send = send.clone();
                async move {
                    assert!(headers.contains_key(HOST_SHELL_TOKEN_HEADER));
                    send.send(body.clone()).unwrap();
                    let params = &body["params"];
                    let data = match body["method"].as_str().unwrap() {
                        "inspect" => json!({"identity":host,"buildKind":"debug","control":{"controlId":"attached"}}),
                        "observe.subscribeResults" => {
                            assert_eq!(params["controlId"],"attached");
                            assert_eq!(params["inputBudgetTokens"],384);
                            if params["sessionId"] == "denied" {
                                return Json(json!({"ok":false,"message":"never forward these details"}));
                            }
                            json!({"subscriptionId":params["sessionId"], "publicResultsOnly":params["sessionId"]!="unsafe"})
                        }
                        "observe.unsubscribe" => json!({"status":"closed"}),
                        _ => panic!("unexpected source method"),
                    };
                    Json(json!({"ok":true,"data":data}))
                }
            }))
            .route("/api/debug/observe", post(|Json(body):Json<Value>| async move {
                assert_eq!(body["follow"],true);
                assert_eq!(body["controlId"],"attached");
                assert_ne!(body["subscriptionId"],"unsafe");
                if body["subscriptionId"] == "unavailable" {
                    return Json(json!({"ok":false})).into_response();
                }
                let payload = if body["subscriptionId"] == "closed" {
                    "{\"type\":\"observation.closed\",\"state\":{\"status\":\"failed\"}}\n"
                } else {
                    "{\"type\":\"observation.wait_timeout\"}\n{\"sequence\":1}\n{"
                };
                ([(header::CONTENT_TYPE, "application/x-ndjson")], payload).into_response()
            }));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let instance = &saved.identity.instance_id;
        let open = |session| {
            ObservationSource::open(root.path(), instance, "attached", session, None, 384)
        };
        assert_eq!(
            ObservationSource::open(
                Path::new("http://127.0.0.1"),
                instance,
                "attached",
                "s",
                None,
                384
            )
            .await
            .err()
            .unwrap(),
            "debug_source_root_not_absolute"
        );
        assert!(
            ObservationSource::open(root.path(), "other", "attached", "s", None, 384)
                .await
                .is_err()
        );
        assert!(commands.try_recv().is_err());
        assert_eq!(
            ObservationSource::open(root.path(), instance, "wrong", "s", None, 384)
                .await
                .err()
                .unwrap(),
            "debug_source_control_mismatch"
        );
        assert_eq!(commands.try_recv().unwrap()["method"], "inspect");
        assert!(commands.try_recv().is_err());
        assert_eq!(
            open("denied").await.err().unwrap(),
            "debug_source_command_rejected: observe.subscribeResults"
        );
        assert_eq!(
            open("unsafe").await.err().unwrap(),
            "debug_source_public_results_required"
        );
        assert_eq!(
            open("unavailable").await.err().unwrap(),
            "debug_source_response_invalid"
        );
        let mut source = open("ready").await.unwrap();
        assert_eq!(source.subscription_id(), "ready");
        assert_eq!(
            source.next().await.unwrap().unwrap()["type"],
            "observation.wait_timeout"
        );
        assert_eq!(source.next().await.unwrap().unwrap(), json!({"sequence":1}));
        assert_eq!(
            source.next().await.unwrap_err(),
            "debug_source_frame_truncated"
        );
        let mut closed = open("closed").await.unwrap();
        assert_eq!(
            closed.next().await.unwrap().unwrap(),
            json!({"type":"observation.closed", "state":{"status":"failed"}})
        );
        assert_eq!(closed.next().await.unwrap(), None);
        let mut released = vec![];
        while let Ok(command) = commands.try_recv() {
            if command["method"] == "observe.unsubscribe" {
                released.push(command["params"].clone());
            }
        }
        assert_eq!(
            released,
            [
                json!({"controlId":"attached","subscriptionId":"unsafe"}),
                json!({"controlId":"attached","subscriptionId":"unavailable"})
            ]
        );
        server.abort();
    }
}

use super::*;
use crate::{proxy_api, proxy_health, AppState, Body, HeaderMap, Method, Router, State};
use achbit_kernel_abi::{
    HOST_INSTANCE_ID_PREFIX, HOST_SHELL_TOKEN_HEADER, HOST_SHELL_TOKEN_PREFIX,
    HOST_UI_TOKEN_HEADER, KERNEL_DAEMON_SERVICE,
};
use axum::{routing::get, Json};
use serde_json::{json, Value};

// Keep both listeners alive. Failure to switch would otherwise look like an
// ordinary network error instead of a request reaching the wrong Host.
async fn host(id: &str, accepts_clients: bool) -> LocalHostConnection {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let record = LocalHostConnection::new(
        HostProcessIdentity {
            service: KERNEL_DAEMON_SERVICE.into(),
            instance_id: format!("{HOST_INSTANCE_ID_PREFIX}{}", id.repeat(32)),
            pid: std::process::id(),
            address: format!("http://{}", listener.local_addr().unwrap()),
        },
        format!("{HOST_SHELL_TOKEN_PREFIX}{}", id.repeat(32)),
    )
    .unwrap();
    let identity = record.identity.clone();
    let token = record.shell_token().to_owned();
    let app = Router::new()
        .route(
            "/api/host/identity",
            get({
                let identity = identity.clone();
                move || async move { Json(json!({"ok":true,"data":identity})) }
            }),
        )
        .route(
            "/api/host/client",
            get({
                let token = token.clone();
                move |headers: HeaderMap, uri: axum::http::Uri| async move {
                    if accepts_clients
                        && uri.query() == Some("mode=persistent")
                        && headers
                            .get(HOST_SHELL_TOKEN_HEADER)
                            .is_some_and(|h| h == token.as_str())
                    {
                        axum::http::StatusCode::OK
                    } else {
                        axum::http::StatusCode::FORBIDDEN
                    }
                }
            }),
        )
        .fallback(move |headers: HeaderMap| async move {
            let authorized = headers
                .get(HOST_SHELL_TOKEN_HEADER)
                .is_some_and(|h| h == token.as_str());
            Json(json!({"ok": authorized, "data":identity.instance_id}))
        });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    record
}

async fn read(state: &AppState, path: &str) -> Value {
    let mut headers = HeaderMap::new();
    headers.insert(HOST_UI_TOKEN_HEADER, state.host_ui_token.parse().unwrap());
    let response = if path == "/api/health" {
        proxy_health(State(state.clone()), headers).await
    } else {
        proxy_api(
            State(state.clone()),
            Method::GET,
            path.parse().unwrap(),
            headers,
            Body::empty(),
        )
        .await
    };
    let body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    serde_json::from_slice(&body).unwrap()
}

#[tokio::test]
async fn ssh_readiness_follows_a_verified_replacement_and_discards_stale_routes() {
    let dir = tempfile::tempdir().unwrap();
    let first = host("11", true).await;
    let second = host("22", true).await;
    let rejected = host("33", false).await;
    let state = AppState {
        daemon: Target::ssh(dir.path().into()),
        host_ui_token: "test-ui".into(),
        identity: crate::HostProcessIdentity {
            service: "achbit-host-web",
            instance_id: "test-proxy".into(),
            pid: std::process::id(),
            address: "http://127.0.0.1:1".into(),
        },
    };
    let local = AppState {
        daemon: Target::fixed(first.identity.address.clone(), first.shell_token()),
        ..state.clone()
    };
    let readiness = "/api/host/readiness";
    let workspace = "/api/workspaces/current";
    let publication = first.publish(dir.path()).unwrap();
    let expected = |host: &LocalHostConnection| json!({"ok":true,"data":host.identity.instance_id});
    assert_eq!(read(&state, readiness).await, expected(&first));
    drop(publication);
    let denied = rejected.publish(dir.path()).unwrap();
    assert_eq!(
        read(&state, readiness).await["error"],
        "kernel_daemon_unavailable"
    );
    assert_eq!(
        read(&state, workspace).await["error"],
        "kernel_daemon_unavailable"
    );
    drop(denied);
    let publication = second.publish(dir.path()).unwrap();
    assert_eq!(read(&state, readiness).await, expected(&second));
    assert_eq!(read(&state, workspace).await, expected(&second));
    assert_eq!(read(&local, readiness).await, expected(&first));
    drop(publication);
    assert_eq!(
        read(&state, readiness).await["error"],
        "kernel_daemon_unavailable"
    );
    assert_eq!(
        read(&state, workspace).await["error"],
        "kernel_daemon_unavailable"
    );

    let mut mismatched = first.clone();
    mismatched.identity.address = second.identity.address.clone();
    let bad = mismatched.publish(dir.path()).unwrap();
    assert_eq!(
        read(&state, readiness).await["error"],
        "kernel_daemon_unavailable"
    );
    drop(bad);
    let _restored = first.publish(dir.path()).unwrap();
    assert_eq!(read(&state, "/api/health").await, expected(&first));
    assert_eq!(read(&state, workspace).await, expected(&first));
}

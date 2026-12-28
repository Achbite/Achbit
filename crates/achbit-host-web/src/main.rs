use achbit_kernel_abi::{
    is_valid_host_instance_id, is_valid_host_shell_token, is_valid_host_ui_token,
    HOST_INSTANCE_ID_ENV, HOST_SHELL_TOKEN_ENV, HOST_SHELL_TOKEN_HEADER, HOST_UI_TOKEN_ENV,
    HOST_UI_TOKEN_HEADER,
};
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::Router;
use serde::Serialize;
use serde_json::Value;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};

mod daemon;
mod ui_plugins;

#[derive(Clone)]
struct AppState {
    daemon: daemon::Target,
    host_ui_token: String,
    identity: HostProcessIdentity,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HostProcessIdentity {
    service: &'static str,
    instance_id: String,
    pid: u32,
    address: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ApiResponse {
    ok: bool,
    data: Option<Value>,
    error: Option<String>,
    message: Option<String>,
}

impl ApiResponse {
    fn ok(data: Value) -> axum::Json<Self> {
        axum::Json(Self {
            ok: true,
            data: Some(data),
            error: None,
            message: None,
        })
    }

    fn error(code: impl Into<String>, message: impl Into<String>) -> axum::Json<Self> {
        axum::Json(Self {
            ok: false,
            data: None,
            error: Some(code.into()),
            message: Some(message.into()),
        })
    }
}

fn configured_port(environment_key: &str, default: u16) -> u16 {
    match std::env::var(environment_key) {
        Ok(value) => achbit_host_connection::loopback_http::parse_port(&value),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, error)),
    }
    .unwrap_or_else(|error| {
        eprintln!("host_port_invalid: {environment_key}: {error}");
        std::process::exit(1);
    })
}

#[tokio::main]
async fn main() {
    let host = std::env::var("ACHBIT_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
    let port = configured_port("ACHBIT_PORT", 31245);
    let daemon_host =
        std::env::var("ACHBIT_DAEMON_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
    let daemon_port = configured_port("ACHBIT_DAEMON_PORT", port.saturating_add(1));
    assert!(
        is_loopback_host(&host) && is_loopback_host(&daemon_host),
        "Achbit Host proxy and daemon targets must both be loopback"
    );
    let daemon_base_url = format!("http://{daemon_host}:{daemon_port}");
    assert!(
        std::env::var("ACHBIT_HOST_WEB_SPAWN_DAEMON").as_deref() == Ok("0"),
        "Achbit Host proxy must be launched by the owning Host process with ACHBIT_HOST_WEB_SPAWN_DAEMON=0"
    );
    let host_ui_token = required_local_token(HOST_UI_TOKEN_ENV, is_valid_host_ui_token);
    let daemon_host_token = required_local_token(HOST_SHELL_TOKEN_ENV, is_valid_host_shell_token);
    assert!(
        host_ui_token != daemon_host_token,
        "Host UI and daemon must use distinct local connection tokens."
    );
    let instance_id = required_instance_id();
    let addr: SocketAddr = format!("{host}:{port}").parse().expect("valid host/port");
    assert!(
        addr.ip().is_loopback(),
        "Achbit Host private API requires a loopback listener"
    );

    let mut args = std::env::args_os().skip(1);
    let daemon = if args.next().as_deref() == Some("--ssh-attach".as_ref()) {
        let root = args
            .next()
            .expect("SSH attachment requires the Host data directory");
        daemon::Target::ssh(root.into())
    } else {
        daemon::Target::fixed(daemon_base_url, &daemon_host_token)
    };
    let state = AppState {
        daemon,
        host_ui_token,
        identity: HostProcessIdentity {
            service: "achbit-host-web",
            instance_id,
            pid: std::process::id(),
            address: format!("http://{addr}"),
        },
    };

    let mut app = Router::new()
        .route("/", get(gui_index))
        .route("/index.html", get(gui_index))
        .route("/api/host/identity", get(proxy_identity))
        .route(
            "/api/host/plugins/inspect",
            axum::routing::post(ui_plugins::inspect),
        )
        .route(
            "/api/host/ui-plugins/watch",
            axum::routing::post(ui_plugins::watch),
        )
        .route("/api/health", get(proxy_health))
        .route("/api/*path", any(proxy_api))
        .route("/assets/*asset_path", get(gui_asset));

    if let Some(client_dist) = client_dist_dir() {
        let index_path = client_dist.join("index.html");
        app = app.fallback_service(
            ServeDir::new(client_dist.clone()).not_found_service(ServeFile::new(index_path)),
        );
        println!(
            "Achbit dev Host GUI assets served from {}",
            client_dist.display()
        );
    }

    let app = app
        .with_state(state)
        .layer(localhost_cors_layer())
        .layer(axum::middleware::from_fn(trusted_local_origin_gate));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("bind achbit dev host");
    println!("Achbit dev Host listening on http://{addr}");
    println!(
        "Achbit dev Host proxies /api/* to Kernel daemon at http://{daemon_host}:{daemon_port}"
    );
    // The owning GUI retains the pipe writer in Child.stdin. EOF also covers
    // owner termination, when its normal shutdown callbacks cannot run.
    let (owner_closed, closed) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        use std::io::Read;
        let result = std::io::copy(
            &mut std::io::stdin().lock().take(u64::MAX),
            &mut std::io::sink(),
        );
        if let Err(error) = result {
            eprintln!("Host owner pipe failed: {error}");
        }
        let _ = owner_closed.send(());
    });
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = closed.await;
        })
        .await
        .expect("serve achbit dev host");
}

fn localhost_cors_layer() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(
            |origin: &HeaderValue, _request: &Parts| trusted_cors_origin(origin),
        ))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PATCH,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .expose_headers([header::HeaderName::from_static("x-achbit-reading-window")])
        .allow_headers([
            header::CONTENT_TYPE,
            header::HeaderName::from_static(HOST_UI_TOKEN_HEADER),
        ])
}

async fn trusted_local_origin_gate(request: Request, next: Next) -> Response {
    if trusted_local_origin(request.headers()) {
        return next.run(request).await;
    }
    (
        StatusCode::FORBIDDEN,
        ApiResponse::error(
            "host_origin_forbidden",
            "Achbit Host APIs accept only non-browser local clients, the same loopback application origin, or a trusted Achbit desktop origin",
        ),
    )
        .into_response()
}

fn trusted_local_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    else {
        return true;
    };
    if trusted_desktop_origin(origin) {
        return true;
    }
    let Some(origin_token) = origin.strip_prefix("http://") else {
        return false;
    };
    let Some(request_token) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    origin_token == request_token && is_loopback_token(origin_token)
}

fn trusted_cors_origin(origin: &HeaderValue) -> bool {
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    if trusted_desktop_origin(origin) {
        return true;
    }
    origin
        .strip_prefix("http://")
        .map(is_loopback_token)
        .unwrap_or(false)
}

fn trusted_desktop_origin(origin: &str) -> bool {
    if matches!(origin, "achbit-gui://localhost") {
        return true;
    }
    let Some(authority) = origin.strip_prefix("http://") else {
        return false;
    };
    let (host, port) = authority
        .split_once(':')
        .map_or((authority, None), |(host, port)| (host, Some(port)));
    if !matches!(host, "achbit-gui.localhost") {
        return false;
    }
    port.is_none_or(|port| port.parse::<u16>().is_ok_and(|port| port > 0))
}

fn is_loopback_token(token: &str) -> bool {
    token == "localhost"
        || token.starts_with("localhost:")
        || token == "127.0.0.1"
        || token.starts_with("127.0.0.1:")
        || token == "[::1]"
        || token.starts_with("[::1]:")
}

fn client_dist_dir() -> Option<PathBuf> {
    let path = std::env::var_os("ACHBIT_CLIENT_DIST").map(PathBuf::from)?;
    if path.join("index.html").is_file() {
        Some(path)
    } else {
        eprintln!(
            "ACHBIT_CLIENT_DIST={} does not contain index.html; static GUI disabled",
            path.display()
        );
        None
    }
}

async fn gui_index() -> Response {
    let Some(client_dist) = client_dist_dir() else {
        return ApiResponse::error("gui_not_configured", "ACHBIT_CLIENT_DIST is not configured")
            .into_response();
    };
    let index_path = client_dist.join("index.html");
    match tokio::fs::read(index_path).await {
        Ok(content) => (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-cache, no-store, must-revalidate"),
            ],
            content,
        )
            .into_response(),
        Err(error) => {
            ApiResponse::error("gui_index_unavailable", error.to_string()).into_response()
        }
    }
}

async fn gui_asset(State(_state): State<AppState>, uri: Uri) -> Response {
    let Some(client_dist) = client_dist_dir() else {
        return ApiResponse::error("gui_not_configured", "ACHBIT_CLIENT_DIST is not configured")
            .into_response();
    };
    let relative = uri.path().trim_start_matches('/');
    let relative_path = Path::new(relative);
    if relative_path
        .components()
        .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Ok(client_dist) = tokio::fs::canonicalize(client_dist).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(path) = tokio::fs::canonicalize(client_dist.join(relative_path)).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !path.starts_with(&client_dist) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match tokio::fs::read(&path).await {
        Ok(content) => {
            let content_type = if path.extension().and_then(|value| value.to_str()) == Some("js") {
                "application/javascript"
            } else if path.extension().and_then(|value| value.to_str()) == Some("css") {
                "text/css"
            } else {
                "application/octet-stream"
            };
            ([(header::CONTENT_TYPE, content_type)], content).into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn proxy_health(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !state.authorizes_host_request(&headers) {
        return host_connection_rejected();
    }
    let daemon = match state.daemon.endpoint(true).await {
        Ok(daemon) => daemon,
        Err(error) => {
            return ApiResponse::error("kernel_daemon_unavailable", error.to_string())
                .into_response()
        }
    };
    match daemon
        .client
        .get(format!("{}/api/health", daemon.base_url))
        .timeout(Duration::from_secs(2))
        .send()
        .await
    {
        Ok(response) => proxy_response(response).await,
        Err(error) => proxy_request_error("kernel_daemon_unavailable", &error),
    }
}

async fn proxy_identity(State(state): State<AppState>) -> axum::Json<ApiResponse> {
    ApiResponse::ok(
        serde_json::to_value(&state.identity).expect("Host proxy identity must serialize"),
    )
}

async fn proxy_api(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !state.authorizes_host_request(&headers) {
        return host_connection_rejected();
    }
    let path_and_query = uri
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("/api/health");
    if !host_proxy_path_allowed(method.as_str(), uri.path()) {
        return (
            StatusCode::NOT_FOUND,
            ApiResponse::error(
                "host_proxy_route_forbidden",
                "This transport is not exposed through the Host UI proxy",
            ),
        )
            .into_response();
    }
    let probe = method == Method::GET && uri.path() == "/api/host/readiness";
    let daemon = match state.daemon.endpoint(probe).await {
        Ok(daemon) => daemon,
        Err(error) => {
            return ApiResponse::error("kernel_daemon_unavailable", error.to_string())
                .into_response()
        }
    };
    let url = format!("{}{}", daemon.base_url, path_and_query);
    let body_limit = if uri.path().contains("/input-resources/") {
        32 * 1024 * 1024
    } else {
        16 * 1024 * 1024
    };
    let body_bytes = match axum::body::to_bytes(body, body_limit).await {
        Ok(bytes) => bytes,
        Err(error) => {
            return ApiResponse::error(
                "proxy_body_read_failed",
                format!(
                    "Request read failed (limit {} MiB): {error}",
                    body_limit / 1024 / 1024
                ),
            )
            .into_response();
        }
    };
    let mut request = daemon.client.request(method, url).body(body_bytes);
    if let Some(content_type) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    {
        request = request.header(reqwest::header::CONTENT_TYPE, content_type);
    }
    if let Some(accept) = headers.get(header::ACCEPT) {
        request = request.header(reqwest::header::ACCEPT, accept);
    }
    // Bound connection/headers separately: an SSE subscription lives until its owner closes it.
    match tokio::time::timeout(Duration::from_secs(60), request.send()).await {
        Ok(Ok(response)) => proxy_response(response).await,
        Ok(Err(error)) => proxy_request_error("kernel_daemon_proxy_failed", &error),
        Err(error) => {
            ApiResponse::error("kernel_daemon_proxy_timeout", error.to_string()).into_response()
        }
    }
}

fn proxy_request_error(code: &str, error: &reqwest::Error) -> Response {
    let mut message = error.to_string();
    let mut cause = std::error::Error::source(error);
    while let Some(source) = cause {
        message.push_str(": ");
        message.push_str(&source.to_string());
        cause = source.source();
    }
    ApiResponse::error(code, message).into_response()
}

impl AppState {
    fn authorizes_host_request(&self, headers: &HeaderMap) -> bool {
        let Some(submitted) = headers
            .get(HOST_UI_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok())
        else {
            return false;
        };
        constant_time_eq(submitted.as_bytes(), self.host_ui_token.as_bytes())
    }
}

fn host_proxy_path_allowed(method: &str, path: &str) -> bool {
    if method == Method::OPTIONS.as_str() {
        return true;
    }
    if method == "POST"
        && matches!(
            path,
            "/api/conversation/storage/maintenance" | "/api/host/plugins/github/link"
        )
    {
        return true;
    }
    let segments = path
        .trim_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    match (method, segments.as_slice()) {
        ("GET", ["api", "conversation", "sessions", _, "resources", "roots"])
        | ("POST", ["api", "conversation", "sessions", _, "resources", "list" | "watch"]) => true,

        ("GET", ["api", "health"])
        | ("GET", ["api", "host", "readiness"])
        | ("GET", ["api", "workspaces", "current"])
        | ("GET", ["api", "workspaces", "default-path"])
        | ("POST", ["api", "workspaces", "open"])
        | ("POST", ["api", "workspaces", "save-file"])
        | ("PATCH", ["api", "workspaces", "current", "settings"])
        | ("GET", ["api", "fs", "initial-locations"])
        | ("GET", ["api", "fs", "browse"])
        | ("POST", ["api", "fs", "read"])
        | ("POST", ["api", "host", "inspect"])
        | ("POST", ["api", "host", "plugins", "install" | "manage" | "ui-runtime"])
        | ("GET", ["api", "host", "plugins"])
        | ("GET", ["api", "host", "plugins", "capabilities"])
        | ("GET", ["api", "host", "plugins", "v2", "status" | "market"])
        | ("GET", ["api", "host", "plugins", "v2", "market", "catalog"])
        | ("POST", ["api", "host", "plugins", "v2", "plan" | "apply" | "operation" | "cancel"])
        | ("GET" | "DELETE", ["api", "host", "plugins", "github", "account"])
        | ("POST" | "DELETE", ["api", "host", "plugins", "github", "login"])
        | ("GET", ["api", "user-settings", "events"])
        | ("POST", ["api", "host", "computer-preview"])
        | ("POST", ["api", "host", "computer-preview", "activate"])
        | ("GET", ["api", "plugin-services"])
        | ("GET", ["api", "plugin-services", "events"])
        | ("GET", ["api", "user-settings"])
        | ("PATCH", ["api", "user-settings"])
        | ("POST", ["api", "user-settings", "workspace-sandbox"])
        | ("GET", ["api", "llm", "profiles"])
        | ("PATCH", ["api", "llm", "profiles"])
        | ("POST", ["api", "llm", "probe"])
        | ("GET", ["api", "llm", "connections"])
        | ("PATCH", ["api", "llm", "connections"])
        | ("POST", ["api", "llm", "usage"])
        | ("GET", ["api", "llm", "prices"])
        | ("POST", ["api", "llm", "auth"])
        | ("GET", ["api", "conversation", "events"])
        | ("POST", ["api", "conversation", "collaboration"])
        | ("GET", ["api", "conversation", "catalog"])
        | ("GET", ["api", "conversation", "catalog", "events"])
        | ("GET", ["api", "conversation", "statuses"])
        | ("POST", ["api", "conversation", "history"])
        | ("POST", ["api", "conversation", "task-notes"])
        | ("GET", ["api", "conversation", "storage", "overview"])
        | ("POST", ["api", "conversation", "storage", "sessions" | "archive" | "clear-cache"])
        | ("DELETE", ["api", "conversation", "storage", "sessions", _, "inactive"])
        | ("GET", ["api", "conversation", "plugins"])
        | ("GET", ["api", "conversation", "plugins", "skills"])
        | ("GET", ["api", "conversation", "catalog", "manage"])
        | ("POST", ["api", "conversation", "projects"])
        | ("POST", ["api", "conversation", "sessions"])
        | ("GET", ["api", "runtime", "shell"])
        | ("GET", ["api", "terminal", "capabilities"])
        | ("GET", ["api", "terminal", "warmup"])
        | ("POST", ["api", "terminal", "warmup"])
        | ("GET", ["api", "terminal", "sessions"])
        | ("POST", ["api", "terminal", "sessions"])
        | ("GET", ["api", "terminal", "events"])
        | ("GET", ["api", "browser", "runtime-status"])
        | ("POST", ["api", "browser", "open"])
        | ("POST", ["api", "browser", "reload"])
        | ("POST", ["api", "browser", "inspect-mode"]) => true,
        ("POST", ["api", "terminal", "sessions", _, "input"])
        | ("POST", ["api", "terminal", "sessions", _, "resize"])
        | ("POST", ["api", "terminal", "sessions", _, "restart"])
        | ("PATCH", ["api", "terminal", "sessions", _])
        | ("DELETE", ["api", "terminal", "sessions", _])
        | ("GET", ["api", "llm", "auth", _])
        | ("DELETE", ["api", "llm", "auth", _])
        | ("POST", ["api", "llm", "connections", _, "logout"])
        | ("GET", ["api", "llm", "connections", _, "quota"])
        | ("POST", ["api", "conversation", "sessions", _, "branch"])
        | ("POST", ["api", "conversation", "sessions", _, "commands"])
        | ("PATCH", ["api", "conversation", "projects", _])
        | ("DELETE", ["api", "conversation", "projects", _])
        | ("PATCH", ["api", "conversation", "sessions", _])
        | ("DELETE", ["api", "conversation", "sessions", _])
        | ("POST", ["api", "conversation", "sessions", _, "directory-indexes"])
        | ("POST", ["api", "conversation", "sessions", _, "filesystem-references", "resolve"])
        | ("POST", ["api", "conversation", "input-resources", "prepare-image"])
        | ("POST", ["api", "conversation", "sessions", _, "input-resources", _])
        | ("POST", ["api", "conversation", "sessions", _, "changes", "read"])
        | ("POST", ["api", "conversation", "sessions", _, "shell-output", "read"])
        | ("DELETE", ["api", "conversation", "sessions", _, "directory-indexes", _])
        | ("GET", ["api", "conversation", "sessions", _, "projection"])
        | ("GET", ["api", "conversation", "sessions", _, "context-compositions", _])
        | ("GET", ["api", "conversation", "sessions", _, "artifacts", _, "content"])
        | ("POST", ["api", "conversation", "sessions", _, "read"])
        | ("POST", ["api", "conversation", "sessions", _, "resources", "read"]) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_maintenance_accepts_only_the_reviewed_post_route() {
        let path = "/api/conversation/storage/maintenance";
        assert!(host_proxy_path_allowed("POST", path));
        for method in ["GET", "PATCH", "PUT", "DELETE"] {
            assert!(!host_proxy_path_allowed(method, path));
        }
        for other in [
            format!("{path}/extra"),
            format!("{path}/"),
            path.replace("/storage", "//storage"),
        ] {
            assert!(!host_proxy_path_allowed("POST", &other));
        }
    }

    #[test]
    fn inactive_cleanup_has_its_own_delete_route() {
        let path = "/api/conversation/storage/sessions/session%3Aexample/inactive";
        assert!(host_proxy_path_allowed("DELETE", path));
        assert!(!host_proxy_path_allowed("GET", path));
        assert!(!host_proxy_path_allowed("POST", path));
        assert!(!host_proxy_path_allowed("DELETE", &format!("{path}/extra")));
        assert!(!host_proxy_path_allowed(
            "DELETE",
            "/api/conversation/storage/sessions/session%3Aexample"
        ));
    }

    #[test]
    fn collaboration_exposes_only_the_user_command_route() {
        assert!(host_proxy_path_allowed(
            "POST",
            "/api/conversation/collaboration"
        ));
        assert!(!host_proxy_path_allowed(
            "GET",
            "/api/conversation/collaboration"
        ));
        assert!(!host_proxy_path_allowed(
            "POST",
            "/api/local-agent/collaboration"
        ));
        assert!(!host_proxy_path_allowed(
            "POST",
            "/api/local-agent/collaboration/session"
        ));
    }

    #[test]
    fn draft_image_preparation_is_one_explicit_post_route() {
        let path = "/api/conversation/input-resources/prepare-image";
        assert!(host_proxy_path_allowed("POST", path));
        assert!(!host_proxy_path_allowed("GET", path));
        assert!(!host_proxy_path_allowed(
            "POST",
            "/api/conversation/input-resources/other"
        ));
    }

    fn assert_exact_route(method: &str, other: &str, path: &str) {
        assert!(host_proxy_path_allowed(method, path), "{method} {path}");
        assert!(!host_proxy_path_allowed(other, path), "{other} {path}");
        assert!(
            !host_proxy_path_allowed(method, &format!("{path}/extra")),
            "{path}"
        );
    }

    #[test]
    fn desktop_market_catalog_has_one_read_only_route() {
        let path = "/api/host/plugins/v2/market/catalog";
        assert!(host_proxy_path_allowed("GET", path));
        assert!(!host_proxy_path_allowed("POST", path));
        assert!(!host_proxy_path_allowed("GET", &format!("{path}/extra")));
        assert!(!host_proxy_path_allowed(
            "POST",
            "/api/host/plugins/v2/market/search"
        ));
    }

    #[test]
    fn plugin_installation_has_one_explicit_host_proxy_route() {
        assert_exact_route("POST", "GET", "/api/host/plugins/install");
    }

    #[test]
    fn github_account_link_exposes_only_the_exact_post_route() {
        let path = "/api/host/plugins/github/link";
        assert_exact_route("POST", "GET", path);
        for method in ["DELETE", "PATCH", "PUT"] {
            assert!(!host_proxy_path_allowed(method, path));
        }
        for other in [format!("{path}/"), path.replace("/github", "//github")] {
            assert!(!host_proxy_path_allowed("POST", &other));
        }
    }

    #[tokio::test]
    async fn proxy_transport_error_preserves_the_underlying_failure() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/health", listener.local_addr().unwrap());
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let (request, ()) = tokio::join!(
            client.get(&url).timeout(Duration::from_secs(2)).send(),
            async {
                let (stream, _) = listener.accept().await.unwrap();
                drop(stream);
            }
        );
        let error = request.unwrap_err();
        let original_cause = std::error::Error::source(&error)
            .expect("closed connection has an underlying cause")
            .to_string();
        assert!(!original_cause.is_empty());
        let response = proxy_request_error("kernel_daemon_proxy_failed", &error);
        let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["ok"], false);
        assert_eq!(body["error"], "kernel_daemon_proxy_failed");
        let message = body["message"].as_str().unwrap();
        assert!(message.contains(&url));
        assert!(message.contains(&original_cause), "{message}");
        assert_ne!(message, error.to_string());
    }

    #[test]
    fn host_proxy_exposes_owned_shell_output_read_only() {
        let path = "/api/conversation/sessions/session:one/shell-output/read";
        assert!(host_proxy_path_allowed("POST", path));
        assert!(!host_proxy_path_allowed("GET", path));
    }

    #[test]
    fn host_proxy_exposes_computer_preview_and_exact_target_activation() {
        for path in [
            "/api/host/computer-preview",
            "/api/host/computer-preview/activate",
        ] {
            assert!(host_proxy_path_allowed("POST", path), "{path}");
            assert!(!host_proxy_path_allowed("GET", path), "{path}");
        }
        assert!(!host_proxy_path_allowed(
            "POST",
            "/api/host/computer-preview/stop"
        ));
        assert!(!host_proxy_path_allowed(
            "POST",
            "/api/local-agent/kernel/execute"
        ));
    }

    #[test]
    fn host_proxy_exposes_only_the_exact_plugin_catalog_get_route() {
        assert_exact_route("GET", "POST", "/api/conversation/plugins");
    }

    #[test]
    fn host_proxy_exposes_service_status_to_the_plugins_page() {
        assert_exact_route("GET", "POST", "/api/plugin-services");
    }

    #[test]
    fn host_proxy_exposes_live_notifications_only_as_get() {
        for path in ["/api/conversation/events", "/api/plugin-services/events"] {
            assert_exact_route("GET", "POST", path);
        }
    }

    #[test]
    fn host_proxy_exposes_skill_settings_to_the_plugins_page() {
        assert!(host_proxy_path_allowed(
            "GET",
            "/api/conversation/plugins/skills"
        ));
        assert!(!host_proxy_path_allowed(
            "POST",
            "/api/conversation/plugins/skills"
        ));
    }

    #[test]
    fn host_proxy_exposes_model_services_without_opening_internal_provider_routes() {
        for (method, path) in [
            ("GET", "/api/llm/connections"),
            ("PATCH", "/api/llm/connections"),
            ("POST", "/api/llm/usage"),
            ("GET", "/api/llm/prices"),
            ("POST", "/api/llm/auth"),
            ("GET", "/api/llm/auth/flow-1"),
            ("DELETE", "/api/llm/auth/flow-1"),
            ("POST", "/api/llm/connections/connection-1/logout"),
            ("GET", "/api/llm/connections/connection-1/quota"),
        ] {
            assert!(host_proxy_path_allowed(method, path), "{method} {path}");
        }
        assert!(!host_proxy_path_allowed("GET", "/api/llm/secrets"));
        assert!(!host_proxy_path_allowed(
            "POST",
            "/api/local-agent/provider"
        ));
    }
}

fn host_connection_rejected() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        ApiResponse::error(
            "host_connection_required",
            "This Host proxy requires its process-private Host UI connection token",
        ),
    )
        .into_response()
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host.trim(), "127.0.0.1" | "::1" | "localhost")
}

fn required_local_token(environment_key: &str, validator: fn(&str) -> bool) -> String {
    let value =
        std::env::var(environment_key).unwrap_or_else(|_| panic!("{environment_key} is required"));
    assert!(validator(&value), "{environment_key} is malformed");
    value
}

fn required_instance_id() -> String {
    let instance_id = std::env::var(HOST_INSTANCE_ID_ENV)
        .unwrap_or_else(|_| panic!("{HOST_INSTANCE_ID_ENV} is required"));
    assert!(
        is_valid_host_instance_id(&instance_id),
        "{HOST_INSTANCE_ID_ENV} is malformed"
    );
    instance_id
}

fn daemon_client(host_shell_token: &str) -> reqwest::Client {
    let mut token_header = reqwest::header::HeaderValue::from_str(host_shell_token)
        .expect("validated Host shell token must be an HTTP header value");
    token_header.set_sensitive(true);
    let mut default_headers = reqwest::header::HeaderMap::new();
    default_headers.insert(
        reqwest::header::HeaderName::from_static(HOST_SHELL_TOKEN_HEADER),
        token_header,
    );
    reqwest::Client::builder()
        .default_headers(default_headers)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .expect("build private Host-to-Kernel client")
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    let maximum = left.len().max(right.len());
    for index in 0..maximum {
        difference |= usize::from(
            left.get(index).copied().unwrap_or(0) ^ right.get(index).copied().unwrap_or(0),
        );
    }
    difference == 0
}

async fn proxy_response(response: reqwest::Response) -> Response {
    let status = response.status();
    const READING_WINDOW: &str = "x-achbit-reading-window";
    let reading_window = status.is_success()
        && response.url().path() == "/api/conversation/statuses"
        && response
            .headers()
            .get(READING_WINDOW)
            .is_some_and(|v| v == "1");
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let cache_control = response
        .headers()
        .get(reqwest::header::CACHE_CONTROL)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let vary = response.headers().get(reqwest::header::VARY).cloned();
    let content_type_options = response
        .headers()
        .get("x-content-type-options")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    if content_type
        .as_deref()
        .is_some_and(|value| value.starts_with("text/event-stream"))
    {
        let mut builder = Response::builder().status(status);
        if let Some(content_type) = content_type {
            builder = builder.header(header::CONTENT_TYPE, content_type);
        }
        if let Some(cache_control) = cache_control {
            builder = builder.header(header::CACHE_CONTROL, cache_control);
        }
        if let Some(content_type_options) = content_type_options {
            builder = builder.header("x-content-type-options", content_type_options);
        }
        return builder
            .body(Body::from_stream(response.bytes_stream()))
            .unwrap_or_else(|error| {
                ApiResponse::error("proxy_response_build_failed", error.to_string()).into_response()
            });
    }
    match tokio::time::timeout(Duration::from_secs(60), response.bytes()).await {
        Ok(Ok(bytes)) => {
            let mut builder = Response::builder().status(status);
            if let Some(vary) = vary {
                builder = builder.header(header::VARY, vary);
            }
            if let Some(cache_control) = cache_control {
                builder = builder.header(header::CACHE_CONTROL, cache_control);
            }
            if reading_window {
                builder = builder.header(READING_WINDOW, "1");
            }
            if let Some(content_type) = content_type {
                builder = builder.header(header::CONTENT_TYPE, content_type);
            }
            builder.body(Body::from(bytes)).unwrap_or_else(|error| {
                ApiResponse::error("proxy_response_build_failed", error.to_string()).into_response()
            })
        }
        Ok(Err(error)) => proxy_request_error("proxy_response_read_failed", &error),
        Err(error) => {
            ApiResponse::error("proxy_response_read_timeout", error.to_string()).into_response()
        }
    }
}

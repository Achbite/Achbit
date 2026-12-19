use crate::api_response::ApiResponse;
use crate::prelude::*;
use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::HeaderValue;
use axum::middleware::Next;
use tower_http::cors::AllowOrigin;

pub(super) fn localhost_cors_layer() -> CorsLayer {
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
            header::HeaderName::from_static(crate::host_connection::HOST_SHELL_TOKEN_HEADER),
        ])
}

pub(super) async fn trusted_local_origin_gate(request: Request, next: Next) -> Response {
    if trusted_local_origin(request.headers()) {
        return next.run(request).await;
    }
    (
        StatusCode::FORBIDDEN,
        ApiResponse::error(
            "host_origin_forbidden",
            "Achbit Host APIs accept only non-browser local clients, the same loopback application origin, or achbit-gui://localhost",
        ),
    )
        .into_response()
}

fn trusted_local_origin(headers: &axum::http::HeaderMap) -> bool {
    let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    else {
        return true;
    };
    if origin == "achbit-gui://localhost" {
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
    origin_token == request_token && is_loopback_origin_token(origin_token)
}

pub(super) async fn trusted_host_connection_gate(
    axum::extract::State(token): axum::extract::State<crate::host_connection::HostConnection>,
    request: Request,
    next: Next,
) -> Response {
    if crate::host_connection::route_uses_specialized_transport(
        request.method(),
        request.uri().path(),
    ) || token.authorize(request.headers())
    {
        return next.run(request).await;
    }
    (
        StatusCode::UNAUTHORIZED,
        ApiResponse::error(
            "host_connection_required",
            "This Host API requires the process-private Host shell connection token",
        ),
    )
        .into_response()
}

fn trusted_cors_origin(origin: &HeaderValue) -> bool {
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    if origin == "achbit-gui://localhost" {
        return true;
    }
    origin
        .strip_prefix("http://")
        .map(is_loopback_origin_token)
        .unwrap_or(false)
}

fn is_loopback_origin_token(token: &str) -> bool {
    token == "localhost"
        || token.starts_with("localhost:")
        || token == "127.0.0.1"
        || token.starts_with("127.0.0.1:")
        || token == "[::1]"
        || token.starts_with("[::1]:")
}

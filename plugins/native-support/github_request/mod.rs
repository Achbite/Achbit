//! Host-only fixed-origin broker. Never accept a URL or body supplied by a plugin.
use crate::{
    github_plan::{plan, API_ROOT},
    input_object, limit_text, optional_u64, ToolError, ToolResult,
};
use reqwest::header::{HeaderName, HeaderValue, ACCEPT, AUTHORIZATION};
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;
mod api;
mod ci;
mod credential;
mod mutations;
use api::Api;
const API_VERSION: &str = "2026-03-10";

fn github_headers(token: Option<&str>) -> ToolResult<Vec<(HeaderName, HeaderValue)>> {
    let mut headers = vec![
        (
            ACCEPT,
            HeaderValue::from_static("application/vnd.github+json"),
        ),
        (
            HeaderName::from_static("x-github-api-version"),
            HeaderValue::from_static(API_VERSION),
        ),
    ];
    if let Some(token) = token {
        let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|error| ToolError::new("github_auth_invalid", error.to_string()))?;
        value.set_sensitive(true);
        headers.push((AUTHORIZATION, value));
    }
    Ok(headers)
}

fn rate_limit(headers: &std::collections::BTreeMap<String, String>) -> Value {
    json!({
        "limit": header_u64(headers, "x-ratelimit-limit"),
        "remaining": header_u64(headers, "x-ratelimit-remaining"),
        "used": header_u64(headers, "x-ratelimit-used"),
        "resetAtEpochSeconds": header_u64(headers, "x-ratelimit-reset"),
        "resource": headers.get("x-ratelimit-resource")
    })
}

fn header_u64(headers: &std::collections::BTreeMap<String, String>, name: &str) -> Option<u64> {
    headers.get(name).and_then(|value| value.parse().ok())
}

#[derive(Debug)]
pub enum Reply {
    Receipt(Value),
    Projection(Value),
}

// A disconnected account (JSON null) must not reactivate a legacy environment credential.
#[derive(PartialEq)]
enum Connection {
    Missing(Option<String>),
    Disconnected,
    Bound(crate::github_account::Account),
}

fn connection(
    path: Option<&Path>,
    fallback: impl FnOnce() -> Option<String>,
) -> ToolResult<Connection> {
    if let Some(path) = path {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if !meta.is_file() || meta.len() > 16 * 1024 => {
                return Err(ToolError::new(
                    "github_account_invalid",
                    "Invalid GitHub account binding",
                ))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Connection::Missing(
                    fallback().filter(|t| !t.trim().is_empty()),
                ))
            }
            Err(_) => {
                return Err(ToolError::new(
                    "github_account_unavailable",
                    "Cannot inspect GitHub account binding",
                ))
            }
            Ok(_) => {}
        }
        match std::fs::read(path) {
            Ok(bytes) => {
                return serde_json::from_slice::<Option<crate::github_account::Account>>(&bytes)
                    .map(|account| {
                        account
                            .map(Connection::Bound)
                            .unwrap_or(Connection::Disconnected)
                    })
                    .map_err(|_| {
                        ToolError::new("github_account_invalid", "Invalid GitHub account binding")
                    })
            }
            Err(_) => {
                return Err(ToolError::new(
                    "github_account_unavailable",
                    "Cannot read the GitHub account binding",
                ))
            }
        }
    }
    Ok(Connection::Missing(
        fallback().filter(|token| !token.trim().is_empty()),
    ))
}

fn access(
    name: &str,
    input: &Value,
    token: Option<&str>,
    required: bool,
) -> ToolResult<Option<Value>> {
    if token.is_some() {
        return Ok(None);
    }
    if required || !matches!(name, "search" | "read" | "auth.status" | "checks") {
        return Err(api::auth_required());
    }
    if name == "search" && input["kind"] == "code" {
        return Err(ToolError::new(
            "github_code_search_auth_required",
            "Connect GitHub for code search.",
        ));
    }
    if name == "auth.status" {
        return Ok(Some(json!({"connected":false,"reason":"notConnected"})));
    }
    Ok(None)
}

pub fn execute(
    name: &str,
    input: &Value,
    proposal: &Value,
    account_file: Option<&Path>,
    authorize: &dyn Fn() -> ToolResult<()>,
) -> ToolResult<Reply> {
    let approved = plan(name, input)?;
    if &approved != proposal {
        return Err(ToolError::new(
            "github_plan_mismatch",
            "GitHub request differs from its approved operation",
        ));
    }
    authorize()?;
    let required = api::flag(input.get("requireAuthentication"))?;
    let current = || connection(account_file, || std::env::var("ACHBIT_GITHUB_TOKEN").ok());
    let account = current()?;
    let expected_login = input.get("account").and_then(Value::as_str);
    let changed = || {
        ToolError::new(
            "github_account_changed",
            "GitHub account changed. No further request was sent.",
        )
    };
    let token = match &account {
        Connection::Bound(account) => {
            if expected_login.is_some_and(|expected| !expected.eq_ignore_ascii_case(&account.login))
            {
                return Err(changed());
            }
            match credential::token(account, authorize) {
                Ok(token) => Some(token),
                Err(error)
                    if name == "auth.status"
                        && !required
                        && error.code == "github_auth_required" =>
                {
                    return Ok(Reply::Receipt(
                        json!({"connected":false,"reason":"expired"}),
                    ))
                }
                Err(error) => return Err(error),
            }
        }
        Connection::Disconnected => None,
        Connection::Missing(token) => token.clone(),
    };
    if let Some(receipt) = access(name, input, token.as_deref(), required)? {
        return Ok(Reply::Receipt(receipt));
    }
    let gate = || {
        authorize()?;
        if current()? != account {
            return Err(changed());
        }
        Ok(())
    };
    let client = api::GitHub::new(token.as_deref(), &gate, name, input)?;
    let mut params = input.clone();
    if matches!(name, "auth.status" | "checks") {
        if let Some(args) = params.as_object_mut() {
            args.remove("requireAuthentication");
        }
    }
    let result = (|| match name {
        "search" | "read" => {
            let url = approved["resource"]
                .as_str()
                .ok_or_else(|| api::invalid("Missing GitHub resource"))?;
            let path = url
                .strip_prefix(API_ROOT)
                .filter(|path| path.starts_with('/'))
                .ok_or_else(|| api::invalid("Invalid GitHub resource"))?;
            let limit = if input.get("url").is_some() {
                8 * 1024 * 1024
            } else {
                2 * 1024 * 1024
            };
            let mut result = fetch(&client, path, limit, token.as_deref())?;
            if let Some(path) = approved["readme"].as_str() {
                match fetch(&client, path, 8 * 1024 * 1024, token.as_deref()) {
                    Ok(mut extra) => result["readme"] = extra["body"].take(),
                    Err(error) if error.http_status == Some(404) => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(Reply::Projection(result))
        }
        "auth.status" => {
            input_object(&params, &[])?;
            match client.login() {
                Ok(login) if matches!(&account,Connection::Bound(a) if !a.login.eq_ignore_ascii_case(&login)) => {
                    Err(changed())
                }
                Ok(login) => Ok(Reply::Receipt(json!({"connected":true,"login":login}))),
                Err(e) if !required && e.http_status == Some(401) => Ok(Reply::Receipt(
                    json!({"connected":false,"reason":"expired"}),
                )),
                Err(e) => Err(e),
            }
        }
        "checks" => ci::checks(&client, &params).map(Reply::Receipt),
        "actions.logs" => ci::logs(&client, input).map(Reply::Receipt),
        _ => mutations::submit(&client, name, input).map(Reply::Receipt),
    })();
    result.map_err(classify)
}

fn classify(mut e: ToolError) -> ToolError {
    let (code, advice) = match e.http_status {
        Some(401) => ("github_auth_required", "Reconnect GitHub."),
        Some(403 | 429) if e.message.contains("rate limit") || e.http_status == Some(429) => {
            ("github_rate_limited", "GitHub's rate limit was reached.")
        }
        Some(403) => (
            "github_access_denied",
            "Check repository access or SSO policy.",
        ),
        Some(404) => (
            "github_not_found_or_private",
            "Check the URL or repository access.",
        ),
        _ => return e,
    };
    e.code = code;
    e.message = format!("{} {advice}", e.message);
    e
}

fn fetch(
    client: &api::GitHub<'_>,
    path: &str,
    limit: usize,
    token: Option<&str>,
) -> ToolResult<Value> {
    let response = client.request(reqwest::Method::GET, path, None)?;
    let headers = response
        .headers()
        .iter()
        .filter(|(k, _)| k.as_str().starts_with("x-ratelimit-"))
        .filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_owned())))
        .collect();
    let next = response
        .headers()
        .get("link")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("rel=\"next\""));
    let mut bytes = vec![];
    let malformed = || {
        ToolError::new(
            "github_response_invalid",
            "Invalid or oversized GitHub resource",
        )
    };
    response
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| malformed())?;
    if bytes.len() > limit {
        return Err(malformed());
    }
    let mut body: Value = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    scrub(&mut body, token);
    Ok(
        json!({"sourceUrl":format!("{API_ROOT}{path}"),"rateLimit":rate_limit(&headers),"link":if next {"rel=\"next\""}else{""},"body":body}),
    )
}

fn scrub(data: &mut Value, token: Option<&str>) {
    match data {
        Value::Array(items) => items.iter_mut().for_each(|v| scrub(v, token)),
        Value::Object(map) => {
            map.retain(|key, value| {
                !key.eq_ignore_ascii_case("authorization")
                    && !(key == "download_url"
                        && value.as_str().is_some_and(|url| url.contains('?')))
            });
            map.values_mut().for_each(|v| scrub(v, token));
        }
        Value::String(s) if token.is_some_and(|secret| s.contains(secret)) => {
            *s = "[redacted]".into()
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;

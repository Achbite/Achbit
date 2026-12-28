//! Fixed-origin, bounded GitHub operations. Never follow a redirect with credentials.
use super::*;
use reqwest::{
    blocking::{Client, Response},
    Method,
};
use std::{
    io::Read,
    time::{Duration, Instant},
};

pub(super) fn invalid(reason: &str) -> ToolError {
    ToolError::new("tool_input_invalid", reason)
}

pub(super) fn repository(input: &Value) -> ToolResult<&str> {
    let repo = input["repository"].as_str().unwrap_or_default();
    if repo.len() > 256
        || repo.split('/').count() != 2
        || repo.split('/').any(|s| {
            matches!(s, "" | "." | "..")
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
    {
        return Err(invalid("Use a repository in owner/name form"));
    }
    Ok(repo)
}

pub(super) fn sha(input: &Value) -> ToolResult<&str> {
    input
        .as_str()
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| invalid("Expected a full commit SHA"))
}

pub(super) fn number(input: &Value) -> ToolResult<u64> {
    input
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or_else(|| invalid("A positive integer is required"))
}

pub(super) fn flag(value: Option<&Value>) -> ToolResult<bool> {
    value.map_or(Ok(false), |v| {
        v.as_bool().ok_or_else(|| invalid("Expected a boolean"))
    })
}

pub(super) fn auth_required() -> ToolError {
    ToolError::new(
        "github_auth_required",
        "Connect or reconnect GitHub to continue.",
    )
}

pub(super) fn unknown() -> ToolError {
    ToolError::new("github_write_unconfirmed", "The write may have taken effect. Inspect the remote state before any further action; do not replay it.")
}

pub(super) trait Api {
    fn send(&self, method: Method, path: &str, body: Option<Value>) -> ToolResult<Value>;
    fn get(&self, path: &str) -> ToolResult<Value> {
        self.send(Method::GET, path, None)
    }
    fn login(&self) -> ToolResult<String> {
        self.get("/user")?["login"]
            .as_str()
            .filter(|s| crate::github_account::valid_login(s))
            .map(str::to_owned)
            .ok_or_else(|| ToolError::new("github_response_invalid", "Missing verified login"))
    }
}

pub(super) struct GitHub<'a> {
    client: Client,
    token: Option<&'a str>,
    deadline: Instant,
    authorize: &'a dyn Fn() -> ToolResult<()>,
    permit: WritePermit,
}

struct WritePermit {
    target: Option<(Method, String)>,
    sent: std::cell::Cell<bool>,
}

impl WritePermit {
    fn approved(name: &str, input: &Value) -> ToolResult<Self> {
        let target = match name {
            "issue.create" | "pr.create" | "issue.update" | "pr.update" | "comment"
            | "pr.review" | "pr.merge" => {
                let repo = repository(input)?;
                let endpoint = if name.starts_with("pr.") {
                    "pulls"
                } else {
                    "issues"
                };
                let base = format!("/repos/{repo}/{endpoint}");
                Some(match name {
                    "issue.create" | "pr.create" => (Method::POST, base),
                    _ => {
                        let resource = format!("{base}/{}", number(&input["number"])?);
                        match name {
                            "comment" => (Method::POST, format!("{resource}/comments")),
                            "pr.review" => (Method::POST, format!("{resource}/reviews")),
                            "pr.merge" => (Method::PUT, format!("{resource}/merge")),
                            _ => (Method::PATCH, resource),
                        }
                    }
                })
            }
            _ => None,
        };
        Ok(Self {
            target,
            sent: std::cell::Cell::new(false),
        })
    }

    fn consume(&self, method: &Method, path: &str) -> ToolResult<()> {
        if self.sent.get() || !matches!(&self.target,Some((m,p)) if method==m && path==p) {
            return Err(ToolError::new(
                "github_write_denied",
                "GitHub write was not approved or was already attempted",
            ));
        }
        self.sent.set(true);
        Ok(())
    }
}

impl<'a> GitHub<'a> {
    pub(super) fn new(
        token: Option<&'a str>,
        authorize: &'a dyn Fn() -> ToolResult<()>,
        name: &str,
        input: &Value,
    ) -> ToolResult<Self> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .user_agent("Achbit-first-party-tools")
            .build()
            .map_err(|_| ToolError::new("network_client_failed", "Cannot initialize GitHub API"))?;
        Ok(Self {
            client,
            token,
            authorize,
            permit: WritePermit::approved(name, input)?,
            deadline: Instant::now() + Duration::from_secs(44),
        })
    }
    fn timeout(&self) -> ToolResult<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .map(|d| d.min(Duration::from_secs(20)))
            .ok_or_else(|| ToolError::new("github_timeout", "GitHub request deadline reached"))
    }
    pub(super) fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> ToolResult<Response> {
        let read = method == Method::GET;
        if !read {
            self.permit.consume(&method, path)?;
        }
        let mut request = self
            .client
            .request(method, format!("{API_ROOT}{path}"))
            .timeout(self.timeout()?);
        for (key, value) in github_headers(self.token)? {
            request = request.header(key, value);
        }
        if let Some(data) = body {
            request = request.json(&data);
        }
        (self.authorize)()?;
        let response = request
            .send()
            .map_err(|_| if read { network_error() } else { unknown() })?;
        let status = response.status();
        if status.is_success() || (read && status.as_u16() == 302 && path.ends_with("/logs")) {
            return Ok(response);
        }
        if !read && (status.is_server_error() || status.as_u16() == 408) {
            return Err(unknown());
        }
        // Never let an already dispatched write enter the connection retry path.
        if !read && status.as_u16() == 401 {
            return Err(ToolError::new("github_write_denied", "GitHub rejected the write (401). Verify account and remote state before proceeding."));
        }
        let limited = response
            .headers()
            .get("x-ratelimit-remaining")
            .is_some_and(|v| v == "0")
            || response.headers().contains_key("retry-after");
        let mut message = format!("GitHub HTTP {status}");
        if limited {
            message.push_str(" (rate limit)");
        }
        let mut error = ToolError::new("github_request_failed", message);
        error.http_status = Some(status.as_u16());
        Err(error)
    }
    pub(super) fn download_log(&self, url: reqwest::Url) -> ToolResult<Response> {
        // Separate request, no bearer header, no URL in diagnostics or results.
        (self.authorize)()?;
        self.client
            .get(url)
            .timeout(self.timeout()?)
            .send()
            .and_then(Response::error_for_status)
            .map_err(|_| network_error())
    }
}

fn network_error() -> ToolError {
    ToolError::new("network_request_failed", "GitHub response unavailable")
}

impl Api for GitHub<'_> {
    fn send(&self, method: Method, path: &str, body: Option<Value>) -> ToolResult<Value> {
        let read = method == Method::GET;
        let response = self.request(method, path, body)?;
        let status = response.status().as_u16();
        let mut bytes = vec![];
        let limit = 4 * 1024 * 1024;
        let failure = || {
            if read {
                ToolError::new(
                    "github_response_invalid",
                    "Invalid or oversized GitHub response",
                )
            } else {
                unknown()
            }
        };
        response
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| failure())?;
        if bytes.len() as u64 > limit {
            return Err(failure());
        }
        let mut value: Value = serde_json::from_slice(&bytes).map_err(|_| failure())?;
        if !value.is_object() {
            return Err(failure());
        }
        if !read {
            value["httpStatus"] = json!(status);
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_expected_method_and_target_can_spend_a_write_once() {
        let args = json!({"repository":"team/repo","number":7});
        let permit = WritePermit::approved("pr.review", &args).unwrap();
        let target = "/repos/team/repo/pulls/7/reviews";
        assert!(permit.consume(&Method::PATCH, target).is_err());
        assert!(permit
            .consume(&Method::POST, "/repos/team/repo/pulls/6/reviews")
            .is_err());
        assert!(permit.consume(&Method::POST, target).is_ok());
        assert!(permit.consume(&Method::POST, target).is_err());
        assert!(WritePermit::approved("read", &args)
            .unwrap()
            .consume(&Method::POST, target)
            .is_err());
    }
}

//! Shared native HTTP tool ABI. No dependencies on Host storage or credentials.
use crate::protocol::{ToolError, ToolResult};
use reqwest::blocking::Client;
use reqwest::header::{HeaderName, HeaderValue, USER_AGENT};

use std::collections::BTreeMap;
use std::io::Read;
use std::time::Duration;

const MAX_HTTP_ERROR_BYTES: usize = 8 * 1024;

pub(crate) struct HttpResponse {
    pub(crate) body: Vec<u8>,
    pub(crate) final_url: String,
    // Used by the GitHub provider for rate limits, ignored by standalone arXiv.
    #[allow(dead_code)]
    pub(crate) headers: BTreeMap<String, String>,
}

pub(crate) fn http_get(
    url: reqwest::Url,
    max_bytes: usize,
    headers: Vec<(HeaderName, HeaderValue)>,
) -> ToolResult<HttpResponse> {
    let client = Client::builder()
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|error| ToolError::new("network_client_failed", error.to_string()))?;
    let mut request = client
        .get(url)
        .header(USER_AGENT, "Achbit-first-party-tools/0.5");
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let response = request
        .send()
        .map_err(|error| ToolError::new("network_request_failed", error.to_string()))?;
    let status = response.status();
    let final_url = response.url().to_string();
    let response_headers = response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_ascii_lowercase(), value.to_string()))
        })
        .collect::<BTreeMap<_, _>>();
    let read_limit = if status.is_success() {
        max_bytes
    } else {
        MAX_HTTP_ERROR_BYTES
    };
    let mut body = Vec::new();
    response
        .take(read_limit.saturating_add(1) as u64)
        .read_to_end(&mut body)
        .map_err(|error| ToolError::new("network_response_read_failed", error.to_string()))?;
    if !status.is_success() {
        body.truncate(read_limit);
        let detail = String::from_utf8_lossy(&body);
        let mut error = ToolError::new(
            "network_response_failed",
            format!("HTTP {} from {final_url}: {detail}", status.as_u16()),
        );
        error.http_status = Some(status.as_u16());
        return Err(error);
    }
    if body.len() > max_bytes {
        return Err(ToolError::new(
            "network_response_too_large",
            format!("response from {final_url} exceeds {max_bytes} bytes"),
        ));
    }
    Ok(HttpResponse {
        body,
        final_url,
        headers: response_headers,
    })
}

pub(crate) fn response_text(response: &HttpResponse) -> ToolResult<&str> {
    std::str::from_utf8(&response.body)
        .map_err(|error| ToolError::new("network_response_encoding_invalid", error.to_string()))
}

use serde_json::{json, Value};

const PROVIDER_ERROR_BODY_LIMIT: usize = 16 * 1024;
const PROVIDER_ERROR_MESSAGE_LIMIT: usize = 512;

pub(super) async fn read_provider_http_failure(
    response: &mut reqwest::Response,
    status: u16,
    archive: &mut achbit_kernel_runtime::execution_archive::ExecutionArchive,
    secret: Option<&str>,
) -> std::io::Result<Value> {
    let advice = crate::provider_transport::RetryAdvice::http(response.headers());
    let mut body = Vec::new();
    let mut body_error = None;
    while body.len() < PROVIDER_ERROR_BODY_LIMIT {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                archive.bytes("response.chunk", &chunk)?;
                let remaining = PROVIDER_ERROR_BODY_LIMIT - body.len();
                body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            }
            Ok(None) => break,
            Err(error) => {
                body_error = Some(crate::provider_transport::network_failure(
                    error,
                    "errorBody",
                    secret,
                ));
                break;
            }
        }
    }
    archive.record(
        "response.error-body.read",
        json!({
            "retainedBytes": body.len(), "readLimitBytes": PROVIDER_ERROR_BODY_LIMIT,
            "limitReached": body.len() == PROVIDER_ERROR_BODY_LIMIT,
        }),
    )?;
    let mut failure = provider_http_failure(status, &body, Some(&advice), secret);
    if let Some(error) = body_error {
        failure["diagnostics"]["causes"] = error["diagnostics"]["causes"].clone();
        failure = crate::provider_transport::secondary_failure(
            failure,
            error["code"].as_str().expect("network failure code"),
            error["message"]
                .as_str()
                .expect("network failure message")
                .to_owned(),
        );
    }
    Ok(failure)
}

pub(super) fn provider_http_failure(
    status: u16,
    body: &[u8],
    advice: Option<&crate::provider_transport::RetryAdvice>,
    secret: Option<&str>,
) -> Value {
    let value = serde_json::from_slice::<Value>(body).ok();
    let error = value.as_ref().map(|value| {
        value
            .get("error")
            .filter(|error| !error.is_null())
            .unwrap_or(value)
    });
    let detail = error
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .filter(|message| !message.trim().is_empty())
        .map(|message| {
            message
                .chars()
                .filter(|character| !character.is_control() || character.is_whitespace())
                .take(PROVIDER_ERROR_MESSAGE_LIMIT)
                .collect::<String>()
        });
    let message = match detail {
        Some(detail) => format!("Provider returned HTTP {status}: {detail}"),
        None => format!("Provider returned HTTP {status}."),
    };
    let mut failure = crate::provider_transport::upstream_failure(
        "provider_http_failed",
        &message,
        error.unwrap_or(&Value::Null),
        None,
        secret,
    );
    failure["diagnostics"]["providerError"]["httpStatus"] = json!(status);
    advice
        .unwrap_or(&Default::default())
        .apply(&mut failure, secret);
    failure
}

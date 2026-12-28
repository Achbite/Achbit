//! Pure projections over the Host's bounded GitHub response.
use crate::{
    input_object, limit_text, now_millis, optional_string, optional_u64, required_string,
    ToolError, ToolResult,
};
use base64::Engine as _;
use serde_json::{json, Value};
mod resources;

pub(crate) fn project(name: &str, input: &Value, response: &Value) -> ToolResult<Value> {
    let mut params = input.clone();
    if let Some(object) = params.as_object_mut() {
        object.remove("requireAuthentication");
    }
    match name {
        "search" => search(&params, response),
        "read" if params.get("url").is_some() => resources::read(&params, response),
        "read" => read(&params, response),
        _ => Err(ToolError::new("tool_not_found", "Unexpected projection")),
    }
}

fn search(input: &Value, response: &Value) -> ToolResult<Value> {
    let object = input_object(input, &["query", "kind", "page", "limit"])?;
    let query = required_string(object, "query")?;
    let kind = optional_string(object, "kind")?.unwrap_or_else(|| "repositories".to_string());

    let page = optional_u64(object, "page", 1, 1, 100)?;
    let limit = optional_u64(object, "limit", 10, 1, 30)?;
    let body = &response["body"];
    let items = body.get("items").and_then(Value::as_array).ok_or_else(|| {
        ToolError::new("github_response_invalid", "search response requires items")
    })?;
    let results = items
        .iter()
        .take(limit as usize)
        .map(|item| search_result(&kind, item))
        .collect::<ToolResult<Vec<_>>>()?;
    let total_count = body
        .get("total_count")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            ToolError::new(
                "github_response_invalid",
                "search response requires total_count",
            )
        })?;
    let incomplete = body
        .get("incomplete_results")
        .and_then(Value::as_bool)
        .ok_or_else(|| {
            ToolError::new(
                "github_response_invalid",
                "search response requires incomplete_results",
            )
        })?;
    Ok(json!({
        "backendId": "github",
        "query": query,
        "kind": kind,
        "page": page,
        "nextPage": next_page(response, page, 100),
        "totalCount": total_count,
        "incomplete": incomplete,
        "results": results,
        "retrievedAtMs": now_millis()?,
        "sourceUrl": response["sourceUrl"],
        "rateLimit": response["rateLimit"]
    }))
}

fn read(input: &Value, response: &Value) -> ToolResult<Value> {
    let object = input_object(input, &["repository", "path", "ref", "maxBytes"])?;
    let repository = required_string(object, "repository")?;
    let path = optional_string(object, "path")?.unwrap_or_else(|| ".".to_string());
    let reference = optional_string(object, "ref")?;
    let max_bytes = optional_u64(object, "maxBytes", 262_144, 1_024, 262_144)? as usize;
    let body = &response["body"];
    let mut output = json!({
        "sourceId": format!("github:{repository}:{path}"),
        "backendId": "github",
        "repository": repository,
        "path": path,
        "ref": reference,
        "retrievedAtMs": now_millis()?,
        "sourceUrl": response["sourceUrl"],
        "rateLimit": response["rateLimit"]
    });
    if let Some(entries) = body.as_array() {
        output["type"] = json!("directory");
        output["entries"] = Value::Array(
            entries
                .iter()
                .map(directory_entry)
                .collect::<ToolResult<Vec<_>>>()?,
        );
        return Ok(output);
    }
    let record = body.as_object().ok_or_else(|| {
        ToolError::new(
            "github_response_invalid",
            "contents response has an unsupported shape",
        )
    })?;
    let kind = record.get("type").and_then(Value::as_str).ok_or_else(|| {
        ToolError::new("github_response_invalid", "contents response requires type")
    })?;
    if kind != "file" {
        return Err(ToolError::new(
            "github_content_type_unsupported",
            format!("GitHub contents response type {kind} is not a directory or file"),
        ));
    }
    output["type"] = json!(kind);
    for (source, target) in [("sha", "sha"), ("html_url", "htmlUrl")] {
        if let Some(value) = record.get(source).and_then(Value::as_str) {
            output[target] = json!(value);
        }
    }
    if let Some(url) = stable_download_url(record.get("download_url")) {
        output["downloadUrl"] = json!(url);
    }
    if let Some(size) = record.get("size").and_then(Value::as_u64) {
        output["sizeBytes"] = json!(size);
    }
    let text = decode_file_content(body)?;
    let (content, truncated) = limit_text(&text, max_bytes);
    output["content"] = json!(content);
    output["truncated"] = json!(truncated);
    Ok(output)
}

fn decode_file_content(record: &Value) -> ToolResult<String> {
    if record["encoding"] != "base64" {
        return Err(ToolError::new(
            "github_content_encoding_unsupported",
            "GitHub file content is not base64 encoded",
        ));
    }
    let content = record["content"].as_str().ok_or_else(|| {
        ToolError::new(
            "github_response_invalid",
            "GitHub file response requires content",
        )
    })?;
    let compact = content.split_ascii_whitespace().collect::<String>();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(compact)
        .map_err(|error| ToolError::new("github_content_invalid", error.to_string()))?;
    String::from_utf8(decoded)
        .map_err(|_| ToolError::new("github_content_not_utf8", "GitHub file is not UTF-8 text"))
}

fn next_page(response: &Value, page: u64, maximum: u64) -> Option<u64> {
    (page < maximum
        && response["link"]
            .as_str()
            .is_some_and(|links| links.contains("rel=\"next\"")))
    .then_some(page + 1)
}

fn search_result(kind: &str, item: &Value) -> ToolResult<Value> {
    let object = item.as_object().ok_or_else(|| {
        ToolError::new("github_response_invalid", "search item must be an object")
    })?;
    let source_url = item
        .get("html_url")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ToolError::new("github_response_invalid", "search item requires html_url")
        })?;
    let (title, repository, path, snippet, updated_at) = match kind {
        "repositories" => (
            response_required_string(object, "full_name")?,
            Some(response_required_string(object, "full_name")?),
            None,
            item.get("description")
                .and_then(Value::as_str)
                .map(str::to_string),
            item.get("updated_at")
                .and_then(Value::as_str)
                .map(str::to_string),
        ),
        "code" => (
            response_required_string(object, "name")?,
            Some(
                item.get("repository")
                    .and_then(|value| value.get("full_name"))
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        ToolError::new(
                            "github_response_invalid",
                            "code result requires repository.full_name",
                        )
                    })?
                    .to_string(),
            ),
            Some(response_required_string(object, "path")?),
            Some(response_required_string(object, "path")?),
            None,
        ),
        "issues" => (
            response_required_string(object, "title")?,
            Some(repository_from_api_url(&response_required_string(
                object,
                "repository_url",
            )?)?),
            None,
            item.get("body").and_then(Value::as_str).map(str::to_string),
            item.get("updated_at")
                .and_then(Value::as_str)
                .map(str::to_string),
        ),
        _ => {
            return Err(ToolError::new(
                "github_response_invalid",
                "unsupported result kind",
            ))
        }
    };
    let snippet = snippet.map(|value| limit_text(&value, 4_096).0.to_string());
    Ok(json!({
        "sourceId": source_url,
        "backendId": "github",
        "title": title,
        "url": source_url,
        "repository": repository,
        "path": path,
        "snippet": snippet,
        "updatedAt": updated_at
    }))
}

fn repository_from_api_url(url: &str) -> ToolResult<String> {
    let parts = url.trim_end_matches('/').split('/').collect::<Vec<_>>();
    if parts.len() < 2 || parts[parts.len() - 2].is_empty() || parts[parts.len() - 1].is_empty() {
        return Err(ToolError::new(
            "github_response_invalid",
            "issue result repository_url is invalid",
        ));
    }
    Ok(format!(
        "{}/{}",
        parts[parts.len() - 2],
        parts[parts.len() - 1]
    ))
}

fn directory_entry(item: &Value) -> ToolResult<Value> {
    let object = item.as_object().ok_or_else(|| {
        ToolError::new(
            "github_response_invalid",
            "directory entry must be an object",
        )
    })?;
    Ok(json!({
        "name": response_required_string(object, "name")?,
        "path": response_required_string(object, "path")?,
        "type": response_required_string(object, "type")?,
        "sizeBytes": object.get("size").and_then(Value::as_u64),
        "sha": object.get("sha").and_then(Value::as_str),
        "htmlUrl": object.get("html_url").and_then(Value::as_str),
        "downloadUrl": stable_download_url(object.get("download_url"))
    }))
}

fn stable_download_url(value: Option<&Value>) -> Option<&str> {
    let source = value?.as_str()?;
    let parsed = url::Url::parse(source).ok()?;
    (parsed.scheme() == "https"
        && parsed.query().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none())
    .then_some(source)
}

fn response_required_string(
    object: &serde_json::Map<String, Value>,
    field: &str,
) -> ToolResult<String> {
    object
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            ToolError::new(
                "github_response_invalid",
                format!("GitHub response requires {field}"),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_continuations_respect_upstream_and_tool_page_limits() {
        let mut response = json!({});
        assert_eq!(next_page(&response, 1, 100), None);
        response["link"] = json!("<https://api.github.com/items?page=2>; rel=\"next\"");
        assert_eq!(next_page(&response, 1, 100), Some(2));
        assert_eq!(next_page(&response, 100, 100), None);
    }

    #[test]
    fn file_reads_decode_wrapped_text_and_report_distinct_failures() {
        assert_eq!(
            decode_file_content(&json!({"encoding":"base64", "content":"5L2g\n5aW9"})).unwrap(),
            "你好"
        );
        for (record, error) in [
            (
                json!({"encoding":"none"}),
                "github_content_encoding_unsupported",
            ),
            (json!({"encoding":"base64"}), "github_response_invalid"),
            (
                json!({"encoding":"base64", "content":"!"}),
                "github_content_invalid",
            ),
            (
                json!({"encoding":"base64", "content":"/w=="}),
                "github_content_not_utf8",
            ),
        ] {
            assert_eq!(decode_file_content(&record).unwrap_err().code, error);
        }
    }

    #[test]
    fn repository_search_result_requires_github_identity_fields() {
        let error = search_result(
            "repositories",
            &json!({ "html_url": "https://github.com/achbit/project" }),
        )
        .expect_err("missing full_name must remain an upstream response error");
        assert_eq!(error.code, "github_response_invalid");
        assert!(error.message.contains("full_name"));
    }
}

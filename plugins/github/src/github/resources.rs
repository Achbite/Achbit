use super::*;
use crate::github_plan::{parse_link, Resource};

fn project(source: &Value, keys: &[&str]) -> ToolResult<Value> {
    let obj = source
        .as_object()
        .ok_or_else(|| ToolError::new("github_response_invalid", "Expected a resource object"))?;
    let mut output = json!({});
    for key in keys {
        if let Some(value) = obj.get(*key) {
            output[*key] = value.clone();
        }
    }
    if let Some(login) = source.pointer("/user/login").and_then(Value::as_str) {
        output["author"] = json!(login);
    }
    Ok(output)
}

fn include_text(out: &mut Value, key: &str, text: &str, budget: usize) {
    let (body, truncated) = limit_text(text, budget);
    out[key] = json!(body);
    if truncated {
        out[format!("{key}Truncated")] = json!(true);
    }
}

fn overview(kind: &Resource, response: &Value, budget: usize) -> ToolResult<Value> {
    let record = &response["body"];
    if record["html_url"].as_str().is_none() {
        return Err(ToolError::new(
            "github_response_invalid",
            "Missing resource HTML URL",
        ));
    }
    let mut data = project(
        record,
        &[
            "html_url",
            "full_name",
            "description",
            "default_branch",
            "private",
            "language",
            "number",
            "title",
            "state",
            "draft",
            "merged",
            "updated_at",
            "comments",
            "review_comments",
            "commits",
            "changed_files",
            "additions",
            "deletions",
        ],
    )?;
    if let Some(body) = record["body"].as_str() {
        include_text(&mut data, "body", body, budget);
    }
    if matches!(kind, Resource::Pull(_)) {
        if let Some(private) = record
            .pointer("/base/repo/private")
            .and_then(Value::as_bool)
        {
            data["repositoryPrivate"] = json!(private);
        }
        for branch in ["head", "base"] {
            data[branch] = project(&record[branch], &["label", "ref", "sha"])?;
        }
    }
    if matches!(kind, Resource::Repository) {
        if response["readme"].is_null() {
            data["readme"] = Value::Null;
        } else {
            let readme = &response["readme"];
            let text = decode_file_content(readme)?;
            include_text(&mut data, "readme", &text, budget);
            data["readmeUrl"] = readme["html_url"].clone();
        }
    }
    Ok(data)
}

pub(super) fn read(input: &Value, response: &Value) -> ToolResult<Value> {
    let obj = input_object(input, &["url", "part", "page", "limit", "maxBytes"])?;
    let url = required_string(obj, "url")?;
    let (repo, kind) = parse_link(&url)?;
    let part = optional_string(obj, "part")?.unwrap_or_else(|| "overview".to_owned());
    let budget = optional_u64(obj, "maxBytes", 16_384, 1_024, 262_144)? as usize;
    let page = optional_u64(obj, "page", 1, 1, 10000)?;
    let _limit = optional_u64(obj, "limit", 15, 1, 30)?;

    let source = match kind {
        Resource::Repository => format!("https://github.com/{repo}"),
        Resource::Issue(n) => format!("https://github.com/{repo}/issues/{n}"),
        Resource::Pull(n) => format!("https://github.com/{repo}/pull/{n}"),
    };
    if part == "overview" {
        let data = overview(&kind, response, budget)?;
        return Ok(
            json!({"backendId":"github","repository":repo,"sourceUrl":source,"resource":data,
            "retrievedAtMs":now_millis()?,"rateLimit":response["rateLimit"]}),
        );
    }
    if matches!(kind, Resource::Repository) && part == "files" {
        return super::read(&json!({"repository":repo}), response);
    }
    let items = &response["body"];
    let items = items.as_array().ok_or_else(|| {
        ToolError::new(
            "github_response_invalid",
            "Expected a paginated resource array",
        )
    })?;
    let mut entries = Vec::new();
    // Divide the page text budget between entries; callers can request smaller pages.
    let entry_budget = budget / items.len().max(1);
    for item in items {
        let mut entry = project(
            item,
            &[
                "id",
                "html_url",
                "filename",
                "previous_filename",
                "status",
                "state",
                "path",
                "line",
                "start_line",
                "commit_id",
                "sha",
                "additions",
                "deletions",
                "changes",
                "created_at",
                "submitted_at",
            ],
        )?;
        for key in ["body", "patch"] {
            if let Some(text) = item[key].as_str() {
                include_text(&mut entry, key, text, entry_budget);
            }
        }
        if part == "files" {
            entry["patchAvailable"] = json!(item["patch"].is_string());
        }
        entries.push(entry);
    }
    Ok(
        json!({"backendId":"github","repository":repo,"sourceUrl":source,"part":part,"entries":entries,
        "page":page,"nextPage":next_page(response, page, 10000),"retrievedAtMs":now_millis()?,"rateLimit":response["rateLimit"]}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn routes_only_supported_github_resources() {
        assert_eq!(
            parse_link("https://github.com/team/project/pull/14/files#diff-x").unwrap(),
            ("team/project".into(), Resource::Pull(14))
        );
        assert_eq!(
            parse_link("https://github.com/team/project/issues/7")
                .unwrap()
                .1,
            Resource::Issue(7)
        );
        assert!(parse_link("https://example.org/team/project").is_err());
        assert!(parse_link("https://github.com/team/project/pull/0").is_err());
        assert!(stable_download_url(Some(&json!(
            "https://raw.githubusercontent.com/team/file?token=private"
        )))
        .is_none());
    }
}

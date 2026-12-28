//! Pure, credential-free interpretation of a single approved GitHub operation.
//! The Host constructs this plan again from the original approved arguments.
use crate::{input_object, optional_string, optional_u64, required_string, ToolError, ToolResult};
use serde_json::{json, Value};
use url::Url;

pub(crate) const API_ROOT: &str = "https://api.github.com";
#[derive(Debug, PartialEq)]
pub(crate) enum Resource {
    Repository,
    Issue(u64),
    Pull(u64),
}

fn invalid() -> ToolError {
    ToolError::new(
        "tool_input_invalid",
        "Use a github.com repository, issue or pull request URL",
    )
}

pub(crate) fn parse_link(input: &str) -> ToolResult<(String, Resource)> {
    let url = Url::parse(input).map_err(|_| invalid())?;
    if url.scheme() != "https"
        || !matches!(url.host_str(), Some("github.com" | "www.github.com"))
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    let parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
    let [owner, name, tail @ ..] = parts.as_slice() else {
        return Err(invalid());
    };
    let name = name.strip_suffix(".git").unwrap_or(name);
    for segment in [*owner, name] {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || !segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err(invalid());
        }
    }
    let number = |s: &str| s.parse::<u64>().ok().filter(|n| *n > 0).ok_or_else(invalid);
    let kind = match tail {
        [] => Resource::Repository,
        ["issues", n] => Resource::Issue(number(n)?),
        ["pull", n] | ["pull", n, "files" | "commits"] => Resource::Pull(number(n)?),
        _ => return Err(invalid()),
    };
    Ok((format!("{owner}/{name}"), kind))
}

fn search(input: &Value) -> ToolResult<Url> {
    let object = input_object(input, &["query", "kind", "page", "limit"])?;
    let query = required_string(object, "query")?;
    let kind = optional_string(object, "kind")?.unwrap_or_else(|| "repositories".to_string());
    let endpoint = match kind.as_str() {
        "repositories" | "code" | "issues" => kind.as_str(),
        _ => {
            return Err(ToolError::new(
                "tool_input_invalid",
                "kind must be repositories, code, or issues",
            ))
        }
    };
    let page = optional_u64(object, "page", 1, 1, 100)?;
    let limit = optional_u64(object, "limit", 10, 1, 30)?;
    let mut url = Url::parse(&format!("{API_ROOT}/search/{endpoint}"))
        .map_err(|error| ToolError::new("github_url_invalid", error.to_string()))?;
    url.query_pairs_mut()
        .append_pair("q", &query)
        .append_pair("page", &page.to_string())
        .append_pair("per_page", &limit.to_string());
    Ok(url)
}

fn contents(input: &Value) -> ToolResult<Url> {
    let object = input_object(input, &["repository", "path", "ref", "maxBytes"])?;
    let repository = required_string(object, "repository")?;
    let mut repository_parts = repository.split('/');
    let owner = repository_parts.next().unwrap_or_default();
    let name = repository_parts.next().unwrap_or_default();
    if [owner, name].into_iter().any(|s| {
        matches!(s, "" | "." | "..")
            || !s
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    }) || repository_parts.next().is_some()
    {
        return Err(ToolError::new(
            "tool_input_invalid",
            "repository must use owner/name form",
        ));
    }
    let path = optional_string(object, "path")?.unwrap_or_else(|| ".".to_string());
    if path.starts_with('/') || path.split('/').any(|segment| segment == "..") {
        return Err(ToolError::new(
            "tool_input_invalid",
            "path must be repository-relative",
        ));
    }
    let reference = optional_string(object, "ref")?;
    let _max_bytes = optional_u64(object, "maxBytes", 262_144, 1_024, 262_144)? as usize;
    let mut url = Url::parse(API_ROOT)
        .map_err(|error| ToolError::new("github_url_invalid", error.to_string()))?;
    {
        let mut segments = url.path_segments_mut().map_err(|_| {
            ToolError::new("github_url_invalid", "GitHub API root is not hierarchical")
        })?;
        segments.extend(["repos", owner, name, "contents"]);
        if path != "." {
            segments.extend(
                path.split('/')
                    .filter(|segment| !segment.is_empty() && *segment != "."),
            );
        }
    }
    if let Some(reference) = reference.as_deref() {
        url.query_pairs_mut().append_pair("ref", reference);
    }
    Ok(url)
}

fn resource(input: &Value) -> ToolResult<(Url, Option<String>)> {
    let obj = input_object(input, &["url", "part", "page", "limit", "maxBytes"])?;
    let url = required_string(obj, "url")?;
    let (repo, kind) = parse_link(&url)?;
    let part = optional_string(obj, "part")?.unwrap_or_else(|| "overview".to_owned());
    let _budget = optional_u64(obj, "maxBytes", 16_384, 1_024, 262_144)? as usize;
    let page = optional_u64(obj, "page", 1, 1, 10000)?;
    let limit = optional_u64(obj, "limit", 15, 1, 30)?;
    let base = format!("/repos/{repo}");

    let mut readme = None;
    let path = match (&kind, part.as_str()) {
        (Resource::Repository, "overview") => {
            readme = Some(format!("{base}/readme"));
            base
        }
        (Resource::Issue(n), "overview") => format!("{base}/issues/{n}"),
        (Resource::Pull(n), "overview") => format!("{base}/pulls/{n}"),
        (Resource::Repository, "files") => {
            return Ok((contents(&json!({"repository":repo}))?, None))
        }
        (Resource::Issue(n) | Resource::Pull(n), "comments") => {
            format!("{base}/issues/{n}/comments")
        }
        (Resource::Pull(n), "files") => format!("{base}/pulls/{n}/files"),
        (Resource::Pull(n), "reviews") => format!("{base}/pulls/{n}/reviews"),
        (Resource::Pull(n), "reviewComments") => format!("{base}/pulls/{n}/comments"),
        _ => {
            return Err(ToolError::new(
                "tool_input_invalid",
                "This resource does not have the requested part",
            ))
        }
    };

    let mut url = Url::parse(&format!("{API_ROOT}{path}")).map_err(|_| invalid())?;
    if part != "overview" {
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("per_page", &limit.to_string());
    }
    Ok((url, readme))
}

pub(crate) fn plan(name: &str, input: &Value) -> ToolResult<Value> {
    let mut params = input.clone();
    if matches!(name, "read" | "search" | "auth.status" | "checks") {
        if let Some(obj) = params.as_object_mut() {
            obj.remove("requireAuthentication");
        }
    }
    let (url, readme) = match name {
        "search" => (Some(search(&params)?), None),
        "read" if params.get("url").is_some() => {
            let (url, readme) = resource(&params)?;
            (Some(url), readme)
        }
        "read" => (Some(contents(&params)?), None),
        "auth.status" | "checks" | "actions.logs" | "issue.create" | "issue.update" | "comment"
        | "pr.create" | "pr.update" | "pr.review" | "pr.merge" => (None, None),
        _ => return Err(ToolError::new("tool_not_found", "Unknown GitHub operation")),
    };
    Ok(
        json!({"version":1, "operation":name, "arguments":input, "resource":url.as_ref().map(Url::as_str), "readme":readme}),
    )
}

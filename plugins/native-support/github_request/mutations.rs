use super::{api::*, *};
use reqwest::Method;

fn conflict(reason: &str) -> ToolError {
    ToolError::new("github_target_changed", reason)
}

fn text<'a>(input: &'a Value, key: &str) -> ToolResult<&'a str> {
    input[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 65536)
        .ok_or_else(|| invalid(&format!("Expected nonempty {key} (at most 65536 bytes)")))
}

fn choice<'a>(input: &'a Value, key: &str, choices: &[&str]) -> ToolResult<&'a str> {
    let value = text(input, key)?;
    if !choices.contains(&value) {
        return Err(invalid(&format!("Invalid {key}")));
    }
    Ok(value)
}

fn same_commit(left: &Value, right: &Value) -> bool {
    left.as_str()
        .zip(right.as_str())
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}

fn reviewed(api: &impl Api, path: &str, input: &Value) -> ToolResult<(Value, Value)> {
    let head = Value::String(sha(&input["headSha"])?.to_ascii_lowercase());
    let live = api.get(path)?;
    if live["state"] != "open"
        || !same_commit(&live["head"]["sha"], &head)
        || live["number"] != input["number"]
    {
        return Err(conflict(
            "PR is no longer open at the reviewed head. Read it again.",
        ));
    }
    Ok((live, head))
}

fn merge(api: &impl Api, repo: &str, path: &str, input: &Value) -> ToolResult<Value> {
    let base = text(input, "base")?;
    let method = choice(input, "method", &["merge", "squash", "rebase"])?;
    let allow_delete = flag(input.get("allowBranchDeletion"))?;
    let policy = api.get(&format!("/repos/{repo}"))?;
    if !allow_delete && policy["delete_branch_on_merge"] != false {
        return Err(ToolError::new(
            "github_branch_policy",
            "Branch retention is not assured. Confirm automatic branch deletion separately.",
        ));
    }
    let (live, head) = reviewed(api, path, input)?;
    if live["draft"] != false
        || live["base"]["ref"] != base
        || live["merged"] != false
        || live["mergeable"] == false
    {
        return Err(conflict(
            "PR target changed, draft, already merged or not mergeable.",
        ));
    }
    let result = api.send(
        Method::PUT,
        &format!("{path}/merge"),
        Some(json!({"sha":head,"merge_method":method})),
    )?;
    let after = api.get(path).map_err(|_| unknown())?;
    if after["number"] != input["number"]
        || !same_commit(&after["head"]["sha"], &head)
        || after["base"]["ref"] != base
    {
        return Err(unknown());
    }
    if after["merged"] == true
        && sha(&after["merge_commit_sha"]).is_ok()
        && (result["sha"].is_null() || same_commit(&after["merge_commit_sha"], &result["sha"]))
    {
        return Ok(
            json!({"state":"merged","mergeSha":after["merge_commit_sha"],"url":after["html_url"]}),
        );
    }
    if result["httpStatus"] == 202 && after["merged"] == false {
        return Ok(json!({"state":"queued","merged":false,"url":after["html_url"]}));
    }
    Err(unknown())
}

// Only these projections can reach the remote side. Never forward the model's input as a request body.
pub(super) fn submit(api: &impl Api, name: &str, input: &Value) -> ToolResult<Value> {
    let repo = repository(input)?;
    let login = text(input, "account")?;
    if !crate::github_account::valid_login(login) || !api.login()?.eq_ignore_ascii_case(login) {
        return Err(ToolError::new(
            "github_account_changed",
            "Verified account differs from the approved login. No write was sent.",
        ));
    }
    let mut fields = vec!["repository", "account"];
    let mut path = format!(
        "/repos/{repo}/{}",
        if name.starts_with("pr.") {
            "pulls"
        } else {
            "issues"
        }
    );
    if !matches!(name, "pr.create" | "issue.create") {
        fields.push("number");
        path.push_str(&format!("/{}", number(&input["number"])?));
    }
    let mut method = Method::POST;
    let body = match name {
        "issue.create" | "pr.create" => {
            fields.extend(["title", "body"]);
            let mut data = json!({"title":text(input,"title")?,"body":text(input,"body")?});
            if name == "pr.create" {
                fields.extend(["head", "base", "draft"]);
                data["head"] = json!(text(input, "head")?);
                data["base"] = json!(text(input, "base")?);
                data["draft"] = json!(input.get("draft").is_none() || flag(input.get("draft"))?);
            }
            data
        }
        "issue.update" | "pr.update" => {
            fields.extend(["title", "body", "state", "expectedUpdatedAt"]);
            method = Method::PATCH;
            let mut data = json!({});
            for field in ["title", "body"] {
                if input.get(field).is_some() {
                    data[field] = json!(text(input, field)?);
                }
            }
            if input.get("state").is_some() {
                data["state"] = json!(choice(input, "state", &["open", "closed"])?);
            }
            if data == json!({}) {
                return Err(invalid("At least one edit is required"));
            }
            let expected = text(input, "expectedUpdatedAt")?;
            let live = api.get(&path)?;
            if live["updated_at"] != expected
                || live["number"] != input["number"]
                || (name == "issue.update" && live.get("pull_request").is_some())
            {
                return Err(conflict(
                    "Wrong resource or outdated text. Read the live issue or PR again.",
                ));
            }
            data
        }
        "comment" => {
            fields.push("body");
            path.push_str("/comments");
            json!({"body":text(input,"body")?})
        }
        "pr.review" => {
            fields.extend(["headSha", "event", "body"]);
            let event = choice(input, "event", &["COMMENT", "APPROVE", "REQUEST_CHANGES"])?;
            let (_, head) = reviewed(api, &path, input)?;
            path.push_str("/reviews");
            json!({"event":event,"body":text(input,"body")?,"commit_id":head})
        }
        "pr.merge" => {
            fields.extend(["headSha", "base", "method", "allowBranchDeletion"]);
            input_object(input, &fields)?;
            return merge(api, repo, &path, input);
        }
        _ => return Err(invalid("Unsupported GitHub operation")),
    };
    input_object(input, &fields)?;
    let remote = api.send(method, &path, Some(body.clone()))?;
    let id = number(&remote["id"]).map_err(|_| unknown())?;
    let author = text(&remote["user"], "login").map_err(|_| unknown())?;
    if remote["httpStatus"] == 202 || text(&remote, "html_url").is_err() {
        return Err(unknown());
    }
    // Updates return the original author. A new issue, PR, comment or review
    // must instead belong to the account approved for this request.
    let update = matches!(name, "issue.update" | "pr.update");
    if !update && !author.eq_ignore_ascii_case(login) {
        return Err(unknown());
    }
    // Comments and reviews can omit the parent number but cannot contradict it.
    if matches!(name, "issue.create" | "pr.create") {
        number(&remote["number"]).map_err(|_| unknown())?;
    } else if (update || remote.get("number").is_some()) && remote["number"] != input["number"] {
        return Err(unknown());
    }
    for key in ["title", "body", "state"] {
        if body.get(key).is_some() && remote[key] != body[key] {
            return Err(unknown());
        }
    }
    if name == "pr.review" {
        let expected = match input["event"].as_str() {
            Some("APPROVE") => "APPROVED",
            Some("REQUEST_CHANGES") => "CHANGES_REQUESTED",
            _ => "COMMENTED",
        };
        if remote["state"] != expected || !same_commit(&remote["commit_id"], &body["commit_id"]) {
            return Err(unknown());
        }
    }
    if name == "pr.create"
        && (remote["base"]["ref"] != input["base"]
            || remote["draft"] != body["draft"]
            || (remote["head"]["ref"] != input["head"] && remote["head"]["label"] != input["head"]))
    {
        return Err(unknown());
    }
    Ok(
        json!({"id":id,"number":remote.get("number").unwrap_or(&input["number"]),"url":remote["html_url"],"state":remote["state"],"updatedAt":remote["updated_at"],"headSha":remote["head"]["sha"],"account":login}),
    )
}

#[cfg(test)]
mod tests;

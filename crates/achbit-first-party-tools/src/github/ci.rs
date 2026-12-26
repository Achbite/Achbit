use super::{api::*, *};
use reqwest::{Method, Url};
use std::io::Read;

fn actions_job_id(repo: &str, url: &str) -> Option<u64> {
    let (owner_repo, path) = url
        .strip_prefix("https://github.com/")?
        .split_once("/actions/runs/")?;
    if !owner_repo.eq_ignore_ascii_case(repo) {
        return None;
    }
    let (run, job) = path.split_once("/job/")?;
    let id = |part: &str| {
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse::<u64>().ok().filter(|n| *n > 0)
    };
    id(run)?;
    id(job.split(['?', '#', '/']).next()?)
}

pub(super) fn checks(api: &impl Api, input: &Value) -> ToolResult<Value> {
    let args = input_object(input, &["repository", "sha", "page"])?;
    let repo = repository(input)?;
    let commit = sha(&input["sha"])?;
    let page = optional_u64(args, "page", 1, 1, 10000)?;
    let path = format!("/repos/{repo}/commits/{commit}");
    let checks = api.get(&format!("{path}/check-runs?per_page=30&page={page}"))?;
    let status = api.get(&format!("{path}/status?per_page=30&page={page}"))?;
    let malformed = || {
        ToolError::new(
            "github_response_invalid",
            "Invalid check or status response",
        )
    };
    let mut runs = Vec::new();
    for run in checks["check_runs"].as_array().ok_or_else(malformed)? {
        let job_id = run["details_url"]
            .as_str()
            .and_then(|url| actions_job_id(repo, url));
        runs.push(json!({"id":run["id"],"jobId":job_id,"name":run["name"],"status":run["status"],"conclusion":run["conclusion"]}));
    }
    let statuses = status["statuses"]
        .as_array()
        .ok_or_else(malformed)?
        .iter()
        .map(|s| json!({"context":s["context"],"state":s["state"]}))
        .collect::<Vec<_>>();
    let total = checks["total_count"]
        .as_u64()
        .ok_or_else(malformed)?
        .max(status["total_count"].as_u64().ok_or_else(malformed)?);
    Ok(
        json!({"sha":commit,"checkRuns":runs,"commitState":status["state"],"statuses":statuses,"nextPage":(total > page*30 && page<10000).then_some(page+1)}),
    )
}

fn log_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && [
            ".actions.githubusercontent.com",
            ".blob.core.windows.net",
            ".githubusercontent.com",
        ]
        .iter()
        .any(|suffix| host.ends_with(suffix)))
    .then_some(url)
}

fn excerpt(stream: impl Read, max: usize) -> ToolResult<Value> {
    let mut bytes = vec![];
    stream
        .take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| ToolError::new("github_log_failed", "Cannot read Actions log"))?;
    let truncated = bytes.len() > max;
    bytes.truncate(max);
    let text = String::from_utf8_lossy(&bytes);
    let private = regex::Regex::new(r"(?i)authorization\s*:|(?:password|token|secret|api[_-]?key)\s*[:=]|gh[pousr]_|github_pat_|https?://\S+\?|-----BEGIN .*PRIVATE KEY").expect("log redaction pattern");
    let mut output = String::new();
    let mut private_block = false;
    for line in text.lines() {
        if !private_block && line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----") {
            output.push_str("[redacted]\n");
            private_block = true;
        }
        if private_block {
            if line.contains("-----END ") && line.contains("PRIVATE KEY-----") {
                private_block = false;
            }
            continue;
        }
        if private.is_match(line) {
            output.push_str("[redacted]");
        } else {
            output.extend(line.chars().filter(|c| !c.is_control() || *c == '\t'));
        }
        output.push('\n');
    }
    let (log, clipped) = limit_text(&output, max);
    Ok(json!({"log":log,"truncated":truncated||clipped}))
}

pub(super) fn logs(api: &GitHub<'_>, input: &Value) -> ToolResult<Value> {
    let args = input_object(input, &["repository", "jobId", "maxBytes"])?;
    let max = optional_u64(args, "maxBytes", 32768, 1024, 262144)? as usize;
    let path = format!(
        "/repos/{}/actions/jobs/{}/logs",
        repository(input)?,
        number(&input["jobId"])?
    );
    let mut response = api.request(Method::GET, &path, None)?;
    if response.status().as_u16() == 302 {
        let url = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .and_then(log_url)
            .ok_or_else(|| {
                ToolError::new(
                    "github_log_redirect",
                    "Unsupported Actions log download location",
                )
            })?;
        response = api.download_log(url)?;
    }
    if !response.status().is_success() {
        return Err(ToolError::new(
            "github_log_failed",
            "Unexpected log download response",
        ));
    }
    excerpt(response, max)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_location_and_credentials_stay_out_of_log_output() {
        assert!(log_url("https://log.actions.githubusercontent.com/job?sig=example").is_some());
        for url in [
            "http://log.actions.githubusercontent.com/",
            "https://unrelated.example/",
            "https://log.actions.githubusercontent.com.example.org/path",
        ] {
            assert!(log_url(url).is_none());
        }
        let result = excerpt(
            "ok\nAuthorization: private\nhttps://example.org/job?key=private\nmore".as_bytes(),
            60,
        )
        .unwrap();
        assert!(!result.to_string().contains("private"));
        assert_eq!(result["truncated"], true);
        let key = excerpt(
            b"-----BEGIN PRIVATE KEY-----\nfixture\n-----END PRIVATE KEY-----\nnext".as_slice(),
            100,
        )
        .unwrap();
        assert_eq!(key["log"], "[redacted]\nnext\n");
    }

    #[test]
    fn unfinished_private_key_blocks_are_marked_even_before_the_byte_limit() {
        let open = "compile\n-----BEGIN PRIVATE KEY-----\nfixture";
        let long = format!("{open}{}\n-----END PRIVATE KEY-----", "x".repeat(1024));
        for (input, truncated) in [(open, false), (long.as_str(), true)] {
            assert_eq!(
                excerpt(input.as_bytes(), 1024).unwrap(),
                json!({"log":"compile\n[redacted]\n","truncated":truncated})
            );
        }
    }
}

#[cfg(feature = "bundled-arxiv")]
#[path = "../../../plugins/arxiv/src/reader/mod.rs"]
mod arxiv;
pub mod documents;
#[cfg(feature = "bundled-github")]
#[path = "../../../plugins/github/src/github/mod.rs"]
mod github;
#[path = "../../../plugins/native-support/github_account.rs"]
pub mod github_account;
#[cfg(feature = "github-host")]
#[path = "../../../plugins/native-support/github_plan.rs"]
mod github_plan;
#[cfg(feature = "github-host")]
#[path = "../../../plugins/native-support/github_request/mod.rs"]
pub mod github_request;
#[cfg(any(feature = "bundled-github", feature = "bundled-arxiv"))]
#[path = "../../../plugins/native-support/time.rs"]
mod native_time;
#[cfg(any(feature = "github-host", feature = "bundled-arxiv"))]
#[path = "../../../plugins/native-support/parameters.rs"]
mod parameters;
#[cfg(any(feature = "bundled-github", feature = "bundled-arxiv"))]
use native_time::now_millis;
#[cfg(any(feature = "github-host", feature = "bundled-arxiv"))]
use parameters::*;
#[cfg(feature = "bundled-arxiv")]
#[path = "../../../plugins/native-support/http.rs"]
mod http;
#[cfg(any(feature = "bundled-pdf", feature = "bundled-arxiv"))]
#[path = "../../../plugins/native-support/pdf_pages.rs"]
mod pages;
#[cfg(feature = "bundled-pdf")]
mod pdf;

#[path = "../../../plugins/native-support/protocol.rs"]
mod protocol;
#[cfg(feature = "bundled-arxiv")]
use http::*;
pub use protocol::ToolError;
use protocol::{run_request, ToolResult};
use serde_json::Value;

type Call = fn(&str, &Value, Option<&Value>) -> ToolResult<Value>;

fn handler(plugin: &str) -> Option<Call> {
    match plugin {
        #[cfg(feature = "bundled-github")]
        "github" if achbit_host_connection::plugin_artifact::NativePlugin::Github.bundled() => {
            Some(bundled_github)
        }
        #[cfg(feature = "bundled-arxiv")]
        "arxiv" if achbit_host_connection::plugin_artifact::bundles_arxiv() => Some(arxiv::call),
        #[cfg(feature = "bundled-pdf")]
        "pdf" if achbit_host_connection::plugin_artifact::bundles_pdf_reader() => Some(pdf::call),
        _ => None,
    }
}

// Older direct provider calls may lack the Host's rate-limit directory.
#[cfg(feature = "bundled-arxiv")]
fn default_arxiv_rate_directory() -> ToolResult<std::path::PathBuf> {
    achbit_host_connection::UserDirectories::resolve()
        .map(|dirs| dirs.cache_dir.join("arxiv"))
        .map_err(|e| ToolError::new("arxiv_rate_state_unavailable", e.to_string()))
}

pub fn run_from_args(arguments: impl Iterator<Item = String>) -> Result<(), String> {
    let arguments = arguments.collect::<Vec<_>>();
    if arguments.len() != 3 || arguments[0] != "--plugin" || arguments[2] != "--call" {
        let ids = ["github", "arxiv", "pdf"]
            .into_iter()
            .filter(|name| handler(name).is_some())
            .collect::<Vec<_>>()
            .join("|");
        return Err(format!(
            "usage: achbit-first-party-provider --plugin <{ids}> --call"
        ));
    }
    let call = handler(&arguments[1])
        .ok_or_else(|| format!("unknown first-party plugin: {}", arguments[1]))?;
    if arguments[1] == "github" {
        return protocol::run_github(call);
    }
    run_request(call)
}

#[cfg(feature = "bundled-github")]
fn bundled_github(name: &str, input: &Value, context: Option<&Value>) -> ToolResult<Value> {
    if let Some(context) = context {
        match context["phase"].as_str() {
            Some("github.plan.v1") => return github_plan::plan(name, input),
            Some("github.project.v1") => return github::project(name, input, &context["response"]),
            _ => {}
        }
    }
    let path = context
        .and_then(|v| v.pointer("/achbit/githubAccountFile"))
        .and_then(Value::as_str)
        .map(std::path::Path::new);
    let plan = github_plan::plan(name, input)?;
    match github_request::execute(name, input, &plan, path, &|| Ok(()))? {
        github_request::Reply::Receipt(value) => Ok(value),
        github_request::Reply::Projection(value) => github::project(name, input, &value),
    }
}

#[cfg(feature = "bundled-arxiv")]
#[path = "../../../plugins/arxiv/src/reader/mod.rs"]
mod arxiv;
pub mod documents;
mod github;
pub mod github_account;
#[path = "../../../plugins/native-support/http.rs"]
mod http;
#[cfg(any(feature = "bundled-pdf", feature = "bundled-arxiv"))]
#[path = "../../../plugins/native-support/pdf_pages.rs"]
mod pages;
#[cfg(feature = "bundled-pdf")]
mod pdf;

pub use http::ToolError;
use http::*;
use serde_json::Value;

type Call = fn(&str, &Value, Option<&Value>) -> ToolResult<Value>;

fn handler(plugin: &str) -> Option<Call> {
    match plugin {
        "github" => Some(github::call),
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
    run_request(call)
}

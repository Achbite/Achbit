//! Unprivileged GitHub request planner and result projection. No HTTP, gh or credential access.
mod github;
#[path = "../../native-support/github_plan.rs"]
mod github_plan;
#[path = "../../native-support/time.rs"]
mod native_time;
#[path = "../../native-support/parameters.rs"]
mod parameters;
use native_time::now_millis;
#[path = "../../native-support/protocol.rs"]
pub mod protocol;

use parameters::*;
use protocol::*;

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args == ["--version"] {
        println!(concat!(
            env!("CARGO_PKG_NAME"),
            " ",
            env!("CARGO_PKG_VERSION")
        ));
        return;
    }
    if args != ["--call"] {
        eprintln!("usage: achbit-github --call | --version");
        std::process::exit(2);
    }
    if let Err(error) = protocol::run_github(request) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn request(
    name: &str,
    input: &serde_json::Value,
    context: Option<&serde_json::Value>,
) -> ToolResult<serde_json::Value> {
    use serde_json::json;
    match context.and_then(|c| c["phase"].as_str()) {
        Some("github.plan.v1") => github_plan::plan(name, input),
        Some("github.project.v1") => github::project(name, input, &context.unwrap()["response"]),
        _ if name == "auth.status" && input["requireAuthentication"] != true => {
            Ok(json!({"connected":false,"reason":"notConnected"}))
        }
        _ => Err(ToolError::new(
            "github_auth_required",
            "Use the Host GitHub connection.",
        )),
    }
}

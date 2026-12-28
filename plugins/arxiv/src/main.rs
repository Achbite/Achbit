//! A single network-read request. The Host provides private rate and paper-cache paths.
#[path = "../../native-support/http.rs"]
mod http;
#[path = "../../native-support/time.rs"]
mod native_time;
#[path = "../../native-support/parameters.rs"]
mod parameters;
use native_time::now_millis;
#[path = "../../native-support/pdf_pages.rs"]
mod pages;
#[path = "../../native-support/protocol.rs"]
pub mod protocol;
mod reader;

use http::*;
use parameters::*;
use protocol::*;

fn default_arxiv_rate_directory() -> ToolResult<std::path::PathBuf> {
    Err(ToolError::new(
        "arxiv_rate_state_unavailable",
        "The Host must provide the shared arXiv request directory",
    ))
}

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
        eprintln!("usage: achbit-arxiv --call | --version");
        std::process::exit(2);
    }
    if let Err(error) = run_request(reader::call) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

//! One bounded tool request per process. The logical path is never opened directly.
#[path = "../../native-support/pdf_pages.rs"]
mod pages;
mod reader;

use serde_json::{json, Value};
use std::io::{self, Read};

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
        eprintln!("usage: achbit-plugin-pdf --call | --version");
        std::process::exit(2);
    }
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    const MAX_REQUEST: u64 = 4 * 1024 * 1024;
    let mut bytes = Vec::new();
    io::stdin()
        .take(MAX_REQUEST + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_REQUEST {
        return Err("PDF input exceeds 4 MiB".into());
    }
    let request: Value =
        serde_json::from_slice(&bytes).map_err(|error| format!("decode CLI input: {error}"))?;
    let name = request["name"].as_str().ok_or("CLI input requires name")?;
    let output = reader::call(name, &request["arguments"], request.get("context"))
        .unwrap_or_else(|error| json!({"error":{"code":error.code,"message":error.message}}));
    serde_json::to_writer(io::stdout(), &output).map_err(|error| error.to_string())
}

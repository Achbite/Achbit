//! The Host retains the destination, write approval and artifact archive.
#[path = "../../native-support/document_guide.rs"]
mod document_guide;
mod typst_renderer;

macro_rules! embed_guides {
    ($($path:literal,)*) => {
        // NUL-framed static entries let the Host read this exact release's
        // guidance without executing a disabled plugin. The two-file ZIP
        // format and the --read-skill response are unchanged.
        &[$(($path, concat!("\0Achbit.Documents.v1/", $path, "\0",
            include_str!(concat!("../../../skills/achbit-documents/", $path)), "\0"))),*]
    };
}

const GUIDES: &[(&str, &str)] = document_guide::document_guide_paths!(embed_guides);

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
    if args == ["--read-skill"] {
        if let Err(error) = read_skill() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if args != ["--render-pdf"] {
        eprintln!("usage: achbit-documents --render-pdf | --read-skill | --version");
        std::process::exit(2);
    }
    if let Err(error) = typst_renderer::run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

// Only files compiled into this release are addressable. No filesystem lookup.
fn read_skill() -> Result<(), String> {
    use std::io::Read;
    let request: serde_json::Value =
        serde_json::from_reader(std::io::stdin().take(4096)).map_err(|e| e.to_string())?;
    if request["name"] != "skill.read" {
        return Err("Expected skill.read".into());
    }
    let path = request["arguments"]["path"]
        .as_str()
        .ok_or("Missing path")?;
    let (_, text) = GUIDES
        .iter()
        .find(|(name, _)| *name == path)
        .ok_or("Unknown Documents guide path")?;
    let (_, text) = text[1..]
        .split_once('\0')
        .ok_or("Invalid resource header")?;
    let text = text.strip_suffix('\0').ok_or("Invalid resource trailer")?;
    serde_json::to_writer(std::io::stdout(), &serde_json::json!({ "text": text }))
        .map_err(|e| e.to_string())
}

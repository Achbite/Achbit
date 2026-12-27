#[cfg(feature = "bundled-documents")]
#[path = "../../../plugins/documents/src/typst_renderer.rs"]
mod typst_renderer;

fn run(arguments: Vec<String>) -> Result<(), String> {
    #[cfg(feature = "bundled-documents")]
    if arguments == ["--render-pdf"]
        && achbit_host_connection::plugin_artifact::NativePlugin::Documents.bundled()
    {
        return typst_renderer::run();
    }
    achbit_first_party_tools::run_from_args(arguments.into_iter())
}

fn main() {
    if let Err(error) = run(std::env::args().skip(1).collect()) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

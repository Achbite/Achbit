fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "macos" {
        let dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        for source in [
            "src/desktop_pet/quick.m",
            "../../shared/native_browser/chat_overlay.m",
        ] {
            let output = dir
                .join(std::path::Path::new(source).file_name().unwrap())
                .with_extension("o");
            println!("cargo:rerun-if-changed={source}");
            let status = std::process::Command::new("xcrun")
                .args([
                    "clang",
                    "-fobjc-arc",
                    "-O2",
                    "-mmacosx-version-min=12.0",
                    "-c",
                    source,
                    "-o",
                ])
                .arg(&output)
                .status()
                .expect("clang");
            assert!(status.success(), "Failed to compile {source}");
            println!("cargo:rustc-link-arg={}", output.display());
        }
        println!("cargo:rustc-link-lib=framework=QuartzCore");
    }
    println!("cargo:rerun-if-changed=capabilities");
    tauri_build::try_build(
        tauri_build::Attributes::new().capabilities_path_pattern("./capabilities/*.json"),
    )
    .expect("failed to build Achbit Tauri shell");
}

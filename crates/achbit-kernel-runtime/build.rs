fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if !cfg!(feature = "windows-mxc")
        || std::env::var("TARGET").as_deref() != Ok("x86_64-pc-windows-gnu")
    {
        return;
    }

    // tracelogging 1.2 links its five Event* APIs via the Windows SDK's
    // OneCore_apiset import library. MinGW provides those exports in Advapi32.
    // Resolve that name only for this target using a GNU ld input script.
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("libOneCore_apiset.a"), "INPUT(-ladvapi32)\n").unwrap();
    println!("cargo:rustc-link-search=native={}", out.display());
}

fn main() {
    println!("cargo:rerun-if-env-changed=ACHBIT_BUNDLED_PLUGINS");
    println!("cargo:rustc-check-cfg=cfg(achbit_minimal)");
    if std::env::var("ACHBIT_BUNDLED_PLUGINS").as_deref() == Ok("none") {
        println!("cargo:rustc-cfg=achbit_minimal");
    }
}

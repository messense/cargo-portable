fn main() {
    if cfg!(feature = "configure-probe") {
        // Like Autoconf, hide the compiler's stderr from Cargo.
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        std::fs::write(out.join("conftest.c"), "int main(void) { return 0; }").unwrap();
        let probe = cc::Build::new()
            .get_compiler()
            .to_command()
            .current_dir(out)
            .args(["conftest.c", "-o", "conftest"])
            .output()
            .unwrap();
        assert!(
            probe.status.success(),
            "C compiler cannot create executables"
        );
    }
    cc::Build::new().file("native.c").compile("native");
    if cfg!(feature = "cxx") {
        cc::Build::new().cpp(true).file("probe.cpp").compile("probe");
    }
    println!("cargo:rustc-link-lib=log");
    // Match the legacy Android link request from tikv-jemalloc-sys.
    println!("cargo:rerun-if-env-changed=CARGO_PORTABLE_ANDROID_BACKEND");
    if std::env::var("CARGO_PORTABLE_ANDROID_BACKEND").as_deref() == Ok("portable") {
        println!("cargo:rustc-link-lib=gcc");
    }
}

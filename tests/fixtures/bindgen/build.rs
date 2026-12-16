use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=wrapper.h");
    println!("cargo:rerun-if-changed=src/helper.c");

    cc::Build::new()
        .file("src/helper.c")
        .compile("bindgen_helper");

    let bindings = bindgen::Builder::default()
        .header("wrapper.h")
        .allowlist_type("BindgenPair")
        .allowlist_type("HeaderProbe")
        .allowlist_function("header_probe_size")
        .allowlist_function("bindgen_sum")
        .allowlist_function("bindgen_ptr_size")
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .generate()
        .expect("bindgen failed to generate bindings");

    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    bindings
        .write_to_file(out.join("bindings.rs"))
        .expect("failed to write bindings.rs");
}

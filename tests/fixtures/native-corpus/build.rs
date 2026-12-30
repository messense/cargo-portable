fn main() {
    // Rust bindings alone don't check that the split glibconfig.h is usable.
    let glib = pkg_config::probe_library("glib-2.0").unwrap();
    cc::Build::new()
        .includes(glib.include_paths)
        .file("glib.c")
        .compile("glib_header");
}

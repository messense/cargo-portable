fn main() {
    // Self-update must fetch the same host ABI even when rustc isn't installed.
    #[cfg(feature = "self-update")]
    println!(
        "cargo:rustc-env=RELEASE_TARGET={}",
        std::env::var("TARGET").unwrap()
    );
}

fn main() {
    // Self-update and standalone cc need the binary's host ABI without a rustc probe.
    println!(
        "cargo:rustc-env=RELEASE_TARGET={}",
        std::env::var("TARGET").unwrap()
    );
}

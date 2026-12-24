fn main() {
    cc::Build::new().file("native.c").compile("native");
    // Give HTL's compatibility-only pthread_atfork first chance at the reference.
    println!("cargo::rustc-link-lib=pthread");
    println!("cargo::rustc-link-lib=c");
}

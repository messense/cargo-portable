fn main() {
    cc::Build::new().file("native.c").compile("native");
    println!("cargo:rustc-link-lib=log");
}

fn main() {
    cc::Build::new().file("src/tls.c").compile("tls_probe");
}

fn main() {
    cc::Build::new()
        .file("src/thread.c")
        .compile("thread_probe");
}

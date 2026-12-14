fn main() {
    assert_eq!(hostc::add(2, 3), 5);
    cc::Build::new()
        .cpp(true)
        .file("src/lib.cpp")
        .flag("-std=c++17")
        .compile("cpplib");
}

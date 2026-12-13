fn main() { cc::Build::new().cpp(true).file("src/lib.cpp").flag("-std=c++17").compile("cpplib"); }

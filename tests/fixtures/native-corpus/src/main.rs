unsafe extern "C" {
    fn glib_header_version() -> u32;
}

fn main() {
    println!("{}", openssl::version::version());
    println!("{}", curl::Version::get().version());
    println!("{}", rusqlite::version());
    let _library = freetype::Library::init().unwrap();
    unsafe {
        println!("{}", pq_sys::PQlibVersion());
        assert!(glib_sys::glib_check_version(glib_header_version(), 0, 0).is_null());
    }
}

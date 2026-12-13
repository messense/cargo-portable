fn main() {
    let d = ring::digest::digest(&ring::digest::SHA256, b"abc");
    let c = rusqlite::Connection::open_in_memory().unwrap();
    let v: String = c.query_row("select sqlite_version() || ' ' || (1+2)", [], |r| r.get(0)).unwrap();
    println!("sha256(abc)={:02x?} sqlite={v}", &d.as_ref()[..4]);
}

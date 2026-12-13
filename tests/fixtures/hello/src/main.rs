use std::io::Write;
fn main() {
    let h = std::thread::spawn(|| std::env::args().count());
    let n = h.join().unwrap();
    let m: std::collections::HashMap<u32, String> = (0..3).map(|i| (i, i.to_string())).collect();
    std::fs::write(std::env::temp_dir().join("zl-test"), b"ok").unwrap();
    let t = std::time::SystemTime::now();
    let r = std::panic::catch_unwind(|| panic!("caught"));
    writeln!(std::io::stdout(), "hello args={n} map={} unwind_ok={} t={:?}", m.len(), r.is_err(), t.elapsed().is_ok()).unwrap();
}

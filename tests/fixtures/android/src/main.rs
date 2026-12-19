use std::cell::Cell;

thread_local! {
    static ID: Cell<u32> = const { Cell::new(0) };
}

// A new thread starts with its own thread-local, so this prints 1 0.
fn main() {
    ID.set(1);
    let other = std::thread::spawn(|| ID.replace(2)).join().unwrap();
    println!("hello from Android {} {other}", ID.get());
}

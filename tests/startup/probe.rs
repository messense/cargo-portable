use std::{
    env,
    process::ExitCode,
    sync::atomic::{AtomicUsize, Ordering},
};

static COUNT: AtomicUsize = AtomicUsize::new(0);

extern "C" fn init() {
    COUNT.fetch_add(1, Ordering::Relaxed);
}

#[used]
#[unsafe(link_section = ".init_array")]
static INIT: extern "C" fn() = init;

fn main() -> ExitCode {
    assert_eq!(COUNT.load(Ordering::Relaxed), 1);
    assert!(env::args().eq(["./probe", "two words", "", "return"].map(String::from)));
    assert_eq!(env::var("CHECK").unwrap(), "a b=c");
    let value = std::thread::spawn(|| String::from("rust")).join().unwrap();
    println!("{value}");
    ExitCode::from(53)
}

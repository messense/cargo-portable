use std::cell::Cell;
use std::panic::{self, AssertUnwindSafe};

unsafe extern "C" {
    fn thread_probe() -> i32;
}

thread_local! { static SLOT: Cell<i32> = const { Cell::new(7) }; }

struct Guard<'a>(&'a Cell<bool>);

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

fn main() {
    println!("entered Rust main");
    assert_eq!(unsafe { thread_probe() }, 0);
    println!("C constructor, getenv, pthread_create/join, TLS and errno OK");
    SLOT.set(11);
    let child = std::thread::spawn(|| {
        assert_eq!(SLOT.get(), 7);
        SLOT.set(19);
        SLOT.get()
    });
    assert_eq!((child.join().unwrap(), SLOT.get()), (19, 11));
    println!("Rust thread and TLS OK");
    panic::set_hook(Box::new(|_| println!("panic hook")));
    let dropped = Cell::new(false);
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        let _guard = Guard(&dropped);
        panic!("probe")
    }));
    assert_eq!(result.unwrap_err().downcast_ref::<&str>(), Some(&"probe"));
    assert!(dropped.get());
    println!("catch_unwind payload and Drop OK");
}

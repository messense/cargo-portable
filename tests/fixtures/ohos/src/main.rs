use std::cell::Cell;
use std::panic;

unsafe extern "C" {
    fn probe() -> i32;
    fn swap_slot(n: i32) -> i32;
}

thread_local! { static SLOT: Cell<u32> = const { Cell::new(19) }; }

fn main() {
    assert_eq!(unsafe { probe() }, 1);
    assert_eq!(unsafe { swap_slot(41) }, 17);
    assert_eq!(SLOT.replace(43), 19);
    println!("Rust+C startup ok");
    std::thread::spawn(|| {
        assert_eq!(unsafe { swap_slot(73) }, 17);
        assert_eq!(SLOT.replace(79), 19);
        println!("worker TLS ok");
        panic::set_hook(Box::new(|_| {}));
        let err = panic::catch_unwind(|| panic!("probe panic")).unwrap_err();
        drop(panic::take_hook());
        assert_eq!(err.downcast_ref::<&str>(), Some(&"probe panic"));
        assert_eq!(unsafe { swap_slot(0) }, 73);
        assert_eq!(SLOT.get(), 79);
        println!("panic caught");
    })
    .join()
    .unwrap();
    assert_eq!(unsafe { swap_slot(0) }, 41);
    assert_eq!(SLOT.get(), 43);
    println!("join TLS ok");
}

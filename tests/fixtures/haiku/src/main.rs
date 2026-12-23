use std::cell::Cell;

#[link(name = "probe", kind = "static")]
unsafe extern "C" {
    fn replace_tls(next: i32) -> i32;
    fn check_startup() -> i32;
}

thread_local! { static VALUE: Cell<i32> = const { Cell::new(9) }; }

fn main() {
    println!("START {}", usize::BITS);
    assert_eq!(unsafe { check_startup() }, 1);
    println!("CTOR_ABI_STAT_OK");
    assert_eq!(unsafe { replace_tls(31) }, 5);
    VALUE.set(17);
    std::thread::spawn(|| {
        assert_eq!(VALUE.replace(21), 9);
        assert_eq!(unsafe { replace_tls(37) }, 5);
        assert_eq!(unsafe { replace_tls(42) }, 37);
    })
    .join()
    .unwrap();
    assert_eq!(VALUE.get(), 17);
    assert_eq!(unsafe { replace_tls(11) }, 31);
    println!("THREAD_C_RUST_TLS_OK");
    std::panic::set_hook(Box::new(|_| {}));
    let error = std::panic::catch_unwind(|| panic!("expected")).unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"expected"));
    println!("UNWIND_OK");
}

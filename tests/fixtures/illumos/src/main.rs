unsafe extern "C" {
    fn add(value: i32) -> i32;
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    assert_eq!(&args[1..], ["abc"]);
    let first = unsafe { add(7) };
    println!("hello {args:?} C={first}");
    let child = std::thread::spawn(|| unsafe { add(13) }).join().unwrap();
    let parent = unsafe { add(1) };
    assert_eq!((first, child, parent), (17, 23, 18));
    println!("child={child} main={parent}");
    std::panic::set_hook(Box::new(|_| {}));
    let err = std::panic::catch_unwind(|| panic!("test unwind")).unwrap_err();
    assert_eq!(err.downcast_ref::<&str>(), Some(&"test unwind"));
    println!("caught panic");
}

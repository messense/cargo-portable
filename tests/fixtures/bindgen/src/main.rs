#![allow(non_upper_case_globals, non_camel_case_types, non_snake_case)]
include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

fn main() {
    assert_eq!(
        unsafe { header_probe_size() },
        std::mem::size_of::<HeaderProbe>()
    );
    let sum = unsafe { bindgen_sum(BindgenPair { a: 2, b: 3 }) };
    let ptr = unsafe { bindgen_ptr_size() };
    assert_eq!(ptr, std::mem::size_of::<usize>());
    println!("bindgen sum={sum} ptr={ptr}");
}

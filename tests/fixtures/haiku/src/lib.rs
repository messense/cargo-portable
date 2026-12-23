// rustc's export list must not hide the loader's ABI markers.
#[unsafe(no_mangle)]
pub extern "C" fn pointer_bits() -> u32 {
    usize::BITS
}

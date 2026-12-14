//! Linker-section registries (`linkme`, `inventory`), which break when the
//! linker garbage-collects their sections, and an exported C function for
//! the cdylib.

use linkme::distributed_slice;

#[distributed_slice]
pub static NUMBERS: [u32];

#[distributed_slice(NUMBERS)]
static ONE: u32 = 1;

#[distributed_slice(NUMBERS)]
static TWO: u32 = 2;

pub struct Plugin(pub &'static str);

inventory::collect!(Plugin);
inventory::submit!(Plugin("a"));
inventory::submit!(Plugin("b"));

pub fn summary() -> String {
    format!(
        "rustlib linkme={} inventory={}",
        NUMBERS.iter().sum::<u32>(),
        inventory::iter::<Plugin>.into_iter().count()
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn rustlib_add(a: i32, b: i32) -> i32 {
    a + b
}

#[cfg(test)]
mod tests {
    #[test]
    fn registries_survive_linking() {
        assert_eq!(super::summary(), "rustlib linkme=3 inventory=2");
    }
}

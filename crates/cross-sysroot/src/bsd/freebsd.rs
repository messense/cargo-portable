//! FreeBSD export policy. Do not make private ABI linkable just because
//! it is present in the release sets.

use crate::cabi::Export;

pub(super) fn expose(lib: &str, export: &Export<'_>) -> bool {
    match export.version {
        None => true,
        // snmalloc uses these non-interposed libc syscalls, including on
        // FreeBSD 15 where libsys also exports them.
        Some("FBSDprivate_1.0") => {
            lib == "c" && matches!(export.name, "__sys_writev" | "__sys_fsync")
        }
        Some(version) => version.starts_with("FBSD_"),
    }
}

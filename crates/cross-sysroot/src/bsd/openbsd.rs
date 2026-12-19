//! libc changes in OpenBSD releases newer than Zig's lists, which end at
//! 7.9. From OpenBSD src lib/libc/Symbols.list. The Rust standard library
//! calls `getexecpath`, which OpenBSD 8.0 added.

use super::{Kind, Picked};

/// Functions libc gained in 8.0.
const ADDED_8_0: &[&str] = &[
    "getexecpath",
    "posix_spawn_file_actions_addchdir",
    "posix_spawn_file_actions_addfchdir",
];

/// Hash helpers libc stopped exporting in 8.0.
fn removed_8_0(name: &str) -> bool {
    const HASHES: &[&str] = &[
        "MD5",
        "RMD160",
        "SHA1",
        "SHA224",
        "SHA256",
        "SHA384",
        "SHA512",
        "SHA512_256",
    ];
    HASHES.iter().any(|h| {
        name.strip_prefix(h)
            .is_some_and(|f| matches!(f, "FileChunk" | "Pad" | "Transform"))
    })
}

/// Apply the changes up to `release` to libc's symbols.
pub(super) fn update_libc(syms: &mut Vec<(Kind, String, Picked)>, release: (u8, u8)) {
    if release < (8, 0) {
        return;
    }
    syms.retain(|(_, name, _)| !removed_8_0(name));
    syms.extend(ADDED_8_0.iter().map(|&name| {
        let picked = Picked {
            unversioned: Some((0, false, 0)),
            ..Picked::default()
        };
        (Kind::Function, name.to_string(), picked)
    }));
}

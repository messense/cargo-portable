//! Exercise the installed CLI against an isolated, mixed-version cache.
use std::fs::{self, File};
use std::path::Path;
use std::process::Command;

use cross_sysroot::{VERSION, data};

fn prune(root: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_cargo-portable"))
        .env("CARGO_PORTABLE_CACHE_DIR", root)
        .args(["portable", "cache", "prune"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn publish(root: &Path, key: &str) -> usize {
    fs::create_dir_all(root.join(key)).unwrap();
    File::create(root.join(format!("{key}.lock"))).unwrap();
    let receipt = format!("{key}\n{}", data::hex_sha256(&[]));
    fs::write(root.join(key).join(".cargo-portable-v1"), &receipt).unwrap();
    receipt.len()
}

#[test]
fn prune_only_obsolete_generations_and_count_regular_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("shared cache");
    assert!(prune(&root, &[]).contains("removed 0 entries"));
    assert!(!root.exists());
    let old = "glibc/x86_64-unknown-linux-gnu-2.17-0.9.0-0123456789abcdef-abcdef012345";
    let pack = "data/20240101-linux-0123456789abcdef";
    let bytes = publish(&root, old) + publish(&root, pack) + 5;
    fs::create_dir(root.join(old).join("lib")).unwrap();
    fs::write(root.join(old).join("lib/libc.so"), b"12345").unwrap();
    let keep = [
        format!("glibc/x86_64-unknown-linux-gnu-2.17-{VERSION}-abcdef012345"),
        format!("musl/x86_64-unknown-linux-musl-source-1.90.0-2025-09-18-{VERSION}"),
        format!("data/{}-linux-0123456789abcdef", data::PACK_VERSION),
        "data/linux-0123456789abcdef".into(),
        "data/20240101-linux-unknown".into(),
        "glibc/msan-99.0.0-0123456789abcdef".into(),
        "glibc/msan-0.9.0-short".into(),
        "rust-std/multi-0123456789ab".into(),
        "macos-sdk/sdk-0.9.0-0123456789abcdef".into(),
        "wrappers/0123456789ab".into(),
    ];
    for key in &keep {
        publish(&root, key);
    }
    let unowned = root.join("glibc/msan-0.9.0-0123456789abcdef");
    fs::create_dir(&unowned).unwrap();
    fs::write(unowned.join(".cargo-portable-v1"), "other\nmutable").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&root, root.join(old).join("loop")).unwrap();

    let preview = prune(&root, &["--dry-run"]);
    assert!(preview.contains(&format!("would remove {old} (")));
    assert!(preview.contains(&format!(
        "would remove 2 entries ({bytes} bytes of file data)"
    )));
    assert!(root.join(old).is_dir() && root.join(pack).is_dir());
    assert_eq!(
        prune(&root, &[]),
        preview.replace("would remove", "removed")
    );
    assert!(!root.join(old).exists() && !root.join(pack).exists());
    assert!(root.join(format!("{old}.lock")).is_file());
    assert!(unowned.is_dir());
    for key in keep {
        assert!(root.join(&key).is_dir(), "{key}");
    }
    assert!(prune(&root, &[]).contains("removed 0 entries (0 bytes"));
}

#[test]
fn prune_skips_locked_entries_until_released() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (release, source) = VERSION.rsplit_once('-').unwrap();
    let other = format!("{:016x}", u64::from_str_radix(source, 16).unwrap() ^ 1);
    let key = format!("mingw/dxguid/x86_64-pc-windows-gnu-{release}-{other}-a-b");
    publish(root, &key);
    let lock = File::options()
        .write(true)
        .open(root.join(format!("{key}.lock")))
        .unwrap();
    lock.lock().unwrap();
    let output = prune(root, &[]);
    assert!(output.contains(&format!("skipped {key}")));
    assert!(output.contains("removed 0 entries"));
    assert!(root.join(&key).is_dir());
    // A concurrent spawn can briefly inherit the descriptor and keep the lock alive after close.
    lock.unlock().unwrap();
    assert!(prune(root, &[]).contains("removed 1 entry"));
    assert!(!root.join(&key).exists());
}

use super::*;

const SETTINGS: &str = "version='12'\ndefault_toolchain='stable-host'\n[overrides]\n";

#[test]
fn directory_and_file_overrides_always_defer_to_rustup() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().join("child");
    fs::create_dir(&cwd).unwrap();
    let overridden = format!("{SETTINGS}'/some/project'='nightly-host'");
    assert!(unambiguous_default(&overridden, &cwd).is_none());
    for name in ["rust-toolchain", "rust-toolchain.toml"] {
        let file = tmp.path().join(name);
        fs::write(&file, "invalid").unwrap();
        assert!(unambiguous_default(SETTINGS, &cwd).is_none());
        fs::remove_file(file).unwrap();
    }
}

#[test]
fn explicit_installation_tracks_replacement_removal_and_links() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let proxy = root.join("rustup");
    let exe = root.join("stable-host/bin/rustc");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(&exe, "rustc").unwrap();
    fs::write(&proxy, "rustup").unwrap();
    fs::write(root.join("rust-toolchain"), "nightly").unwrap();
    let select = |name: &str| installation(&proxy, &root, SETTINGS, Some(name.as_ref()), &root);
    let (path, first) = select("stable-host").unwrap();
    assert_eq!(path, exe);
    assert!(select("stable").is_none());
    assert!(select("./stable-host").is_none());
    fs::write(&proxy, "updated rustup").unwrap();
    let second = select("stable-host").unwrap().1;
    assert_ne!(first, second);
    fs::write(&exe, "updated rustc").unwrap();
    assert_ne!(second, select("stable-host").unwrap().1);
    fs::rename(root.join("stable-host"), root.join("other")).unwrap();
    assert!(select("stable-host").is_none());
    std::os::unix::fs::symlink("other", root.join("stable-host")).unwrap();
    assert!(select("stable-host").is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn lld_command_sets_dyld_fallback_to_sysroot_lib() {
    use super::*;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let bin = root.join("lib/rustlib/aarch64-apple-darwin/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let lld = bin.join("rust-lld");
    let cmd = lld_command(&lld);
    let dyld = cmd
        .get_envs()
        .find_map(|(k, v)| (k == "DYLD_FALLBACK_LIBRARY_PATH").then_some(v?))
        .expect("DYLD_FALLBACK_LIBRARY_PATH should be set on macOS");
    let dirs: Vec<PathBuf> = std::env::split_paths(dyld).collect();
    assert_eq!(dirs[0], root.join("lib"));
}

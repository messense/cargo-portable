use super::*;

#[test]
fn meson_rejects_unsupported_targets_before_setup() {
    let out = Command::new(cargo_portable_bin())
        .args(["env", "--meson", "--target=wasm32-wasip1"])
        .env("RUSTC", "unavailable-rustc")
        .output()
        .unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("env --meson does not support target `wasm32-wasip1`"),
        "{out:?}"
    );
}

#[test]
fn meson_shell_and_json_use_the_same_target_wrappers() {
    if !target_installed("aarch64-unknown-linux-gnu") {
        return;
    }
    let tmp = TempDir::new("meson");
    let run = |options: &[&str]| {
        let out = Command::new(cargo_portable_bin())
            .current_dir(tmp.path())
            .env("CARGO_TARGET_DIR", tmp.path().join("driver's"))
            .args(["env", "--target=aarch64-unknown-linux-gnu.2.17"])
            .args(options)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let key = "MESON_CROSS_FILE_aarch64_unknown_linux_gnu";
    assert!(!run(&[]).contains("MESON_CROSS_FILE"));
    let json: serde_json::Value =
        serde_json::from_str(&run(&["--meson", "--cmake", "--json"])).unwrap();
    let env = &json["env"];
    assert!(env.get("MESON_CROSS_FILE").is_none());
    let file = Path::new(env[key].as_str().unwrap());
    let cmake = Path::new(
        env["CMAKE_TOOLCHAIN_FILE_aarch64_unknown_linux_gnu"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(file.parent(), cmake.parent());
    let text = fs::read_to_string(file).unwrap();
    for (tool, var) in [("c", "CC"), ("cpp", "CXX"), ("ar", "AR")] {
        let path = env[format!("{var}_aarch64_unknown_linux_gnu")]
            .as_str()
            .unwrap();
        assert!(
            text.lines().any(|line| line
                .strip_prefix(&format!("{tool} = "))
                .is_some_and(|v| Path::new(v.trim_matches('\'')) == Path::new(path))),
            "{text}"
        );
    }
    let config = cargo_portable::wrapper::Config::read(file.parent().unwrap()).unwrap();
    let root = text
        .lines()
        .find_map(|line| line.strip_prefix("sys_root = "))
        .unwrap();
    assert_eq!(Path::new(root.trim_matches('\'')), config.sysroot.unwrap());
    assert!(text.contains("pkg-config = "));
    assert!(text.contains("pkg_config_libdir = ['']"));
    assert!(text.contains("pkg_config_path = []"));
    assert!(text.contains("needs_exe_wrapper = true"));
    assert!(text.contains("cpu = 'aarch64'"));
    let shell = run(&["--meson"]);
    let raw = shell
        .lines()
        .find_map(|l| l.strip_prefix(&format!("export {key}=")))
        .unwrap();
    assert_eq!(Path::new(&unquote_sh_value(raw)), file);

    let prefix = tmp.path().join("target packages");
    fs::create_dir_all(prefix.join("lib/pkgconfig")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&run(&[
        "--meson",
        "--json",
        "--native-prefix",
        prefix.to_str().unwrap(),
    ]))
    .unwrap();
    let text = fs::read_to_string(json["env"][key].as_str().unwrap()).unwrap();
    // Override any inherited PKG_CONFIG_SYSROOT_DIR without rebasing absolute paths.
    assert!(text.contains("sys_root = '/'"));
    assert!(text.contains("pkg_config_libdir = ["));
    assert!(
        text.replace('\\', "/")
            .contains("target packages/lib/pkgconfig")
    );
}

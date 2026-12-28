#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

// Exercise the exported environment without requiring rustup targets or an SDK.
struct Project(tempfile::TempDir);

impl Project {
    fn new(target: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join(format!("lib/rustlib/{target}/lib"))).unwrap();
        let rustc = root.join("rustc");
        fs::write(
            &rustc,
            "#!/bin/sh\ncase $1 in\n-vV) echo 'host: x86_64-unknown-linux-gnu\nrelease: 1.90.0';;\n--print=sysroot) pwd;;\nesac\n",
        )
        .unwrap();
        fs::set_permissions(rustc, fs::Permissions::from_mode(0o755)).unwrap();
        let noop = root.join("noop");
        fs::write(&noop, "#!/bin/sh\n").unwrap();
        fs::set_permissions(noop, fs::Permissions::from_mode(0o755)).unwrap();
        Self(dir)
    }

    fn noop(&self) -> PathBuf {
        self.0.path().join("noop")
    }

    fn env(&self, target: &str) -> Command {
        self.command("env", target)
    }

    fn command(&self, action: &str, target: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cargo-portable"));
        let root = self.0.path();
        cmd.current_dir(root)
            .args(["portable", action, "--target", target])
            .env_clear()
            .env("PATH", root)
            .env("RUSTC", root.join("rustc"))
            .env("CLANG", self.noop())
            .env("CARGO_TARGET_DIR", root.join("real project/target"))
            .env("CARGO_PORTABLE_CACHE_DIR", root.join("cache"));
        cmd
    }
}

fn exports(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn delegated_tools_do_not_require_a_cache() {
    for (target, tool, args) in [
        ("aarch64-linux-android.24", "cc", &["-c", "main.c"][..]),
        ("aarch64-linux-android.24", "cc", &["main.o"][..]),
        ("wasm32-wasip1", "wasm-ld", &["main.o"][..]),
    ] {
        let project = Project::new(target);
        let root = project.0.path();
        let noop = project.noop();
        fs::write(root.join("config"), format!(
            "target={target}\nrust_sysroot=.\nrust_lld={0}\nclang={0}\nclang_version=clang version 20\n", noop.display()
        )).unwrap();
        let wrapper = root.join(tool);
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_cargo-portable"), &wrapper).unwrap();
        exports(
            Command::new(wrapper)
                .env("CARGO_PORTABLE_CACHE_DIR", "")
                .args(args),
        );
    }
}

#[test]
fn cargo_inherits_non_utf8_path_entries() {
    use std::os::unix::ffi::OsStrExt;

    let target = "x86_64-apple-darwin";
    let project = Project::new(target);
    let path = std::ffi::OsStr::from_bytes(b"/early:/bad\xff:/late");
    let cargo = project.0.path().join("cargo");
    fs::write(
        &cargo,
        r#"#!/bin/sh
case $1 in
    metadata) printf '{"target_directory":"%s/target","workspace_root":"%s"}' "$PWD" "$PWD";;
    check) printf %s "$PATH" > inherited;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    exports(
        project
            .command("check", target)
            .env("CARGO", cargo)
            .env("PATH", path)
            .env("CARGO_PORTABLE_BINDGEN", "0"),
    );
    let inherited = fs::read(project.0.path().join("inherited")).unwrap();
    assert!(
        inherited.windows(path.len()).any(|p| p == path.as_bytes()),
        "{inherited:?}"
    );
    assert!(inherited.len() > path.len());
    assert!(exports(project.env(target).env("PATH", path)).contains("export PATH="));
}

#[test]
fn make_tools_avoid_spaces_in_project_path() {
    let target = "wasm32-wasip1";
    let project = Project::new(target);
    for cache in ["cache", "space dir/cache é"] {
        let mut cmd = project.env(target);
        cmd.env("CARGO_PORTABLE_CACHE_DIR", project.0.path().join(cache))
            .env("TMPDIR", project.0.path());
        let env = exports(&mut cmd);
        assert_eq!(env, exports(&mut cmd));
        for tool in ["CC", "CXX", "AR", "RANLIB"] {
            let key = format!("export {tool}_wasm32_wasip1=");
            let path = env.lines().find_map(|s| s.strip_prefix(&key)).unwrap();
            assert!(!path.contains(' '));
            assert!(Path::new(path).is_file());
        }
    }
}

#[test]
fn env_exports_only_documented_offline_values() {
    let target = "x86_64-apple-darwin";
    let project = Project::new(target);
    for (value, enabled) in [("true", true), ("1", true), ("yes", false), ("TRUE", false)] {
        let output = exports(
            project
                .env(target)
                .arg("--json")
                .env("CARGO_NET_OFFLINE", value),
        );
        let json: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(
            json["env"]["CARGO_NET_OFFLINE"].as_str(),
            enabled.then_some("true"),
            "{value}"
        );
    }
}

#[test]
fn cross_nm_is_target_scoped_and_available_to_autoconf() {
    let target = "x86_64-apple-darwin";
    let project = Project::new(target);
    let env = exports(&mut project.env(target));
    let nm = env
        .lines()
        .find_map(|s| s.strip_prefix("export NM_x86_64_apple_darwin="))
        .unwrap();
    assert!(!env.contains("export NM="));
    let bin = Path::new(nm).parent().unwrap().join("bin");
    assert!(!bin.join("nm").exists());
    let version = exports(
        Command::new(format!("{target}-nm"))
            .env("PATH", &bin)
            .arg("--version"),
    );
    assert_eq!(version, exports(Command::new(nm).arg("--version")));
    assert!(version.starts_with("cargo-portable nm "));
    let keys = [
        "NM_x86_64-apple-darwin",
        "NM_x86_64_apple_darwin",
        "TARGET_NM",
        "NM",
    ];
    for key in keys {
        assert!(!exports(project.env(target).env(key, "custom")).contains("export NM_"));
    }
    if Command::new("cmake").arg("--version").output().is_err() {
        return;
    }
    let script = project.0.path().join("check.cmake");
    fs::write(
        &script,
        "include(\"${toolchain}\")\nmessage(STATUS \"nm=${CMAKE_NM}\")\n",
    )
    .unwrap();
    let toolchain = bin.parent().unwrap().join("toolchain.cmake");
    for i in 0..keys.len() {
        let mut cmd = Command::new("cmake");
        cmd.arg(format!("-Dtoolchain={}", toolchain.display()))
            .arg("-P")
            .arg(&script);
        for key in &keys[..i] {
            cmd.env_remove(key);
        }
        for key in &keys[i..] {
            cmd.env(key, format!("/custom/{key}"));
        }
        assert_eq!(
            exports(&mut cmd).trim(),
            format!("-- nm=/custom/{}", keys[i])
        );
    }
}

#[test]
fn cross_strip_is_next_to_cc_only_without_user_overrides() {
    let target = "aarch64-apple-darwin";
    let project = Project::new(target);
    let strip = project.0.path().join("llvm-strip-18");
    std::os::unix::fs::symlink(project.noop(), &strip).unwrap();
    let sibling = |env: &str| {
        let cc = env
            .lines()
            .find_map(|s| s.strip_prefix("export CC_aarch64_apple_darwin="))
            .unwrap();
        Path::new(cc).with_file_name("strip")
    };
    let env = exports(project.env(target).arg("--meson"));
    let link = sibling(&env);
    let meson = fs::read_to_string(link.with_file_name("meson-cross.ini")).unwrap();
    assert!(meson.contains(&format!("strip = '{}'", link.display())));
    assert!(meson.contains(&format!(
        "ranlib = '{}'",
        link.with_file_name("ranlib").display()
    )));
    assert_eq!(fs::read_link(&link).unwrap(), strip);
    assert!(env.contains(&format!(
        "export STRIP_aarch64_apple_darwin={}",
        link.display()
    )));
    assert!(!env.contains("export STRIP="));
    assert!(!env.contains("export TARGET_STRIP="));
    assert!(!link.parent().unwrap().join("bin/strip").exists());
    for key in [
        "STRIP",
        "TARGET_STRIP",
        "STRIP_aarch64_apple_darwin",
        "STRIP_aarch64-apple-darwin",
    ] {
        let overridden = exports(project.env(target).arg("--meson").env(key, "custom"));
        assert!(!overridden.contains("STRIP"));
        assert!(!sibling(&overridden).exists());
        let dir = sibling(&overridden);
        assert!(
            !fs::read_to_string(dir.with_file_name("meson-cross.ini"))
                .unwrap()
                .contains("strip =")
        );
    }
    assert!(link.exists());
}

#[test]
fn msvc_consumes_mold_selectors_in_rustc_response_files() {
    let target = "x86_64-pc-windows-msvc";
    let project = Project::new(target);
    let root = project.0.path();
    fs::create_dir_all(root.join("crt/include")).unwrap();
    fs::create_dir_all(root.join("crt/lib/x86_64")).unwrap();
    let env = exports(project.env(target).env("CARGO_PORTABLE_MSVC_SDK", root));
    let wrapper = env
        .lines()
        .find_map(|s| s.strip_prefix("export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER="))
        .unwrap();
    let dir = root.join("custom tools");
    fs::create_dir(&dir).unwrap();
    let driver = dir.join("mold-link");
    let rsp = root.join("link.rsp");
    let text = format!(
        "\"-flavor\" \"link\"\r\n\"--ld-path={}\"\r\n\"C:\\two words\\ф.obj\" KERNEL32.LIB",
        driver.display()
    );
    let bytes: Vec<_> = "\u{feff}"
        .encode_utf16()
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    fs::write(&rsp, &bytes).unwrap();
    let mut cmd = Command::new(wrapper);
    cmd.arg(format!("@{}", rsp.display())).arg("-fuse-ld=lld");
    let out = cmd.output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("install mold 3.1.0"));
    fs::write(
        &driver,
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo 'mold 3.1.0 (compatible with link.exe)'; exit; fi
cat "${1#@}"
shift
printf '%s\n' "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&driver, fs::Permissions::from_mode(0o755)).unwrap();
    let args = exports(&mut cmd);
    assert!(
        args.starts_with("\"C:\\two words\\ф.obj\"\nKERNEL32.LIB\n"),
        "{args}"
    );
    assert!(args.contains("/libpath:") && args.contains("/Brepro"));
    for flag in ["-flavor", "-fuse-ld=", "--ld-path=", "/vfsoverlay:"] {
        assert!(!args.contains(flag), "{args}");
    }
    assert_eq!(fs::read(rsp).unwrap(), bytes);
}

#[test]
fn msvc_appends_manifest_tool_without_exposing_host_compilers() {
    let target = "x86_64-pc-windows-msvc";
    let project = Project::new(target);
    fs::create_dir_all(project.0.path().join("crt/include")).unwrap();
    fs::create_dir_all(project.0.path().join("crt/lib/x86_64")).unwrap();
    let mut cmd = project.env(target);
    cmd.env("CARGO_PORTABLE_MSVC_SDK", project.0.path());
    assert!(!exports(&mut cmd).contains("export PATH="));

    let mut doctor = project.command("doctor", target);
    doctor.env("CARGO_PORTABLE_MSVC_SDK", project.0.path());
    let needs_mt = |cmd: &mut Command| {
        String::from_utf8(cmd.output().unwrap().stdout)
            .unwrap()
            .contains("mt.exe or llvm-mt")
    };
    assert!(needs_mt(&mut doctor));
    let mt = project.0.path().join("llvm-mt-18");
    std::os::unix::fs::symlink(project.noop(), &mt).unwrap();
    assert!(!needs_mt(&mut doctor));
    let env = exports(&mut cmd);
    let bin = env
        .lines()
        .find_map(|s| s.strip_prefix("export PATH=\"$PATH\":"))
        .map(Path::new)
        .unwrap();
    assert_eq!(fs::read_link(bin.join("mt.exe")).unwrap(), mt);
    assert_eq!(fs::read_dir(bin).unwrap().count(), 1);
    let cmake = fs::read_to_string(bin.parent().unwrap().join("toolchain.cmake")).unwrap();
    assert!(cmake.contains(&format!("set(CMAKE_MT \"{}\"", mt.display())));
}

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

// Exercise the exported environment without requiring rustup targets or an SDK.
struct Project(PathBuf);

impl Project {
    fn new(target: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("portable-tools-{}-{target}", std::process::id()));
        fs::create_dir(&root).unwrap();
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
        Self(root)
    }

    fn noop(&self) -> PathBuf {
        self.0.join("noop")
    }

    fn env(&self, target: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cargo-portable"));
        cmd.current_dir(&self.0)
            .args(["portable", "env", "--target", target])
            .env_clear()
            .env("PATH", &self.0)
            .env("RUSTC", self.0.join("rustc"))
            .env("CLANG", self.noop())
            .env("CARGO_TARGET_DIR", self.0.join("real project/target"))
            .env("CARGO_PORTABLE_CACHE_DIR", self.0.join("cache"));
        cmd
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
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
fn make_tools_avoid_spaces_in_project_path() {
    let target = "wasm32-wasip1";
    let project = Project::new(target);
    for cache in ["cache", "space dir/cache é"] {
        let mut cmd = project.env(target);
        cmd.env("CARGO_PORTABLE_CACHE_DIR", project.0.join(cache))
            .env("TMPDIR", &project.0);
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
    let script = project.0.join("check.cmake");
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
    let strip = project.0.join("llvm-strip-18");
    std::os::unix::fs::symlink(project.noop(), &strip).unwrap();
    let sibling = |env: &str| {
        let cc = env
            .lines()
            .find_map(|s| s.strip_prefix("export CC_aarch64_apple_darwin="))
            .unwrap();
        Path::new(cc).with_file_name("strip")
    };
    let env = exports(&mut project.env(target));
    let link = sibling(&env);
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
        let overridden = exports(project.env(target).env(key, "custom"));
        assert!(!overridden.contains("STRIP"));
        assert!(!sibling(&overridden).exists());
    }
    assert!(link.exists());
}

#[test]
fn msvc_appends_manifest_tool_without_exposing_host_compilers() {
    let target = "x86_64-pc-windows-msvc";
    let project = Project::new(target);
    fs::create_dir_all(project.0.join("crt/include")).unwrap();
    fs::create_dir_all(project.0.join("crt/lib/x86_64")).unwrap();
    let mut cmd = project.env(target);
    cmd.env("CARGO_PORTABLE_MSVC_SDK", &project.0);
    assert!(!exports(&mut cmd).contains("export PATH="));

    let mt = project.0.join("llvm-mt-18");
    std::os::unix::fs::symlink(project.noop(), &mt).unwrap();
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

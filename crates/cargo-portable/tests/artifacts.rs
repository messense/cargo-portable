#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

struct Project(PathBuf);

impl Project {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("portable-{label}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn portable(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cargo-portable"));
        cmd.current_dir(&self.0)
            .env("CARGO_TARGET_DIR", self.0.join("target"))
            .env("CARGO_PORTABLE_BINDGEN", "0")
            .args(args);
        cmd
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn audit_skips_host_cdylib_but_requires_a_target_image() {
    let project = Project::new("host-cdylib");
    let dir = &project.0;
    fs::create_dir_all(dir.join("dep/src")).unwrap();
    fs::write(
        dir.join("dep/Cargo.toml"),
        r#"
        [package]
        name = "helper"
        version = "0.1.0"
        [lib]
        crate-type = ["cdylib", "rlib"]
    "#,
    )
    .unwrap();
    fs::write(dir.join("dep/src/lib.rs"), "").unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        r#"
        [workspace]
        [package]
        name = "app"
        version = "0.1.0"
        [build-dependencies]
        helper = { path = "dep" }
    "#,
    )
    .unwrap();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(dir.join("build.rs"), "fn main() {}").unwrap();
    fs::write(dir.join("src/lib.rs"), "").unwrap();
    fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
    let build = || {
        project.portable(&[
            "build",
            "--target",
            "x86_64-unknown-linux-gnu",
            "--audit",
            "--message-format=json",
        ])
    };
    let out = build().output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("libhelper.so"));
    assert!(
        stderr.contains("/debug/app:") && !stderr.contains("libhelper.so"),
        "{stderr}"
    );
    let out = build().arg("--lib").output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no executables or shared libraries"));
}

#[test]
fn install_rebuilds_for_stricter_pin_without_force() {
    let project = Project::new("install-pin");
    // Cargo always rebuilds --path installs. A local git source exercises
    // the same freshness check as a registry without needing a network.
    let package = project.0.join("pin-test");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(
        package.join("Cargo.toml"),
        "[package]\nname='pin-test'\nversion='1.0.0'\n",
    )
    .unwrap();
    // Non-path installs read Cargo home, not the caller's project flags.
    fs::create_dir(project.0.join(".cargo")).unwrap();
    fs::create_dir(project.0.join("home")).unwrap();
    fs::write(
        project.0.join(".cargo/config.toml"),
        "[build]\nrustflags=['--cfg','local_project']",
    )
    .unwrap();
    fs::write(
        project.0.join("home/config.toml"),
        "[build]\nrustflags=['--cfg','cargo_home']",
    )
    .unwrap();
    fs::write(
        package.join("src/main.rs"),
        "const _: () = assert!(cfg!(cargo_home) && !cfg!(local_project)); fn main() {}",
    )
    .unwrap();
    for args in [
        ["init", "-q"].as_slice(),
        &["add", "."],
        &["commit", "-qm", "fixture"],
    ] {
        let out = Command::new("git")
            .current_dir(&package)
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    let install = |target| {
        let out = project
            .portable(&[
                "install",
                "--git",
                &format!("file://{}", package.display()),
                "--debug",
                "--root",
                "root",
                "--target",
                target,
            ])
            .env("CARGO_HOME", project.0.join("home"))
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let low = "x86_64-unknown-linux-gnu.2.17";
    let audit = || {
        project
            .portable(&["audit", "--target", low, "root/bin/pin-test"])
            .output()
            .unwrap()
    };
    install("x86_64-unknown-linux-gnu.2.34");
    assert!(!audit().status.success());
    install(low);
    let out = audit();
    assert!(out.status.success(), "{out:?}");
}

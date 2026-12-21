//! Integration tests for the cargo-portable binary and its build outputs.

mod apple_archives;
mod apple_sdk;
mod audit_diff;
mod cargo;
mod compiler;
mod elf_audit;
mod elf_output;
mod macho;
mod nm;
mod offline;
mod sdk;
mod source_std;
mod wasm;
mod windows;
mod wrappers;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cargo-portable-binfmt-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cargo_portable_bin() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_cargo-portable"))
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn hello_manifest() -> PathBuf {
    workspace_root().join("tests/fixtures/hello/Cargo.toml")
}

/// Check for core instead of std on no_std targets.
fn target_installed(triple: &str) -> bool {
    let prefix = if triple == "wasm32v1-none" {
        "libcore-"
    } else {
        "libstd-"
    };
    let Ok(out) = Command::new("rustc")
        .args(["--print", "target-libdir", "--target", triple])
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    fs::read_dir(&dir).ok().is_some_and(|mut entries| {
        entries.any(|e| {
            e.ok().is_some_and(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with(prefix) && n.ends_with(".rlib"))
            })
        })
    })
}

fn build_hello(spec: &str, target_dir: &Path, extra_env: &[(&str, &str)]) -> PathBuf {
    let triple = spec.split('.').next().unwrap();
    let mut cmd = Command::new(cargo_portable_bin());
    cmd.args(["portable", "build", "--quiet", "--target", spec])
        .arg("--manifest-path")
        .arg(hello_manifest())
        .arg("--target-dir")
        .arg(target_dir)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("MACOSX_DEPLOYMENT_TARGET");
    for &(k, v) in extra_env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn cargo-portable");
    assert!(
        out.status.success(),
        "cargo-portable build --target {spec} failed (status {:?}):\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    let exe_name = if triple.contains("windows") {
        "hello.exe"
    } else if triple.starts_with("wasm32-") {
        "hello.wasm"
    } else {
        "hello"
    };
    let bin = target_dir.join(triple).join("debug").join(exe_name);
    assert!(bin.is_file(), "expected built binary at {}", bin.display());
    bin
}

fn audit(target: &str, file: &Path) -> (bool, String, String) {
    let out = Command::new(cargo_portable_bin())
        .args(["portable", "audit", "--target", target])
        .arg(file)
        .output()
        .expect("spawn cargo-portable audit");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn unquote_sh_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
    {
        inner.replace("'\\''", "'")
    } else {
        trimmed.to_string()
    }
}

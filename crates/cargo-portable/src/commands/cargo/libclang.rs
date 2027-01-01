//! Cargo.lock records packages, but not whether clang-sys links or loads libclang.

use std::ffi::OsString;
use std::process::{Command, Stdio};

use cargo_portable::Target;

// Unlike metadata's workspace-wide feature union, tree can distinguish build
// dependencies from target dependencies and honor package selection.
pub(super) fn uses_runtime(cmd: &str, targets: &[Target], args: &[OsString]) -> bool {
    let mut tree = Command::new(super::cargo());
    tree.args([
        "tree",
        "--color=never",
        "--prefix=none",
        "--format={p}\t{f}\t",
    ]);
    let mut dev = matches!(cmd, "test" | "t" | "bench" | "nextest");
    for target in targets {
        tree.args(["--target", &target.triple]);
    }
    let mut args = args.iter().take_while(|a| *a != "--");
    while let Some(arg) = args.next() {
        let flag = arg.as_encoded_bytes().split(|&b| b == b'=').next().unwrap();
        match flag {
            b"--manifest-path" | b"--config" | b"--features" | b"-F" | b"--package" | b"-p"
            | b"--exclude" => {
                tree.arg(arg);
                if flag.len() == arg.len() {
                    tree.args(args.next());
                }
            }
            b"--all-features"
            | b"--quiet"
            | b"-q"
            | b"--no-default-features"
            | b"--workspace"
            | b"--locked"
            | b"--offline"
            | b"--frozen" => {
                tree.arg(arg);
            }
            b"--all" => {
                tree.arg("--workspace");
            }
            b"--all-targets" | b"--tests" | b"--test" | b"--benches" | b"--bench"
            | b"--examples" | b"--example" => dev = true,
            _ if flag.starts_with(b"-F") || flag.starts_with(b"-p") => {
                tree.arg(arg);
            }
            _ => {}
        }
    }
    if !dev {
        tree.arg("--edges=normal,build");
    }
    // Cargo may fetch dependencies here. Keep progress and errors visible.
    let Ok(out) = tree.stderr(Stdio::inherit()).output() else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    // One environment applies to the whole build. Leave system discovery
    // alone if any instance needs a linkable development library.
    let mut found = false;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if line.starts_with("clang-sys v") {
            let features = line.split('\t').nth(1).unwrap_or_default();
            if !features.split(',').any(|f| f == "runtime") {
                return false;
            }
            found = true;
        }
    }
    found
}

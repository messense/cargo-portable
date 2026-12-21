use super::*;
use object::macho;
use serde_json::{Value, json};

pub(super) fn diff(previous: &Path, current: &Path) -> Value {
    let output = Command::new(cargo_portable_bin())
        .args(["portable", "audit", "--json", "--diff"])
        .arg(previous)
        .arg(current)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], true);
    assert_eq!(report["previous"], json!(previous));
    assert_eq!(report["current"], json!(current));
    report
}

#[test]
fn elf_release_requirements() {
    let dir = TempDir::new("audit diff");
    let Some(build) = elf_audit::elf_builder(dir.path()) else {
        return;
    };
    for (output, version, library, dtags) in [
        ("old", "2.9", "old.so", "--disable-new-dtags"),
        ("new", "2.17", "new.so", "--enable-new-dtags"),
    ] {
        fs::write(
            dir.path().join("versions"),
            format!("GLIBC_{version} {{ global: f; }};"),
        )
        .unwrap();
        build(
            "aarch64",
            library,
            "void f(void) {}",
            &["-shared", "--version-script=versions"],
        );
        build(
            "aarch64",
            output,
            "extern void f(void); void _start(void) { f(); }",
            &[
                library,
                dtags,
                "-rpath",
                "$ORIGIN/lib",
                "--dynamic-linker",
                &format!("/{output}/ld.so"),
            ],
        );
    }
    let old = dir.path().join("old");
    let new = dir.path().join("new");
    let report = diff(&old, &new);
    assert_eq!(report["format"], "elf");
    assert_eq!(report["has_regressions"], true);
    assert_eq!(
        report["changes"],
        json!([
            {"field":"min_glibc", "from":"2.9", "to":"2.17", "arch":null, "regression":true},
            {"field":"interpreter", "from":"/old/ld.so", "to":"/new/ld.so", "arch":null, "regression":true},
            {"field":"needed", "from":"old.so", "to":null, "arch":null, "regression":false},
            {"field":"needed", "from":null, "to":"new.so", "arch":null, "regression":false},
            {"field":"rpath", "from":["$ORIGIN/lib"], "to":[], "arch":null, "regression":false},
            {"field":"runpath", "from":[], "to":["$ORIGIN/lib"], "arch":null, "regression":false}
        ])
    );
    assert_eq!(diff(&new, &old)["changes"][0]["regression"], false);
    assert_eq!(diff(&old, &old)["changes"], json!([]));
    let text = Command::new(cargo_portable_bin())
        .args(["audit", "--diff"])
        .arg(old)
        .arg(new)
        .output()
        .unwrap();
    assert!(text.status.success());
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(
        text.contains("regression: min glibc: 2.9 -> 2.17")
            && text.contains("info: needed: added \"new.so\""),
        "{text}"
    );
}

#[test]
fn removing_an_elf_interpreter_depends_on_remaining_dependencies() {
    let dir = TempDir::new("diff-loader");
    let Some(build) = elf_audit::elf_builder(dir.path()) else {
        return;
    };
    build("aarch64", "libf.so", "void f(void) {}", &["-shared"]);
    let src = "extern void f(void); void _start(void) { f(); }";
    build(
        "aarch64",
        "old",
        src,
        &["libf.so", "--dynamic-linker=/lib/ld.so"],
    );
    build(
        "aarch64",
        "broken",
        src,
        &["libf.so", "--no-dynamic-linker"],
    );
    build("aarch64", "static", "void _start(void) {}", &["-static"]);
    let old = dir.path().join("old");
    let broken = diff(&old, &dir.path().join("broken"));
    assert_eq!(broken["has_regressions"], true);
    assert_eq!(
        broken["changes"],
        json!([
            {"field":"interpreter", "from":"/lib/ld.so", "to":null, "arch":null, "regression":true}
        ])
    );
    assert_eq!(
        diff(&old, &dir.path().join("static"))["has_regressions"],
        false
    );
}

#[test]
fn rejects_invalid_arguments_and_reports_input_errors() {
    for args in [
        vec![],
        vec!["a"],
        vec!["a", "b", "c"],
        vec!["a", "b", "--recursive"],
        vec!["--target=x86_64-unknown-linux-gnu", "a", "b"],
        vec!["a", "b", "--deny-absolute-rpath"],
    ] {
        let out = Command::new(cargo_portable_bin())
            .args(["audit", "--diff"])
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("audit --diff"));
    }
    let dir = TempDir::new("bad-diff");
    fs::write(dir.path().join("invalid"), b"not a binary").unwrap();
    fs::write(
        dir.path().join("valid"),
        thin(macho::CPU_TYPE_ARM64, 0, 0x0b0000),
    )
    .unwrap();
    check_error(
        dir.path(),
        "invalid",
        "valid",
        "previous binary: failed to audit invalid",
    );
    check_error(
        dir.path(),
        "valid",
        "missing",
        "current binary: failed to read missing",
    );
    if let Some(build) = elf_audit::elf_builder(dir.path()) {
        build("aarch64", "elf", "void _start(void) {}", &["-static"]);
        check_error(dir.path(), "valid", "elf", "same format");
    }
}

fn check_error(dir: &Path, old: &str, new: &str, expected: &str) {
    let out = Command::new(cargo_portable_bin())
        .current_dir(dir)
        .args(["audit", "--diff", old, new, "--json"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["ok"], false);
    assert!(
        report["errors"][0].as_str().unwrap().contains(expected),
        "{report}"
    );
}

fn thin(cpu: u32, subtype: u32, min: u32) -> Vec<u8> {
    [
        macho::MH_MAGIC_64,
        cpu,
        subtype,
        macho::MH_EXECUTE,
        1,
        16,
        0,
        0,
        macho::LC_VERSION_MIN_MACOSX,
        16,
        min,
        0x0f0000,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect::<Vec<_>>()
}

#[test]
fn compares_deployment_by_slice() {
    let dir = TempDir::new("macho-diff");
    let mut fat = fat_macho::FatWriter::new();
    fat.add(thin(macho::CPU_TYPE_X86_64, 3, 0x0a0f00)).unwrap();
    fat.add(thin(macho::CPU_TYPE_ARM64, 0, 0x0b0000)).unwrap();
    let mut bytes = Vec::new();
    fat.write_to(&mut bytes).unwrap();
    let old = dir.path().join("universal");
    let new = dir.path().join("arm");
    fs::write(&old, bytes).unwrap();
    fs::write(&new, thin(macho::CPU_TYPE_ARM64, 0, 0x0b0001)).unwrap();
    assert_eq!(
        diff(&old, &new)["changes"],
        json!([
            {"field":"min_macos", "arch":"aarch64", "from":"11.0", "to":"11.0.1", "regression":true},
            {"field":"slice", "arch":"x86_64", "from":"x86_64", "to":null, "regression":true}
        ])
    );
    assert_eq!(diff(&new, &old)["has_regressions"], false);
}

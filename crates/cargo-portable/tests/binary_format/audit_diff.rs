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

fn diff_text(previous: &Path, current: &Path) -> String {
    let output = Command::new(cargo_portable_bin())
        .args(["audit", "--diff"])
        .arg(previous)
        .arg(current)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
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
    let text = diff_text(&old, &new);
    assert!(
        text.contains("regression: min glibc: 2.9 -> 2.17")
            && text.contains("info: needed: added \"new.so\""),
        "{text}"
    );
}

#[test]
fn elf_runtime_floors_are_numeric_and_provider_specific() {
    let dir = TempDir::new("diff-runtime");
    let Some(build) = elf_audit::elf_builder(dir.path()) else {
        return;
    };
    // A higher version from a different provider must not mask the rise.
    fs::write(
        dir.path().join("versions"),
        "GLIBCXX_3.4.30 { global: other; };",
    )
    .unwrap();
    build(
        "aarch64",
        "other.so",
        "void other(void) {}",
        &["-shared", "--version-script=versions"],
    );
    for (name, patch) in [("old", 9), ("new", 10)] {
        fs::write(
            dir.path().join("versions"),
            format!(
                "GLIBCXX_3.4 {{ global: base; }};
                 GLIBCXX_3.4.{patch} {{ global: f; }};
                 CXXABI_1.3.{patch} {{ global: g; }};
                 GCC_{patch}.0.0 {{ global: h; }};
                 CXXABI_TM_1 {{ global: tm; }};"
            ),
        )
        .unwrap();
        build(
            "aarch64",
            "runtime.so",
            "void base(void) {} void f(void) {} void g(void) {} void h(void) {} void tm(void) {}",
            &["-shared", "--version-script=versions"],
        );
        build(
            "aarch64",
            name,
            "void base(void), f(void), g(void), h(void), other(void); void call(void) { base(); f(); g(); h(); other(); }",
            &["-shared", "runtime.so", "other.so"],
        );
    }
    let old = dir.path().join("old");
    let new = dir.path().join("new");
    let report = diff(&old, &new);
    let changes = report["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 3, "{report}");
    let text = diff_text(&old, &new);
    for (change, (from, to)) in changes.iter().zip([
        ("CXXABI_1.3.9", "CXXABI_1.3.10"),
        ("GCC_9.0.0", "GCC_10.0.0"),
        ("GLIBCXX_3.4.9", "GLIBCXX_3.4.10"),
    ]) {
        assert_eq!(change["field"], "runtime");
        assert_eq!(change["from"], json!({"library":"runtime.so", "name":from}));
        assert_eq!(change["to"], json!({"library":"runtime.so", "name":to}));
        assert_eq!(change["regression"], true);
        assert!(
            text.contains(&format!(
                "regression: runtime: {from} -> {to} from runtime.so"
            )),
            "{text}"
        );
    }
    assert_eq!(diff(&new, &old)["has_regressions"], false);
    build(
        "aarch64",
        "named",
        "void tm(void); void call(void) { tm(); }",
        &["-shared", "runtime.so"],
    );
    let named = dir.path().join("named");
    let report = diff(&new, &named);
    let changes = report["changes"].as_array().unwrap();
    let added: Vec<_> = changes.iter().filter(|c| c["regression"] == true).collect();
    assert_eq!(added.len(), 1, "{report}");
    assert_eq!(added[0]["to"]["name"], "CXXABI_TM_1");
    let text = diff_text(&new, &named);
    assert!(
        text.contains("regression: runtime: added CXXABI_TM_1 from runtime.so"),
        "{text}"
    );
    assert!(
        text.contains("info: runtime: removed GLIBCXX_3.4.30 from other.so"),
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
    let broken = dir.path().join("broken");
    let linked_statically = dir.path().join("static");
    let changes = diff(&linked_statically, &broken);
    assert_eq!(changes["changes"][0]["field"], "interpreter");
    assert_eq!(changes["changes"][0]["regression"], true);
    assert_eq!(diff(&broken, &linked_statically)["has_regressions"], false);
    assert_eq!(diff(&broken, &old)["has_regressions"], false);

    build(
        "aarch64",
        "pie",
        src,
        &["-pie", "libf.so", "--dynamic-linker=/lib/ld.so"],
    );
    build(
        "aarch64",
        "static-pie",
        "void _start(void) {}",
        &["-pie", "--no-dynamic-linker"],
    );
    build("aarch64", "shared", src, &["-shared", "libf.so"]);
    let pie = dir.path().join("pie");
    let static_pie = dir.path().join("static-pie");
    let shared = dir.path().join("shared");
    assert_eq!(diff(&old, &pie)["changes"], json!([]));
    assert_eq!(diff(&linked_statically, &static_pie)["changes"], json!([]));
    assert_eq!(diff(&static_pie, &pie)["has_regressions"], true);
    assert_eq!(diff(&pie, &static_pie)["has_regressions"], false);
    for executable in [&old, &pie, &static_pie] {
        for (a, b) in [(executable, &shared), (&shared, executable)] {
            let report = diff(a, b);
            assert_eq!(report["changes"][0]["field"], "elf_kind", "{report}");
            assert_eq!(report["changes"][0]["regression"], true);
        }
    }
}

#[test]
fn android_api_and_loader_changes_are_directional() {
    let dir = TempDir::new("diff-android");
    let Some(build) = elf_audit::elf_builder(dir.path()) else {
        return;
    };
    fs::write(
        dir.path().join("versions"),
        "LIBC_R { global: memfd_create; };",
    )
    .unwrap();
    build(
        "aarch64",
        "libc.so",
        "void memfd_create(void) {}",
        &["-shared", "--version-script=versions"],
    );
    for (name, api, binding, page, pack) in [
        ("old", 21, "__attribute__((weak))", 16384, "none"),
        ("new", 30, "", 4096, "relr"),
        ("loader", 30, "__attribute__((weak))", 4096, "relr"),
        ("import", 30, "", 4096, "none"),
        ("unversioned", 30, "", 4096, "none"),
    ] {
        if name == "unversioned" {
            build(
                "aarch64",
                "libc.so",
                "void memfd_create(void) {}",
                &["-shared"],
            );
        }
        let src = format!(
            r#"
            asm(".pushsection .note.android.ident,\"a\",%note\n.balign 4\n.long 8,4,1\n.asciz \"Android\"\n.long {api}\n.popsection");
            static int value; int *addr = &value;
            extern void memfd_create(void) {binding}; void call(void) {{ memfd_create(); }}
        "#
        );
        build(
            "aarch64",
            name,
            &src,
            &[
                "-shared",
                "libc.so",
                "--hash-style=both",
                "-z",
                &format!("max-page-size={page}"),
                &format!("--pack-dyn-relocs={pack}"),
            ],
        );
    }
    let old = dir.path().join("old");
    let new = dir.path().join("new");
    let report = diff(&old, &new);
    let text = diff_text(&old, &new);
    assert!(
        text.contains("info: android import: removed weak memfd_create@LIBC_R (libc.so, API 30)"),
        "{text}"
    );
    assert!(
        text.contains("regression: android import: added memfd_create@LIBC_R (libc.so, API 30)"),
        "{text}"
    );
    let regressions: Vec<_> = report["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["regression"] == true)
        .map(|c| c["field"].as_str().unwrap())
        .collect();
    assert_eq!(
        regressions,
        [
            "android_declared_api",
            "android_import",
            "android_unaligned_16k",
            "android_loader_api"
        ],
        "{report}"
    );
    assert_eq!(diff(&new, &old)["has_regressions"], false);
    assert_eq!(diff(&old, &old)["changes"], json!([]));
    // Switching the reason API 30 is required doesn't raise the floor.
    let loader = dir.path().join("loader");
    let import = dir.path().join("import");
    assert_eq!(diff(&loader, &import)["has_regressions"], false);
    assert_eq!(diff(&import, &loader)["has_regressions"], false);
    let text = diff_text(&import, &dir.path().join("unversioned"));
    assert!(
        text.contains(
            "info: android import: added memfd_create (unversioned, possibly libc.so, API 30)"
        ),
        "{text}"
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
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stderr.is_empty(), "{out:?}");
    assert_eq!(
        report,
        json!({"previous":old, "current":new, "ok":false,
        "errors":[report["errors"][0]]})
    );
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
    assert_eq!(
        diff(&new, &new),
        json!({"previous":new, "current":new,
        "ok":true, "errors":[], "format":"macho", "has_regressions":false, "changes":[]})
    );
    assert_eq!(diff(&new, &old)["has_regressions"], false);
    let ios = dir.path().join("ios");
    let mut bytes = thin(macho::CPU_TYPE_ARM64, 0, 0x0b0001);
    bytes[32..36].copy_from_slice(&macho::LC_VERSION_MIN_IPHONEOS.to_le_bytes());
    fs::write(&ios, bytes).unwrap();
    assert_eq!(diff(&new, &ios)["has_regressions"], true);
    assert_eq!(diff(&ios, &new)["has_regressions"], false);
    let text = diff_text(&ios, &new);
    assert!(
        text.contains("aarch64: min macos: unknown -> 11.0.1"),
        "{text}"
    );
    assert!(text.contains("in comparable requirements"), "{text}");
}

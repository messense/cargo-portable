use super::*;
use object::{Architecture, LittleEndian, Object as _, read::pe::PeFile64};

#[test]
fn msvc_links_with_mold() {
    let triple = "x86_64-pc-windows-msvc";
    let target = cargo_portable::Target::parse(triple).unwrap();
    if !target_installed(triple)
        || cross_sysroot::msvc_sdk::locate(&target).is_err()
        || cross_sysroot::toolchain::which("mold-link").is_none()
    {
        eprintln!("skipping MSVC mold: needs rust-std, the x64 MSVC SDK and mold-link");
        return;
    }
    let dir = TempDir::new("msvc-link");
    let exe = build_hello(
        triple,
        dir.path(),
        &[("RUSTFLAGS", "-Clink-arg=-fuse-ld=mold -Cdebuginfo=2")],
    );
    let (ok, out, err) = audit(triple, &exe);
    assert!(ok, "{out}{err}");
    // The linker's CodeView compiler record distinguishes mold from an LLD fallback.
    let pdb = fs::read(exe.with_extension("pdb")).unwrap();
    assert!(pdb.windows(6).any(|w| w == b"\0mold\0"));
    #[cfg(windows)]
    assert!(Command::new(&exe).status().unwrap().success());

    if cross_sysroot::clang::find(&target).is_err() {
        eprintln!("skipping standalone MSVC link: no C compiler");
        return;
    }
    fs::write(
        dir.path().join("main.c"),
        "#include <windows.h>\nint main(void) { return !GetCurrentProcessId(); }",
    )
    .unwrap();
    let output = Command::new(cargo_portable_bin())
        .current_dir(dir.path())
        .env("CARGO_PORTABLE_VERBOSE", "1")
        .args([
            "cc",
            "--target",
            triple,
            "main.c",
            "-lKeRnEl32",
            "--ld-path=mold-link",
            "-o",
            "C app.exe",
        ])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && log.contains("cargo-portable: mold-link "),
        "{log}"
    );
    assert!(audit(triple, &dir.path().join("C app.exe")).0);
}

#[test]
fn audit_pe_executables() {
    let dir = TempDir::new("audit-pe");
    let mut previous: Option<(PathBuf, &str)> = None;
    for (triple, arch, runtime) in [
        ("i686-pc-windows-gnu", "x86 (32-bit PE exe", "MSVCRT"),
        ("i686-pc-windows-gnullvm", "x86 (32-bit PE exe", "UCRT"),
        ("x86_64-pc-windows-gnu", "x86_64 (64-bit PE exe", "MSVCRT"),
        (
            "aarch64-pc-windows-gnullvm",
            "aarch64 (64-bit PE exe",
            "UCRT",
        ),
    ] {
        if !target_installed(triple) {
            eprintln!("skipping {triple}: rustup target is not installed");
            continue;
        }
        let exe = build_hello(triple, dir.path(), &[]);
        if triple == "i686-pc-windows-gnullvm" {
            let bytes = fs::read(&exe).unwrap();
            let pe = object::File::parse(&*bytes).unwrap();
            assert!(
                pe.imports()
                    .unwrap()
                    .iter()
                    .any(|import| import.name() == b"_fpreset")
            );
            #[cfg(windows)]
            assert!(Command::new(&exe).status().unwrap().success());
        }
        let (ok, out, err) = audit(triple, &exe);
        assert!(ok, "{out}{err}");
        assert!(
            out.contains(arch) && out.contains("console (declared version"),
            "{out}"
        );
        assert!(
            out.contains(runtime) && out.to_ascii_lowercase().contains("kernel32.dll"),
            "{out}"
        );
        if triple.starts_with("i686-") {
            let other = if triple.ends_with("-gnu") {
                "i686-pc-windows-gnullvm"
            } else {
                "i686-pc-windows-gnu"
            };
            let (ok, out, err) = audit(other, &exe);
            assert!(
                !ok && err.contains("MSVCRT") && err.contains("UCRT"),
                "{out}{err}"
            );
        }
        assert!(!audit("x86_64-unknown-linux-gnu", &exe).0);
        if let Some((old, old_arch)) = previous {
            let report = audit_diff::diff(&old, &exe);
            assert_eq!(
                report["changes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["field"] == "architecture" && c["regression"] == true),
                old_arch != arch
            );
            if old_arch != arch {
                assert_eq!(report["has_regressions"], true);
            }
        }
        previous = Some((exe, arch));
    }
}

#[test]
fn arm64ec_uses_hybrid_libraries_and_audits_as_ec() {
    let triple = "arm64ec-pc-windows-msvc";
    let target = cargo_portable::Target::parse(triple).unwrap();
    assert_eq!(
        cross_sysroot::msvc_sdk::arch_dir(&target).unwrap(),
        "aarch64"
    );
    assert_eq!(target.clang_triple(), triple);
    if !target_installed(triple) || cross_sysroot::msvc_sdk::locate(&target).is_err() {
        eprintln!("skipping ARM64EC link: needs rust-std and the ARM64 MSVC SDK");
        return;
    }
    let dir = TempDir::new("audit-ec");
    let exe = build_hello(triple, dir.path(), &[]);
    let (ok, out, err) = audit(triple, &exe);
    assert!(
        ok && out.contains("arm64ec (64-bit PE exe, machine 0x8664)"),
        "{out}{err}"
    );
    assert!(!audit("x86_64-pc-windows-msvc", &exe).0);
    assert!(!audit("aarch64-pc-windows-msvc", &exe).0);
}

#[test]
fn arm64ec_archive_indexes_thunks_but_not_their_weak_imports() {
    use cross_sysroot::ar;
    let triple = "arm64ec-pc-windows-msvc";
    let target = cargo_portable::Target::parse(triple).unwrap();
    let Ok(clang) = cross_sysroot::clang::find(&target) else {
        eprintln!("skipping ARM64EC archive: no suitable clang");
        return;
    };
    let dir = TempDir::new("ec-archive");
    fs::write(
        dir.path().join("call.c"),
        "extern int imported(int); int caller(int x) { return imported(x); }",
    )
    .unwrap();
    let output = clang
        .command()
        .current_dir(dir.path())
        .args(["-target", triple, "-c", "call.c", "-o", "call.obj"])
        .output()
        .unwrap();
    if !output.status.success() {
        eprintln!(
            "skipping ARM64EC archive: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let obj = fs::read(dir.path().join("call.obj")).unwrap();
    if !obj.starts_with(&object::pe::IMAGE_FILE_MACHINE_ARM64EC.to_le_bytes()) {
        eprintln!("skipping ARM64EC archive: compiler emitted a different machine");
        return;
    }
    let bytes = ar::encode(&[("call.obj".into(), obj)], ar::Kind::Coff).unwrap();
    // The object itself contains both names. Only inspect the preceding archive index.
    let archive = object::read::archive::ArchiveFile::parse(&*bytes).unwrap();
    let member = archive.members().last().unwrap().unwrap();
    assert_eq!(member.name(), b"call.obj");
    let index = &bytes[..member.file_range().0 as usize];
    let indexed = |name: &[u8]| index.windows(name.len()).any(|s| s == name);
    assert!(indexed(b"#caller\0"));
    assert!(indexed(b"#imported$exit_thunk\0"));
    assert!(!indexed(b"#imported\0"));
}

#[test]
fn audit_pe_delay_load_and_json_errors() {
    use serde_json::{Value, json};

    let triple = "x86_64-pc-windows-msvc";
    let Ok(clang) = cross_sysroot::clang::find(&cargo_portable::Target::parse(triple).unwrap())
    else {
        eprintln!("skipping PE DLL: no clang or zig compiler available");
        return;
    };
    let dir = TempDir::new("audit-dll");
    let run = |cmd: &mut Command| {
        let out = cmd.current_dir(dir.path()).output().unwrap();
        assert!(
            out.status.success(),
            "{cmd:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };
    // Link a real delay directory without requiring the Windows SDK or running the DLL.
    let tc = cargo_portable::Toolchain::detect().unwrap();
    for (lib, symbol) in [
        ("libwinpthread-1", "pthread_self"),
        ("VCRUNTIME140_1", "__CxxFrameHandler4"),
    ] {
        fs::write(
            dir.path().join("imports.def"),
            format!("LIBRARY {lib}.dll\nEXPORTS\n{symbol}\n"),
        )
        .unwrap();
        run(tc.lld("link").args([
            "/lib",
            "/machine:x64",
            "/def:imports.def",
            &format!("/out:{lib}.lib"),
        ]));
    }
    fs::write(
        dir.path().join("plugin.c"),
        r#"
        __declspec(dllimport) void pthread_self(void);
        __declspec(dllimport) void __CxxFrameHandler4(void);
        void __delayLoadHelper2(void) {}
        __declspec(dllexport) void probe(void) { pthread_self(); __CxxFrameHandler4(); }
    "#,
    )
    .unwrap();
    run(clang
        .command()
        .args(["-target", triple, "-c", "plugin.c", "-o", "plugin.obj"]));
    run(tc.lld("link").args([
        "/dll",
        "/noentry",
        "/nodefaultlib",
        "/subsystem:windows,6.3",
        "/delayload:VCRUNTIME140_1.dll",
        "plugin.obj",
        "libwinpthread-1.lib",
        "VCRUNTIME140_1.lib",
        "/out:plugin.dll",
    ]));
    let dll = dir.path().join("plugin.dll");
    assert!(audit("x86_64-pc-windows-gnu", &dll).0);
    assert!(!audit("arm64ec-pc-windows-msvc", &dll).0);
    assert!(!audit("aarch64-pc-windows-msvc", &dll).0);
    run(tc.lld("link").args([
        "/dll",
        "/noentry",
        "/nodefaultlib",
        "plugin.obj",
        "libwinpthread-1.lib",
        "VCRUNTIME140_1.lib",
        "/out:eager.dll",
    ]));
    let report = audit_diff::diff(&dll, &dir.path().join("eager.dll"));
    assert_eq!(report["has_regressions"], false);
    assert_eq!(
        report["changes"],
        json!([
            {"field":"imports", "arch":null, "from":null, "to":"vcruntime140_1.dll", "regression":false},
            {"field":"delay_imports", "arch":null, "from":"vcruntime140_1.dll", "to":null, "regression":false}
        ])
    );
    let mut bytes = fs::read(&dll).unwrap();
    let mut recased = bytes.clone();
    for name in ["libwinpthread-1.dll", "VCRUNTIME140_1.dll"] {
        let start = recased
            .windows(name.len())
            .position(|s| s.eq_ignore_ascii_case(name.as_bytes()))
            .unwrap();
        recased[start] ^= 0x20; // Toggle the first ASCII letter in each import table.
    }
    let other = dir.path().join("recased.dll");
    fs::write(&other, recased).unwrap();
    assert_eq!(audit_diff::diff(&dll, &other)["changes"], json!([]));

    // Corrupt only the delay descriptor's DLL name RVA.
    let pe = PeFile64::parse(&*bytes).unwrap();
    let (offset, _) = pe
        .data_directory(object::pe::IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT)
        .unwrap()
        .file_range(&pe.section_table())
        .unwrap();
    bytes[offset as usize + 4..offset as usize + 8].fill(0xff);
    fs::write(dir.path().join("bad.dll"), bytes).unwrap();
    fs::write(dir.path().join("bad.exe"), b"MZ").unwrap();
    let out = Command::new(cargo_portable_bin())
        .current_dir(dir.path())
        .args([
            "portable",
            "audit",
            "--json",
            "--target",
            triple,
            "bad.exe",
            "bad.dll",
            "plugin.obj",
            "plugin.dll",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let reports: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reports.len(), 4);
    for (report, path) in reports.iter().zip(["bad.exe", "bad.dll", "plugin.obj"]) {
        assert_eq!(report["file"], path);
        assert_eq!(report["ok"], false);
        assert_eq!(report.as_object().unwrap().len(), 3);
        assert!(!report["errors"].as_array().unwrap().is_empty());
    }
    assert_eq!(
        reports[3],
        json!({
            "file":"plugin.dll", "target":triple, "ok":true, "errors":[],
            "format":"pe", "kind":"dll", "arch":"x86_64", "machine":0x8664, "bits":64, "endian":"little",
            "subsystem":"Windows GUI", "subsystem_version":"6.3",
            "imports":["libwinpthread-1.dll"], "delay_imports":["VCRUNTIME140_1.dll"],
            "runtimes":[{"family":"MinGW", "library":"libwinpthread-1.dll"}, {"family":"MSVC", "library":"VCRUNTIME140_1.dll"}]
        })
    );
}

#[test]
fn windows_mingw_vfs_overlay_and_zero_timestamp() {
    let triple = "x86_64-pc-windows-gnu";
    if !target_installed(triple) {
        eprintln!("skipping {triple}: rustup target `{triple}` is not installed");
        return;
    }
    let target = cargo_portable::Target::parse(triple).unwrap();
    if cross_sysroot::clang::find(&target).is_err() {
        eprintln!("skipping {triple}: no clang or zig compiler available");
        return;
    }

    let tmp = TempDir::new("mingw-pe");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();

    let env_out = Command::new(cargo_portable_bin())
        .args(["portable", "env", "--shell", "sh", "--target", triple])
        .arg("--manifest-path")
        .arg(hello_manifest())
        .env("CARGO_TARGET_DIR", &target_dir)
        .output()
        .expect("spawn cargo-portable env");
    assert!(
        env_out.status.success(),
        "cargo-portable env --target {triple} failed:\n{}",
        String::from_utf8_lossy(&env_out.stderr)
    );
    let stdout = String::from_utf8(env_out.stdout).expect("env UTF-8");
    let cc_wrapper = stdout
        .lines()
        .find_map(|line| line.strip_prefix("export CC_x86_64_pc_windows_gnu="))
        .map(unquote_sh_value)
        .unwrap_or_else(|| panic!("CC_x86_64_pc_windows_gnu missing from env output:\n{stdout}"));

    // Mixed-case `<Windows.h>` exercises the case-insensitive VFS overlay on
    // case-sensitive Linux/macOS hosts (mingw-w64 ships lowercase `windows.h`).
    let src = tmp.path().join("probe.c");
    let helper = tmp.path().join("helper.c");
    let exe = tmp.path().join("probe.exe");
    fs::write(&helper, "int check(unsigned long n) { return n == 0; }\n").unwrap();
    fs::write(
        &src,
        "#include <Windows.h>\n#include <dinput.h>\nint check(unsigned long);\nint main(void) { return check(GUID_XAxis.Data1); }\n",
    )
    .unwrap();

    let compile_out = Command::new(&cc_wrapper)
        .env_remove("CARGO_MAKEFLAGS")
        .env_remove("MAKEFLAGS")
        .arg(&src)
        .arg("-ldxguid")
        .arg(&helper)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("spawn cc wrapper");
    assert!(
        compile_out.status.success(),
        "one-step MinGW C build with <Windows.h> failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&compile_out.stdout),
        String::from_utf8_lossy(&compile_out.stderr),
    );

    let bytes = fs::read(&exe).expect("read PE executable");
    let pe = PeFile64::parse(&*bytes).expect("parse PE64");
    assert_eq!(pe.architecture(), Architecture::X86_64);
    assert_eq!(
        pe.nt_headers()
            .file_header
            .time_date_stamp
            .get(LittleEndian),
        0,
        "PE COFF TimeDateStamp must be 0 (--no-insert-timestamp)"
    );
}

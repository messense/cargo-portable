use super::*;
use crate::{Bsd, android, darwin, env_vars, mingw};
use std::{env, process::Command};

pub(super) fn check_paths(report: &Inventory) -> Result<()> {
    assert!(report.prepared);
    assert!(report.paths.keys().eq(report.materials.keys()));
    assert!(serde_json::to_value(report)?.get("paths").is_none());
    for (key, path) in &report.paths {
        assert_eq!(report.materials[key].sha256, hex_sha256(&fs::read(path)?));
    }
    Ok(())
}

fn files(dir: &Path, names: &[&str]) -> Result<()> {
    for name in names {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, name)?;
    }
    Ok(())
}

#[test]
fn installed_and_generated_candidates() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut tc = Toolchain::detect_read_only()?;
    tc.target_root = Some(root.join("private toolchain"));
    let probe = Probe::from(&tc);
    let wasi = Target::parse("wasm32-wasip1")?;
    let dir = tc.target_libdir(&wasi.triple).join("self-contained");
    assert!(!collect_at(&probe, &wasi, root, None)?.prepared);
    assert!(!dir.exists());
    files(
        &dir,
        &["crt1-command.o", "libc.a", "libunwind.a", "other.a"],
    )?;
    let report = collect_at(&probe, &wasi, root, None)?;
    check_paths(&report)?;
    assert_eq!(report.materials.len(), 3);
    assert_eq!(report.materials["self-contained/libc.a"].role, Role::Libc);
    let unwind = &report.materials["self-contained/libunwind.a"];
    assert_eq!(unwind.role, Role::Unwinder);
    assert_eq!(unwind.source.as_ref().unwrap().component, "libunwind");
    assert!(report.gaps.iter().any(|gap| gap.contains("libunwind")));

    let target = Target::parse("armv7-unknown-freebsd")?;
    let key = crate::bsd_key(&target, &cache::hash(crate::bsd::database(Bsd::FreeBsd)));
    cache::checked_entry(
        root,
        &key,
        |_| Ok(()),
        |dir| {
            files(dir, &["Scrt1.o", "crtbeginS.o", "libc.so.7"])?;
            ar::write(
                &dir.join("libc_nonshared.a"),
                &[
                    ("atomic.o".into(), vec![1]),
                    ("__aeabi_read_tp.o".into(), vec![2]),
                ],
                ar::Kind::Gnu,
            )
        },
    )?;
    let report = collect_at(&probe, &target, root, None)?;
    check_paths(&report)?;
    assert_eq!(report.materials["sysroot/libc.so.7"].role, Role::LinkStub);
    for (key, path) in [
        ("sysroot/Scrt1.o", "bsd/crt.rs"),
        ("sysroot/crtbeginS.o", "elf.rs"),
    ] {
        let source = report.materials[key].source.as_ref().unwrap();
        assert_eq!(source.path.as_deref(), Some(path), "{key}");
    }
    let members = &report.materials["sysroot/libc_nonshared.a"].members;
    assert_eq!(
        members[0].source.as_ref().unwrap().basis,
        Basis::DeclaredPort
    );
    assert_eq!(
        members[1].source.as_ref().unwrap().path.as_deref(),
        Some("gnu_arch.rs")
    );

    let target = Target::parse("x86_64-pc-windows-gnu")?;
    files(
        &tc.target_libdir(&target.triple),
        &["self-contained/crt2.o", "self-contained/dllcrt2.o"],
    )?;
    let dir = cache::checked_entry(
        root,
        &mingw::cache_key(&tc, &target),
        |_| Ok(()),
        |dir| {
            files(
                dir,
                &["crt2.o", "libmsvcrt.a", "libkernel32.a", "libunrelated.a"],
            )?;
            ar::write(
                &dir.join("libportable_atomic.a"),
                &[("atomic.o".into(), vec![3])],
                ar::Kind::Gnu,
            )
        },
    )?;
    let report = collect_at(&probe, &target, root, None)?;
    check_paths(&report)?;
    assert_eq!(report.materials.len(), 5);
    assert!(report.paths.contains_key("self-contained/dllcrt2.o"));
    assert_eq!(report.paths["sysroot/crt2.o"], dir.join("crt2.o"));
    assert_eq!(
        report.materials["sysroot/libmsvcrt.a"].role,
        Role::MixedRuntime
    );
    assert_eq!(
        report.materials["sysroot/libkernel32.a"].role,
        Role::LinkStub
    );
    fs::write(dir.join("libmsvcrt.a"), b"changed")?;
    assert!(collect_at(&probe, &target, root, None).is_err());
    Ok(())
}

#[test]
fn sdk_candidates() -> Result<()> {
    // Never change the process environment of concurrent tests.
    const CHILD: &str = "CROSS_SYSROOT_TEST_TEMP_SDK";
    let Some(root) = env::var_os(CHILD) else {
        let root = tempfile::tempdir()?;
        let status = Command::new(env::current_exe()?)
            .args(["--exact", "inventory::tests::adapters::sdk_candidates"])
            .env(CHILD, root.path())
            .env_remove(env_vars::SDKROOT)
            .env_remove(env_vars::CARGO_PORTABLE_MSVC_SDK)
            .env_remove(env_vars::CARGO_PORTABLE_ANDROID_BACKEND)
            .env_remove(env_vars::CARGO_PORTABLE_ANDROID_SYSROOT)
            .env(env_vars::ANDROID_NDK_HOME, root.path())
            .status()?;
        assert!(status.success());
        return Ok(());
    };
    let root = Path::new(&root);
    let probe = Toolchain::probe_read_only()?;
    let check = |spec: &str, key: &str, expected| -> Result<()> {
        let report = collect_at(&probe, &Target::parse(spec)?, root, None)?;
        check_paths(&report)?;
        assert_eq!(report.materials[key].role, expected);
        assert!(
            report.materials[key]
                .source
                .as_ref()
                .unwrap()
                .declared_license
                .is_none()
        );
        assert!(!report.gaps.is_empty());
        assert!(report.paths.keys().all(|k| !k.contains("ignored")));
        Ok(())
    };
    let cache = |key: &str, names: &[&str]| {
        cache::checked_entry(root, key, |_| Ok(()), |dir| files(dir, names))
    };
    let mac = "aarch64-apple-darwin";
    cache(
        &darwin::sdk_inputs(&Target::parse(mac)?, &[])?.0,
        &["usr/lib/libSystem.tbd", "usr/lib/ignored.tbd"],
    )?;
    check(mac, "sdk/usr/lib/libSystem.tbd", Role::LinkStub)?;
    cache(
        "msvc-sdk/14_10-x86_64",
        &[
            "crt/lib/x86_64/libcmt.lib",
            "sdk/lib/um/x86_64/ignored.lib",
            "sdk/lib/ucrt/x86_64/ucrt.lib",
        ],
    )?;
    fs::write(root.join("msvc-sdk/current"), "14_10")?;
    check(
        "x86_64-pc-windows-msvc",
        "msvc/crt/libcmt.lib",
        Role::StaticRuntime,
    )?;
    check(
        "x86_64-pc-windows-msvc",
        "msvc/ucrt/ucrt.lib",
        Role::LinkStub,
    )?;
    cache(
        &android::pack_key(),
        &[
            "usr/lib/riscv64-linux-android/libunwind.a",
            "usr/lib/riscv64-linux-android/35/libc.so",
        ],
    )?;
    check(
        "riscv64-linux-android.35",
        "android-portable/libunwind.a",
        Role::Unwinder,
    )?;
    let host = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        env::consts::OS
    };
    let prebuilt = root.join(format!("toolchains/llvm/prebuilt/{host}-x86_64"));
    files(
        &prebuilt,
        &[
            "sysroot/usr/include/jni.h",
            "sysroot/usr/lib/arm-linux-androideabi/24/libc.so",
            "lib/clang/21/lib/linux/libclang_rt.builtins-arm-android.a",
        ],
    )?;
    files(root, &["meta/platforms.json"])?;
    fs::write(root.join("source.properties"), "Pkg.Revision = 28.0")?;
    fs::write(root.join("meta/platforms.json"), r#"{"min":21,"max":35}"#)?;
    fs::create_dir(prebuilt.join("bin"))?;
    for tool in ["clang", "llvm-ar", "llvm-ranlib"] {
        fs::write(
            android::tool(&prebuilt.join("sysroot"), tool),
            b"not executable",
        )?;
    }
    check(
        "armv7-linux-androideabi.24",
        "android-ndk/24/libc.so",
        Role::LinkStub,
    )?;
    check(
        "armv7-linux-androideabi.24",
        "android-ndk/clang/21/libclang_rt.builtins-arm-android.a",
        Role::CompilerRt,
    )
}

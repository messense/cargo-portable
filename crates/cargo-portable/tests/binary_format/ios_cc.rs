use super::*;
use object::read::macho::{LoadCommandVariant, MachOFile64};
use object::{Architecture, LittleEndian, Object as _, macho};

fn cc(target: &str) -> Command {
    let mut cmd = Command::new(cargo_portable_bin());
    cmd.args(["cc", "--offline", "--target", target])
        .env_remove("SDKROOT")
        .env_remove("IPHONEOS_DEPLOYMENT_TARGET");
    cmd
}

#[test]
#[cfg(all(target_os = "macos", not(feature = "embedded-clang")))]
fn default_ios_driver_bypasses_xcselect() {
    let out = cc("aarch64-apple-ios")
        .env_remove("CLANG")
        .env("PATH", "/usr/bin:/bin")
        .args(["-E", "-v", "-x", "c", "-"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{log}");
    assert!(
        !log.contains("/usr/local/include") && !log.contains("MacOSX.sdk"),
        "{log}"
    );
}

#[test]
fn requires_matching_sdk_for_links_and_valid_deployment() {
    for (target, args, expected) in [
        ("aarch64-apple-ios", vec!["probe.o"], "iPhoneOS"),
        ("x86_64-apple-ios", vec!["probe.c"], "iPhoneSimulator"),
        (
            "aarch64-apple-ios-sim.13.0",
            vec!["-c"],
            "requires iOS 14.0",
        ),
        (
            "aarch64-apple-ios.15.0",
            vec!["--target=aarch64-apple-ios.16.0"],
            "conflicting deployment",
        ),
        (
            "aarch64-apple-ios.15.0",
            vec!["-c", "-isysroot"],
            "SDK path",
        ),
    ] {
        let out = cc(target).args(args).output().unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(expected),
            "{out:?}"
        );
    }
}

#[test]
fn rejects_flags_that_can_retarget_ios_before_invoking_clang() {
    for target in [
        "x86_64-apple-ios.10.0",
        "aarch64-apple-ios.10.0",
        "aarch64-apple-ios-sim.14.0",
    ] {
        for flag in [
            "-m16",
            "-m32",
            "-mx32",
            "-maix32",
            "-miamcu",
            "-mbig-endian",
            "-EB",
            "-mabi=ilp32",
        ] {
            let out = cc(target).args([flag, "-c", "probe.c"]).output().unwrap();
            assert!(
                !out.status.success()
                    && String::from_utf8_lossy(&out.stderr)
                        .contains(&format!("{flag} conflicts with {target}")),
                "{out:?}"
            );
        }
    }
}

fn check(path: &Path, arch: Architecture, platform: u32, linked: bool) {
    let bytes = fs::read(path).unwrap();
    let file = MachOFile64::<LittleEndian>::parse(&*bytes).unwrap();
    assert_eq!(file.architecture(), arch);
    let mut commands = file.macho_load_commands().unwrap();
    let mut versions = Vec::new();
    while let Some(cmd) = commands.next().unwrap() {
        if let LoadCommandVariant::BuildVersion(v) = cmd.variant().unwrap() {
            versions.push((v.platform.get(LittleEndian), v.minos.get(LittleEndian)));
            if linked {
                assert_eq!(v.sdk.get(LittleEndian), 0x120200);
            }
        }
    }
    assert_eq!(versions, [(platform, 0x0f0201)]);
}

#[test]
fn standalone_c_device_and_simulators() {
    let dir = TempDir::new("ios-cc");
    let root = dir.path();
    let sdk = root.join("Test SDK");
    fs::create_dir_all(sdk.join("usr/lib")).unwrap();
    fs::create_dir_all(sdk.join("usr/include")).unwrap();
    fs::write(sdk.join("SDKSettings.json"), r#"{"Version":"18.2"}"#).unwrap();
    fs::write(
        sdk.join("usr/include/probe.h"),
        "#include <stddef.h>\nsize_t probe(void);",
    )
    .unwrap();
    fs::write(
        root.join("main.c"),
        "#include <probe.h>\nint main(void) { return probe(); }\n",
    )
    .unwrap();
    fs::write(
        root.join("probe.c"),
        "#include <stddef.h>\nsize_t probe(void) { return __ENVIRONMENT_IPHONE_OS_VERSION_MIN_REQUIRED__; }\n",
    )
    .unwrap();
    for (triple, tbd, arch, id) in [
        (
            "aarch64-apple-ios",
            "arm64-ios",
            Architecture::Aarch64,
            macho::PLATFORM_IOS,
        ),
        (
            "aarch64-apple-ios-sim",
            "arm64-ios-simulator",
            Architecture::Aarch64,
            macho::PLATFORM_IOSSIMULATOR,
        ),
        (
            "x86_64-apple-ios",
            "x86_64-ios-simulator",
            Architecture::X86_64,
            macho::PLATFORM_IOSSIMULATOR,
        ),
    ] {
        let target = cargo_portable::apple::Platform::find(triple).unwrap();
        let Ok(clang) = cross_sysroot::clang::for_apple_driver(triple, None, |_, _| {}) else {
            eprintln!("skipping {triple}: missing clang");
            continue;
        };
        if !clang
            .command()
            .current_dir(root)
            .arg(format!("--target={}", target.clang_triple()))
            // Test only the backend, not the driver's builtin header setup.
            .args(["-c", "-x", "c", "-", "-o", "backend.o"])
            .stdin(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            eprintln!("skipping {triple}: missing clang backend");
            continue;
        }
        eprintln!("checking {triple}");
        let run = |cmd: &mut Command| {
            let out = cmd.current_dir(root).output().unwrap();
            assert!(out.status.success(), "{cmd:?}: {out:?}");
            out.stdout
        };
        let spec = format!("{triple}.15.2.1");
        let pp = run(cc(triple)
            .env("IPHONEOS_DEPLOYMENT_TARGET", "15.2.1")
            .args(["-E", "probe.c"]));
        assert!(String::from_utf8_lossy(&pp).contains("150201"));
        run(cc(&spec).args(["-S", "probe.c", "-o", "probe.s"]));
        assert!(
            fs::read_to_string(root.join("probe.s"))
                .unwrap()
                .contains("_probe")
        );
        run(cc(&spec).env("IPHONEOS_DEPLOYMENT_TARGET", "bad").args([
            "-miphoneos-version-min=13.0",
            "-m64",
            "-MT",
            "-m32",
            "-MMD",
            "-c",
            "probe.c",
            "-o",
            "probe.o",
        ]));
        check(&root.join("probe.o"), arch, id, false);
        fs::write(sdk.join("usr/lib/libSystem.tbd"), format!("--- !tapi-tbd\ntbd-version: 4\ntargets: [ {tbd} ]\ninstall-name: '/usr/lib/libSystem.B.dylib'\nexports:\n  - targets: [ {tbd} ]\n    symbols: [ dyld_stub_binder ]\n...\n")).unwrap();
        run(cc(&spec)
            .env("SDKROOT", &sdk)
            .args(["-c", "main.c", "-o", "main.o"]));
        run(cc(&spec)
            .env("SDKROOT", &sdk)
            .env("CLANG", root.join("absent"))
            .args(["main.o", "probe.o", "-o", "separate"]));
        check(&root.join("separate"), arch, id, true);
        run(cc(&spec)
            .env("SDKROOT", root.join("absent"))
            .arg("-isysroot")
            .arg(&sdk)
            .args([
                "main.c",
                "probe.o",
                "-Wl,-platform_version,macos,13.0,13.0",
                "-o",
                "combined",
            ]));
        check(&root.join("combined"), arch, id, true);
    }
}

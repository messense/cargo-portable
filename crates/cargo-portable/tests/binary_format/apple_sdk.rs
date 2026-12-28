use super::*;
use object::read::macho::{LoadCommandVariant, MachHeader as _, MachOFile64};
use object::{Architecture, Endianness, LittleEndian, Object as _, macho};

#[test]
fn invalid_sdkroot_names_the_missing_directory() {
    let triple = "aarch64-apple-darwin";
    if !target_installed(triple)
        || cross_sysroot::clang::find(&cargo_portable::Target::parse(triple).unwrap()).is_err()
    {
        return;
    }
    let dir = TempDir::new("missing-sdkroot");
    let out = Command::new(cargo_portable_bin())
        .args(["portable", "cc", "--target", triple, "-c", "probe.c"])
        .env("SDKROOT", dir.path().join("absent.sdk"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("SDKROOT")
            && stderr.contains("absent.sdk")
            && stderr.contains("fetch-macos-sdk"),
        "{stderr}"
    );
}

#[test]
fn macos_default_frameworks_follow_the_deployment_target() {
    if !target_installed("aarch64-apple-darwin") || !target_installed("x86_64-apple-darwin") {
        return;
    }
    let dir = TempDir::new("macos-stubs");
    let sysroot = |spec: &str| {
        let mut cmd = Command::new(cargo_portable_bin());
        cmd.args(["sysroot", "--target", spec])
            .env("CARGO_PORTABLE_CACHE_DIR", dir.path())
            .env_remove("SDKROOT")
            .env_remove("MACOSX_DEPLOYMENT_TARGET");
        cmd
    };
    let roots = |cmd: &mut Command| {
        let output = cmd.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(PathBuf::from)
            .collect::<Vec<_>>()
    };
    let intel = roots(&mut sysroot("x86_64-apple-darwin")).remove(0);
    for (framework, symbol) in [
        ("CoreAudio", "_AudioHardwareDestroyProcessTap"),
        ("IOKit", "_kIOMainPortDefault"),
        ("Security", "_SecTrustCopyCertificateChain"),
    ] {
        let path = format!("System/Library/Frameworks/{framework}.framework/{framework}.tbd");
        assert!(
            !fs::read_to_string(intel.join(path))
                .unwrap()
                .contains(symbol)
        );
    }
    let big_sur = roots(&mut sysroot("aarch64-apple-darwin")).remove(0);
    let types =
        "System/Library/Frameworks/UniformTypeIdentifiers.framework/UniformTypeIdentifiers.tbd";
    assert!(!intel.join(types).exists());
    assert!(big_sur.join(types).is_file());
    let notifications =
        "System/Library/Frameworks/UserNotifications.framework/UserNotifications.tbd";
    assert!(!intel.join(notifications).exists());
    assert!(
        roots(&mut sysroot("x86_64-apple-darwin.10.14"))[0]
            .join(notifications)
            .is_file()
    );
    let capture = "System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit.tbd";
    assert!(
        !roots(&mut sysroot("aarch64-apple-darwin.12.2"))[0]
            .join(capture)
            .exists()
    );
    let screen = |spec| fs::read_to_string(roots(&mut sysroot(spec))[0].join(capture)).unwrap();
    assert!(!screen("aarch64-apple-darwin.12.3").contains("_SCStreamFrameInfoScreenRect"));
    assert!(screen("aarch64-apple-darwin.13.1").contains("_SCStreamFrameInfoScreenRect"));
    assert_eq!(
        roots(&mut sysroot("universal2-apple-darwin")),
        [big_sur.clone(), big_sur.clone()]
    );
    let io = "System/Library/Frameworks/IOKit.framework/IOKit.tbd";
    assert!(
        !fs::read_to_string(big_sur.join(io))
            .unwrap()
            .contains("_kIOMainPortDefault")
    );
    let monterey = roots(&mut sysroot("x86_64-apple-darwin.12.0")).remove(0);
    assert!(
        fs::read_to_string(monterey.join(io))
            .unwrap()
            .contains("_kIOMainPortDefault")
    );
    let audio = "System/Library/Frameworks/CoreAudio.framework/CoreAudio.tbd";
    let sonoma = roots(&mut sysroot("aarch64-apple-darwin.14.1")).remove(0);
    assert!(
        !fs::read_to_string(sonoma.join(audio))
            .unwrap()
            .contains("_AudioHardwareCreateProcessTap")
    );
    let taps = roots(&mut sysroot("aarch64-apple-darwin.14.2")).remove(0);
    assert!(
        fs::read_to_string(taps.join(audio))
            .unwrap()
            .contains("_AudioHardwareCreateProcessTap")
    );
    let security = fs::read_to_string(
        monterey.join("System/Library/Frameworks/Security.framework/Security.tbd"),
    )
    .unwrap();
    // The export blocks, each as (targets, symbols), that list `symbol`.
    let blocks = |symbol: &str| {
        security
            .split("\n  - targets:")
            .skip(1)
            .map(|block| block.split_once(']').unwrap())
            .filter(|(_, symbols)| symbols.contains(symbol))
            .map(|(targets, _)| targets.to_owned())
            .collect::<Vec<_>>()
    };
    let shared = blocks("_SecTrustCopyCertificateChain");
    assert!(
        shared
            .iter()
            .any(|t| t.contains("x86_64-macos") && t.contains("arm64-macos")),
        "{shared:?}"
    );
    let legacy = blocks("_SecCertificateCopyPublicKey$LEGACYMAC");
    assert!(
        !legacy.is_empty() && legacy.iter().all(|t| !t.contains("x86_64")),
        "{legacy:?}"
    );
    assert_eq!(
        roots(sysroot("x86_64-apple-darwin").env("MACOSX_DEPLOYMENT_TARGET", "12")),
        [monterey]
    );
    assert_eq!(
        roots(sysroot("x86_64-apple-darwin").env("MACOSX_DEPLOYMENT_TARGET", "14.2")),
        [taps]
    );
    assert_eq!(
        roots(sysroot("aarch64-apple-darwin").env("SDKROOT", &intel)),
        [intel]
    );
}

#[test]
fn macos_builtin_sdk_links_framework_imports_and_objc_properties() {
    let dir = TempDir::new("macos-doc-frameworks");
    let src = dir.path().join("main.m");
    fs::write(
        &src,
        r#"__attribute__((objc_root_class)) @interface Example
        @property(nonatomic, copy) id value;
        @end
        @implementation Example
        @end
        int main(void) { return 0; }
        "#,
    )
    .unwrap();
    for triple in ["aarch64-apple-darwin", "x86_64-apple-darwin"] {
        let target = cross_sysroot::Target::parse(triple).unwrap();
        if !target_installed(triple) || cross_sysroot::clang::find(&target).is_err() {
            continue;
        }
        let mut cmd = Command::new(cargo_portable_bin());
        cmd.args([
            "cc",
            "--offline",
            "--target",
            &format!("{triple}.12.3"),
            "-lobjc",
        ]);
        for (framework, symbol) in [
            ("CoreBluetooth", "_CBAdvertisementDataLocalNameKey"),
            ("CoreLocation", "_CLLocationCoordinate2DIsValid"),
            ("CoreMIDI", "_MIDIClientCreate"),
            ("LocalAuthentication", "_LAErrorDomain"),
            ("ScreenCaptureKit", "_SCStreamErrorDomain"),
            ("ServiceManagement", "_SMJobBless"),
            ("UserNotifications", "_UNErrorDomain"),
        ] {
            cmd.args(["-framework", framework])
                .arg(format!("-Wl,-u,{symbol}"));
        }
        let out = cmd
            .arg(&src)
            .arg("-o")
            .arg(dir.path().join("main"))
            .env("CARGO_PORTABLE_CACHE_DIR", dir.path())
            .env_remove("SDKROOT")
            .env_remove("MACOSX_DEPLOYMENT_TARGET")
            .output()
            .unwrap();
        assert!(out.status.success(), "{triple}: {out:?}");
    }
}

#[test]
fn macos_builtin_sdk_links_camera_constants_and_application_services_reexports() {
    let dir = TempDir::new("macos-framework-imports");
    // The hello fixture links CoreGraphics and CoreText directly, masking missing re-exports.
    let src = dir.path().join("main.c");
    fs::write(&src, "int main(void) { return 0; }\n").unwrap();
    for triple in ["aarch64-apple-darwin", "x86_64-apple-darwin"] {
        let target = cross_sysroot::Target::parse(triple).unwrap();
        if !target_installed(triple) || cross_sysroot::clang::find(&target).is_err() {
            continue;
        }
        for (framework, symbols) in [
            (
                "AVFoundation",
                &[
                    "_AVCaptureExposureDurationCurrent",
                    "_AVCaptureExposureTargetBiasCurrent",
                    "_AVCaptureISOCurrent",
                    "_AVMediaTypeMetadataObject",
                ][..],
            ),
            (
                "ApplicationServices",
                &[
                    "_CGMainDisplayID",
                    "_CTGetCoreTextVersion",
                    "_CGImageSourceGetTypeID",
                ][..],
            ),
        ] {
            let out = Command::new(cargo_portable_bin())
                .args(["cc", "--target", triple, "-framework", framework])
                .args(symbols.iter().map(|s| format!("-Wl,-u,{s}")))
                .arg(&src)
                .arg("-o")
                .arg(dir.path().join("main"))
                .env("CARGO_PORTABLE_CACHE_DIR", dir.path())
                .env_remove("SDKROOT")
                .env_remove("MACOSX_DEPLOYMENT_TARGET")
                .output()
                .unwrap();
            assert!(out.status.success(), "{triple} {framework}: {out:?}");
        }
    }
}

#[test]
fn macos_intel_uniform_types_only_weak_loads_before_big_sur() {
    let triple = "x86_64-apple-darwin";
    if !target_installed(triple) {
        return;
    }
    let dir = TempDir::new("uniform-types");
    let build = |spec: &str, flags: &str| {
        Command::new(cargo_portable_bin())
            .args(["build", "--target", spec, "--manifest-path"])
            .arg(hello_manifest())
            .env("CARGO_TARGET_DIR", dir.path())
            .env_remove("SDKROOT")
            .env_remove("MACOSX_DEPLOYMENT_TARGET")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env(
                "RUSTFLAGS",
                format!("-lframework=UniformTypeIdentifiers {flags}"),
            )
            .output()
            .unwrap()
    };
    let loads = |out: std::process::Output| {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let bytes = fs::read(dir.path().join(triple).join("debug/hello")).unwrap();
        let file = MachOFile64::<Endianness>::parse(&*bytes).unwrap();
        let endian = file.endian();
        let mut cmds = file
            .macho_header()
            .load_commands(endian, &*bytes, 0)
            .unwrap();
        let mut loads = Vec::new();
        while let Some(cmd) = cmds.next().unwrap() {
            if let Some(lib) = cmd.dylib().unwrap()
                && cmd.string(endian, lib.dylib.name).unwrap() == b"/System/Library/Frameworks/UniformTypeIdentifiers.framework/Versions/A/UniformTypeIdentifiers"
            {
                loads.push(cmd.cmd());
            }
        }
        loads
    };
    // Like rfd's objc2 dependency, request the framework without importing symbols.
    assert_eq!(loads(build(triple, "")), [macho::LC_LOAD_WEAK_DYLIB]);
    let import = "-Clink-arg=-Wl,-u,_UTTypeData";
    let out = build(triple, import);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("--target x86_64-apple-darwin.11.0"),
        "{stderr}"
    );
    assert!(!stderr.contains("fetch-macos-sdk"));
    assert_eq!(
        loads(build("x86_64-apple-darwin.11.0", import)),
        [macho::LC_LOAD_DYLIB]
    );
}

#[test]
fn missing_macos_framework_suggests_sdkroot() {
    let triple = "aarch64-apple-darwin";
    if !target_installed(triple) {
        return;
    }
    let dir = TempDir::new("missing-framework");
    let out = Command::new(cargo_portable_bin())
        .args(["portable", "build", "--target", triple, "--manifest-path"])
        .arg(hello_manifest())
        .env("CARGO_TARGET_DIR", dir.path())
        .env_remove("SDKROOT")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env("RUSTFLAGS", "-lframework=MissingTestFramework")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("framework not found"), "{stderr}");
    assert!(
        stderr.contains("SDKROOT") && stderr.contains("cargo portable fetch-macos-sdk"),
        "{stderr}"
    );
}

#[test]
fn ios_rejects_invalid_deployment_and_combined_platforms() {
    for (spec, extra, expected) in [
        ("aarch64-apple-ios.9.3", "--lib", "requires iOS 10.0"),
        ("x86_64-apple-ios.9.3", "--lib", "requires iOS 10.0"),
        ("aarch64-apple-ios-sim.13.9", "--lib", "requires iOS 14.0"),
        ("aarch64-apple-ios.15.256", "--lib", "invalid iOS"),
        ("aarch64-apple-ios", "--lib", "IPHONEOS_DEPLOYMENT_TARGET"),
        (
            "aarch64-apple-ios",
            "--target=aarch64-apple-ios-sim",
            "separately",
        ),
    ] {
        let out = Command::new(cargo_portable_bin())
            .args(["portable", "build", "--target", spec, extra])
            .env("IPHONEOS_DEPLOYMENT_TARGET", "bad")
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(expected),
            "{out:?}"
        );
    }
}

pub(super) fn staticlib_fixture() -> TempDir {
    let dir = TempDir::new("apple-staticlib");
    fs::write(
        dir.path().join("Cargo.toml"),
        r#"
[workspace]
[package]
name = "probe"
version = "0.1.0"
edition = "2021"
[lib]
path = "lib.rs"
crate-type = ["staticlib"]
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("lib.rs"),
        r#"
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" { fn CFAbsoluteTimeGetCurrent() -> f64; }
#[no_mangle]
pub extern "C" fn now() -> f64 { unsafe { CFAbsoluteTimeGetCurrent() } }
"#,
    )
    .unwrap();
    dir
}

#[test]
fn apple_preflights_final_links_without_rejecting_workspace_members() {
    let root = staticlib_fixture();
    let manifest = root.path().join("Cargo.toml");
    let mixed = fs::read_to_string(&manifest)
        .unwrap()
        .replace("[\"staticlib\"]", "[\"staticlib\", \"cdylib\"]");
    fs::write(&manifest, &mixed).unwrap();
    fs::create_dir(root.path().join("src")).unwrap();
    fs::write(root.path().join("src/main.rs"), "fn main() {}").unwrap();
    let triple = "aarch64-apple-ios-sim";
    let build = |args: &[&str]| {
        Command::new(cargo_portable_bin())
            .current_dir(root.path())
            .args(["build", "--target", triple])
            .args(args)
            .env_remove("IPHONEOS_DEPLOYMENT_TARGET")
            .output()
            .unwrap()
    };
    for (args, diagnostic) in [
        (&["--lib"][..], "crate-type `cdylib`"),
        (&[], "src/main.rs"),
        (&["--bin", "probe"], "binary targets"),
        (&["--bins"], "binary targets"),
    ] {
        let out = build(args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success()
                && stderr.contains(diagnostic)
                && stderr.contains("staticlib")
                && !stderr.contains("Compiling"),
            "{out:?}"
        );
    }
    if !target_installed(triple) {
        return;
    }
    fs::write(
        &manifest,
        mixed.replace(
            "[workspace]",
            "[workspace]\nmembers = ['mobile']\ndefault-members = ['mobile']",
        ),
    )
    .unwrap();
    fs::create_dir(root.path().join("mobile")).unwrap();
    fs::write(
        root.path().join("mobile/Cargo.toml"),
        r#"
[package]
name = "mobile"
version = "0.1.0"
edition = "2021"
[lib]
path = "../lib.rs"
crate-type = ["staticlib"]
"#,
    )
    .unwrap();
    let out = build(&["--lib"]);
    assert!(out.status.success(), "{out:?}");
    fs::write(
        &manifest,
        mixed.replace("[workspace]", "[workspace]\nmembers = ['mobile']"),
    )
    .unwrap();
    let out = build(&["--lib", "-p", "mobile"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn ios_staticlib_tracks_platform_and_deployment_changes() {
    let dir = staticlib_fixture();
    let mut simulators = Vec::new();
    for (triple, platform, arch) in [
        ("aarch64-apple-ios", 2, Architecture::Aarch64),
        ("aarch64-apple-ios-sim", 7, Architecture::Aarch64),
        ("x86_64-apple-ios", 7, Architecture::X86_64),
    ] {
        if !target_installed(triple) {
            continue;
        }
        for (suffix, expected) in [(".10.0", 0x0a0000), (".15.0", 0x0f0000), ("", 0x100301)] {
            if suffix == ".10.0" && arch != Architecture::X86_64 {
                continue;
            }
            let out = Command::new(cargo_portable_bin())
                .current_dir(dir.path())
                .args([
                    "portable",
                    "build",
                    "--audit",
                    "--lib",
                    "--target-dir",
                    "out",
                ])
                .arg(format!("--target={triple}{suffix}"))
                .env("IPHONEOS_DEPLOYMENT_TARGET", "16.3.1")
                .env_remove("SDKROOT")
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("Audited"));
            let path = dir.path().join(format!("out/{triple}/debug/libprobe.a"));
            let bytes = fs::read(&path).unwrap();
            let archive = object::read::archive::ArchiveFile::parse(&*bytes).unwrap();
            let mut latest = 0;
            for member in archive.members() {
                let data = member.unwrap().data(&bytes[..]).unwrap();
                let file = MachOFile64::<LittleEndian>::parse(data).unwrap();
                assert_eq!(file.architecture(), arch);
                let mut commands = file.macho_load_commands().unwrap();
                while let Some(cmd) = commands.next().unwrap() {
                    let version = match cmd.variant().unwrap() {
                        LoadCommandVariant::BuildVersion(v) => {
                            assert_eq!(v.platform.get(LittleEndian), platform);
                            v.minos.get(LittleEndian)
                        }
                        LoadCommandVariant::VersionMin(v) => {
                            assert_eq!(cmd.cmd(), macho::LC_VERSION_MIN_IPHONEOS);
                            v.version.get(LittleEndian)
                        }
                        _ => continue,
                    };
                    latest = latest.max(version);
                }
            }
            assert_eq!(latest, expected);
            let (ok, text, stderr) = audit(&format!("{triple}.16.3.0"), &path);
            assert_eq!(ok, !suffix.is_empty(), "{text}{stderr}");
            if ok {
                assert!(
                    text.contains(&format!("min iOS:      {}", &suffix[1..])),
                    "{text}"
                );
            } else {
                assert!(stderr.contains("archive requires iOS 16.3.1"), "{stderr}");
                if platform == 7 {
                    let member = archive.members().next().unwrap().unwrap();
                    simulators.push((
                        format!("{triple}.o"),
                        member.data(&bytes[..]).unwrap().to_vec(),
                    ));
                }
                if arch == Architecture::X86_64 {
                    let out = Command::new(cargo_portable_bin())
                        .args(["audit", "--json", "--target=aarch64-apple-ios-sim.16.3.1"])
                        .arg(&path)
                        .output()
                        .unwrap();
                    assert!(!out.status.success());
                    let reports: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
                    assert_eq!(reports[0]["arch"], "x86_64");
                    assert_eq!(reports[0]["platform"], triple);
                }
            }
        }
    }
    if simulators.len() == 2 {
        let mixed = dir.path().join("mixed.a");
        cross_sysroot::ar::write(&mixed, &simulators, cross_sysroot::ar::Kind::Darwin).unwrap();
        let (ok, text, stderr) = audit("aarch64-apple-ios-sim.16.3.1", &mixed);
        assert!(
            !ok && stderr.contains("mixed Apple objects"),
            "{text}{stderr}"
        );
    }
    let device = dir.path().join("out/aarch64-apple-ios/debug/libprobe.a");
    let sim = dir
        .path()
        .join("out/aarch64-apple-ios-sim/debug/libprobe.a");
    if device.exists() && sim.exists() {
        let out = Command::new(cargo_portable_bin())
            .args(["audit", "--json", "--target=aarch64-apple-ios-sim.16.3.1"])
            .args([device, sim])
            .output()
            .unwrap();
        assert!(!out.status.success());
        let reports: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reports[0]["ok"], false);
        assert_eq!(reports[0]["platform"], "aarch64-apple-ios");
        assert_eq!(reports[1]["ok"], true);
        assert_eq!(reports[1]["format"], "ios-archive");
        assert_eq!(reports[1]["min_ios"], "16.3.1");
        assert_eq!(reports[1]["target"], "aarch64-apple-ios-sim.16.3.1");
    }
}

#[test]
fn macos_native_driver_ignores_cc_rs_default_minimum() {
    let triple = "x86_64-apple-darwin";
    if !target_installed(triple)
        || cross_sysroot::clang::find(&cargo_portable::Target::parse(triple).unwrap()).is_err()
    {
        return;
    }
    let dir = TempDir::new("macos-cc-default");
    fs::write(dir.path().join("probe.c"), "#if __ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__ != 101200\n#error wrong minimum\n#endif\n").unwrap();
    let out = Command::new(cargo_portable_bin())
        .current_dir(dir.path())
        .env_remove("MACOSX_DEPLOYMENT_TARGET")
        .args([
            "cc",
            "--target",
            triple,
            "-mmacosx-version-min=10.7",
            "-Werror=overriding-option",
            "-c",
            "probe.c",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn macos_builtin_sdk_checks_strong_libsystem_imports_after_linking() {
    let target = cross_sysroot::Target::parse("aarch64-apple-darwin").unwrap();
    if !target_installed(&target.triple) || cross_sysroot::clang::find(&target).is_err() {
        return;
    }
    let dir = TempDir::new("macos-libsystem");
    let src = dir.path().join("main.c");
    let bin = dir.path().join("main");
    fs::write(
        &src,
        r#"
        #ifdef WEAK
        __attribute__((weak_import))
        #endif
        extern int mkfifoat(int, const char *, unsigned short);
        int main(void) {
            #ifdef WEAK
            if (!mkfifoat) return 0;
            #endif
            return mkfifoat(-1, "fifo", 0600);
        }
    "#,
    )
    .unwrap();
    let link = |version: &str, weak: bool| {
        let mut cmd = Command::new(cargo_portable_bin());
        cmd.env_remove("SDKROOT").args([
            "cc",
            "--target",
            &format!("aarch64-apple-darwin.{version}"),
        ]);
        if weak {
            cmd.arg("-DWEAK");
        }
        cmd.arg(&src).arg("-o").arg(&bin).output().unwrap()
    };
    let old = link("12.6.1", false);
    assert!(!old.status.success(), "{old:?}");
    assert!(
        String::from_utf8_lossy(&old.stderr).contains(
            "_mkfifoat from /usr/lib/libSystem.B.dylib has a deployment floor of macOS 13.0"
        ),
        "{old:?}"
    );
    assert!(!bin.exists());
    let weak = link("12.6.1", true);
    assert!(weak.status.success(), "{weak:?}");
    let current = link("13.0", false);
    assert!(current.status.success(), "{current:?}");
}

#[test]
fn macos_header_audit_preserves_the_public_structs_and_json() {
    use cargo_portable::macho::{Audit, Slice};
    let audit = Audit {
        slices: vec![Slice {
            arch: "x86_64",
            min_macos: None,
            dylibs: vec![],
            rpaths: vec![],
        }],
    };
    assert_eq!(
        audit.json(),
        serde_json::json!({"format":"macho", "slices":[
            {"arch":"x86_64", "min_macos":null, "dylibs":[], "rpaths":[]}
        ]})
    );
}

#[test]
fn darwin_response_files_take_precedence_over_dyld_tokens() {
    let target = cross_sysroot::Target::parse("aarch64-apple-darwin").unwrap();
    if cross_sysroot::clang::find(&target).is_err() {
        return;
    }
    let dir = TempDir::new("dyld-response");
    fs::write(dir.path().join("probe.c"), "int probe;").unwrap();
    for name in ["loader_path", "executable_path"] {
        // Only the driver can interpret -c, before the linker expands its own files.
        fs::write(dir.path().join(name), format!("-c probe.c -o {name}.o")).unwrap();
        let out = Command::new(cargo_portable_bin())
            .current_dir(dir.path())
            .env_remove("SDKROOT")
            .args(["cc", "--target", &target.triple, &format!("@{name}")])
            .output()
            .unwrap();
        assert!(out.status.success(), "{name}: {out:?}");
        assert!(dir.path().join(format!("{name}.o")).is_file());
    }
}

#[test]
fn macos_checks_the_linkers_actual_output_and_preserves_weak_imports() {
    let target = cross_sysroot::Target::parse("aarch64-apple-darwin.12.6.1").unwrap();
    if !target_installed(&target.triple) || cross_sysroot::clang::find(&target).is_err() {
        return;
    }
    let dir = TempDir::new("macos-imports");
    let run = |args: &[&str]| {
        Command::new(cargo_portable_bin())
            .current_dir(dir.path())
            .env_remove("SDKROOT")
            .args(["cc", "--target", "aarch64-apple-darwin.12.6.1"])
            .args(args)
            .output()
            .unwrap()
    };
    fs::write(
        dir.path().join("sql.c"),
        r#"
        #ifdef WEAK
        __attribute__((weak_import))
        #endif
        extern int sqlite3_error_offset(void *);
        int offset(void *db) {
            #ifdef WEAK
            if (!sqlite3_error_offset) return -1;
            #endif
            return sqlite3_error_offset(db);
        }
    "#,
    )
    .unwrap();
    for (obj, flag) in [("weak.o", "-DWEAK"), ("strong.o", "-UWEAK")] {
        let out = run(&["-c", "sql.c", flag, "-o", obj]);
        assert!(out.status.success(), "{out:?}");
    }
    let sentinel = dir.path().join("a.out");
    fs::write(&sentinel, b"unrelated").unwrap();
    fs::write(dir.path().join("out.rsp"), "-o 'actual output.dylib'").unwrap();
    let output = dir.path().join("actual output.dylib");
    let weak = run(&[
        "-dynamiclib",
        "-install_name",
        "@rpath/weak.dylib",
        "-rpath",
        "@loader_path",
        "-Xlinker",
        "-rpath",
        "-Xlinker",
        "@executable_path",
        "weak.o",
        "-lsqlite3",
        "-Wl,@out.rsp",
    ]);
    assert!(weak.status.success(), "{weak:?}");
    let report =
        cargo_portable::macho::DeploymentAudit::parse(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(
        report.headers().slices[0].rpaths,
        ["@loader_path", "@executable_path"]
    );
    assert!(report.warnings(None).is_empty());
    assert_eq!(
        report.json_for_target(None)["slices"][0]["import_audit"]["findings"][0]["weak"],
        true
    );
    for flags in ["-Wl,@out.rsp", "-Wl,-rpath,-help,@out.rsp"] {
        let strong = run(&["-dynamiclib", "strong.o", "-lsqlite3", flags]);
        assert!(!strong.status.success(), "{strong:?}");
        assert!(
            String::from_utf8_lossy(&strong.stderr).contains("strong import _sqlite3_error_offset"),
            "{strong:?}"
        );
        assert!(!output.exists());
        assert_eq!(fs::read(&sentinel).unwrap(), b"unrelated");
    }
    let dash = dir.path().join("-");
    fs::write(&dash, b"unrelated").unwrap();
    let stdout = run(&["-dynamiclib", "weak.o", "-lsqlite3", "-o", "-"]);
    assert!(stdout.status.success());
    assert!(
        cargo_portable::macho::DeploymentAudit::parse(&stdout.stdout)
            .unwrap()
            .warnings(None)
            .is_empty()
    );
    let rejected = run(&["-dynamiclib", "strong.o", "-lsqlite3", "-o", "-"]);
    assert!(!rejected.status.success() && rejected.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("strong import _sqlite3_error_offset")
    );
    assert_eq!(fs::read(&dash).unwrap(), b"unrelated");

    let caller = dir.path().join("caller.dep");
    fs::write(&caller, b"stale").unwrap();
    let query = run(&[
        "-dynamiclib",
        "weak.o",
        "-Wl,--version,-dependency_info,caller.dep",
    ]);
    assert!(
        query.status.success() && !query.stdout.is_empty(),
        "{query:?}"
    );
    assert_eq!(fs::read(&caller).unwrap(), b"stale");
    #[cfg(target_os = "linux")]
    {
        let mut piped = Command::new(cargo_portable_bin())
            .current_dir(dir.path())
            .env_remove("SDKROOT")
            .args([
                "cc",
                "--target",
                "aarch64-apple-darwin.12.6.1",
                "-dynamiclib",
                "strong.o",
                "-lsqlite3",
                "-Wl,@/dev/stdin",
            ])
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(
            &mut piped.stdin.take().unwrap(),
            b"-dependency_info pipe.dep @out.rsp",
        )
        .unwrap();
        let result = piped.wait_with_output().unwrap();
        assert!(
            !result.status.success()
                && String::from_utf8_lossy(&result.stderr)
                    .contains("strong import _sqlite3_error_offset"),
            "{result:?}"
        );
        assert!(!output.exists());
    }
    for obj in ["weak.o", "strong.o"] {
        let out = run(&[
            "-dynamiclib",
            obj,
            "-lsqlite3",
            "-Wl,-dependency_info,missing/report,@out.rsp",
        ]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("warning: writing dependency info"),
            "{stderr}"
        );
        assert_eq!(out.status.success(), obj == "weak.o", "{stderr}");
        assert_eq!(output.exists(), obj == "weak.o");
        assert_eq!(
            stderr.contains("strong import _sqlite3_error_offset"),
            obj == "strong.o"
        );
    }
    for encode in [u16::to_le_bytes, u16::to_be_bytes] {
        let args = "\u{feff}-o utf\u{a0}output.dylib"
            .encode_utf16()
            .flat_map(encode)
            .collect::<Vec<_>>();
        fs::write(dir.path().join("utf.rsp"), args).unwrap();
        let out = run(&["-dynamiclib", "weak.o", "-lsqlite3", "-Wl,@utf.rsp"]);
        assert!(out.status.success(), "{out:?}");
        fs::remove_file(dir.path().join("utf\u{a0}output.dylib")).unwrap();
    }
    let dep_stdout = run(&[
        "-dynamiclib",
        "weak.o",
        "-lsqlite3",
        "-Wl,-dependency_info,-,@out.rsp",
    ]);
    assert!(
        dep_stdout.status.success() && dep_stdout.stdout.ends_with(b"\x40actual output.dylib\0")
    );
    for (flags, name) in [("@out.rsp", "actual output.dylib"), ("-o,-", "-")] {
        let rejected = run(&[
            "-dynamiclib",
            "strong.o",
            "-lsqlite3",
            &format!("-Wl,-dependency_info,-,{flags}"),
        ]);
        assert!(!rejected.status.success());
        assert_eq!(rejected.stdout.first(), Some(&0x00)); // ld64 version record, not Mach-O
        assert!(
            rejected
                .stdout
                .ends_with(format!("\x40{name}\0").as_bytes())
        );
    }
    fs::write(
        dir.path().join("nested.rsp"),
        "\u{feff}-dependency_info caller.dep @out.rsp",
    )
    .unwrap();
    let deps = run(&["-dynamiclib", "strong.o", "-lsqlite3", "-Wl,@nested.rsp"]);
    assert!(
        fs::read(&caller)
            .unwrap()
            .ends_with(b"\x40actual output.dylib\0")
    );
    assert!(!output.exists());
    assert!(
        !deps.status.success()
            && String::from_utf8_lossy(&deps.stderr)
                .contains("strong import _sqlite3_error_offset"),
        "{deps:?}"
    );
    #[cfg(unix)]
    {
        let discarded = run(&[
            "-dynamiclib",
            "strong.o",
            "-lsqlite3",
            "-Wl,-dependency_info,/dev/null,@out.rsp",
        ]);
        assert!(
            !discarded.status.success()
                && String::from_utf8_lossy(&discarded.stderr)
                    .contains("strong import _sqlite3_error_offset"),
            "{discarded:?}"
        );
    }
    let arch = run(&[
        "-dynamiclib",
        "-arch",
        "x86_64",
        "-Wl,-u,_mkfifoat",
        "-o",
        "intel.dylib",
    ]);
    assert!(
        !arch.status.success()
            && String::from_utf8_lossy(&arch.stderr).contains("linker produced x86_64"),
        "{arch:?}"
    );
}

#[test]
fn macos_native_driver_uses_the_pinned_deployment_target() {
    let spec = "aarch64-apple-darwin.13.0";
    let target = cross_sysroot::Target::parse(spec).unwrap();
    if !target_installed(&target.triple) || cross_sysroot::clang::find(&target).is_err() {
        eprintln!("skipping {spec}: needs clang and the Darwin target");
        return;
    }
    let dir = TempDir::new("macos-cc");
    let src = dir.path().join("main.c");
    let bin = dir.path().join("main");
    fs::write(&src, "#if __ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__ != 130000\n#error wrong deployment target\n#endif\nint main(void) { return 0; }\n").unwrap();
    let out = Command::new(cargo_portable_bin())
        .env("MACOSX_DEPLOYMENT_TARGET", "15.0")
        .args([
            "portable",
            "cc",
            "--target",
            spec,
            "-mmacosx-version-min=14.0",
        ])
        .arg(src)
        .arg("-o")
        .arg(&bin)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (ok, stdout, stderr) = audit(spec, &bin);
    assert!(
        ok && stdout.contains("min macOS:    13.0"),
        "{stdout}{stderr}"
    );
}

use super::*;
use object::read::macho::{LoadCommandVariant, MachHeader as _, MachOFile64};
use object::{Architecture, Endianness, Object as _, macho};

#[cfg(target_os = "linux")]
#[test]
fn darwin_libtool_universal_archives_and_warnings() {
    use object::read::macho::{FatArch, MachOFatFile32};

    let dir = TempDir::new("libtool");
    let root = dir.path();
    let tool = root.join("libtool");
    std::os::unix::fs::symlink(cargo_portable_bin(), &tool).unwrap();
    let run = |out: &str, args: &[&str]| {
        Command::new(&tool)
            .current_dir(root)
            .env("PATH", root)
            .args(["-static", "-o", out])
            .args(args)
            .output()
            .unwrap()
    };
    // Empty MH_OBJECT headers exercise the no-symbol policy without an SDK.
    let mut fat = fat_macho::FatWriter::new();
    for (name, cpu, subtype) in [
        ("arm64", macho::CPU_TYPE_ARM64, macho::CPU_SUBTYPE_ARM64_ALL),
        (
            "arm64e",
            macho::CPU_TYPE_ARM64,
            macho::CPU_SUBTYPE_ARM64E | 0x80000000,
        ),
        (
            "x86_64",
            macho::CPU_TYPE_X86_64,
            macho::CPU_SUBTYPE_X86_64_ALL,
        ),
        (
            "x86_64h",
            macho::CPU_TYPE_X86_64,
            macho::CPU_SUBTYPE_X86_64_H,
        ),
    ] {
        let bytes: Vec<_> = [
            macho::MH_MAGIC_64,
            cpu,
            subtype,
            macho::MH_OBJECT,
            0,
            0,
            0,
            0,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
        fs::write(root.join(format!("{name}.o")), &bytes).unwrap();
        fat.add(bytes).unwrap();
    }
    fat.write_to(&mut fs::File::create(root.join("fat.o")).unwrap())
        .unwrap();
    let out = run(
        "universal.a",
        &["-warnings_as_errors", "-no_warning_for_no_symbols", "fat.o"],
    );
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty());
    let bytes = fs::read(root.join("universal.a")).unwrap();
    let file = MachOFatFile32::parse(bytes.as_slice()).unwrap();
    assert_eq!(file.arches().len(), 4);
    for (arch, name) in file
        .arches()
        .iter()
        .zip(["x86_64", "x86_64h", "arm64", "arm64e"])
    {
        let members = cross_sysroot::ar::parse(arch.data(bytes.as_slice()).unwrap()).unwrap();
        let expected = fs::read(root.join(format!("{name}.o"))).unwrap();
        assert_eq!(members, [("fat.o".to_owned(), expected)]);
        let out = run("thin.a", &["-arch_only", name, "universal.a"]);
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("has no symbols"));
        assert_eq!(
            cross_sysroot::ar::read(&root.join("thin.a")).unwrap(),
            members
        );
    }
    let out = run(
        "dup.a",
        &["-no_warning_for_no_symbols", "arm64.o", "arm64.o"],
    );
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("specified multiple times"));
    assert_eq!(
        cross_sysroot::ar::read(&root.join("dup.a")).unwrap().len(),
        2
    );
    fs::write(root.join("bad.list"), "arm64.o\n\nx86_64.o\n").unwrap();
    for args in [
        &["-warnings_as_errors", "arm64.o"][..],
        &["-warnings_as_errors", "-no_warning_for_no_symbols", "dup.a"],
        &["-arch_only", "arm64", "arm64e.o"],
        &["-arch_only", "unknown", "arm64.o"],
        &["-filelist", "bad.list"],
        &["-lmissing-libtool-test"],
    ] {
        let out = run("bad.a", args);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        assert!(!root.join("bad.a").exists());
    }
}

#[test]
fn macos_plugin_lto_preserves_rust_lines() {
    for tool in ["dsymutil", "llvm-dwarfdump"] {
        if cross_sysroot::toolchain::which(tool).is_none() {
            eprintln!("skipping macOS LTO debug info: {tool} is not on PATH");
            return;
        }
    }
    for triple in ["x86_64-apple-darwin", "aarch64-apple-darwin"] {
        if !target_installed(triple) {
            eprintln!("skipping {triple}: target is not installed");
            continue;
        }
        let dir = TempDir::new("darwin-lto");
        let bin = build_hello(
            triple,
            dir.path(),
            &[(
                "RUSTFLAGS",
                "-Clinker-plugin-lto -Csplit-debuginfo=packed -Cdebuginfo=1",
            )],
        );
        // dsymutil can succeed even when all the Rust objects are missing.
        let dump = Command::new("llvm-dwarfdump")
            .arg("--debug-line")
            .arg(bin.with_extension("dSYM"))
            .output()
            .unwrap();
        assert!(dump.status.success(), "{triple}: {dump:?}");
        let lines = String::from_utf8_lossy(&dump.stdout);
        assert!(
            lines.contains("main.rs\""),
            "{triple}: missing main.rs in dSYM line tables"
        );
    }
}

#[test]
fn macos_links_with_mold() {
    let Some(driver) = cross_sysroot::toolchain::which("ld64.mold") else {
        eprintln!("skipping macOS mold: ld64.mold is not on PATH");
        return;
    };
    let explicit = format!("--ld-path={}", driver.display());
    for (triple, arch, selector) in [
        (
            "aarch64-apple-darwin",
            Architecture::Aarch64,
            "-fuse-ld=mold",
        ),
        (
            "x86_64-apple-darwin",
            Architecture::X86_64,
            explicit.as_str(),
        ),
    ] {
        if !target_installed(triple) {
            eprintln!("skipping {triple}: target is not installed");
            continue;
        }
        let dir = TempDir::new("darwin-mold");
        let report = dir.path().join("link info");
        let flags = format!(
            "-Clink-arg={selector}\x1f-Clink-arg=-Wl,-dependency_info,{}",
            report.display()
        );
        let spec = format!("{triple}.12.0");
        let bin = build_hello(&spec, dir.path(), &[("CARGO_ENCODED_RUSTFLAGS", &flags)]);
        assert!(fs::read(report).unwrap().starts_with(b"\0mold-macho "));
        let bytes = fs::read(&bin).unwrap();
        let file = MachOFile64::<Endianness>::parse(&*bytes).unwrap();
        assert_eq!(file.architecture(), arch);
        let (ok, stdout, stderr) = audit(&spec, &bin);
        assert!(ok, "{stdout}{stderr}");
        assert!(!audit(&format!("{triple}.11.0"), &bin).0);
    }
}

#[test]
fn macos_macho_architecture_and_build_version() {
    let cases = [
        ("aarch64-apple-darwin", Architecture::Aarch64, (11, 0, 0)),
        ("x86_64-apple-darwin", Architecture::X86_64, (10, 12, 0)),
    ];

    let mut checked = 0;
    for (triple, expected_arch, min_expected) in cases {
        if !target_installed(triple) {
            eprintln!("skipping {triple}: rustup target `{triple}` is not installed");
            continue;
        }
        checked += 1;

        let dir = TempDir::new(&format!("darwin-{triple}"));
        let env = Command::new(cargo_portable_bin())
            .env_remove("MACOSX_DEPLOYMENT_TARGET")
            .args(["env", "--target", triple, "--shell", "sh"])
            .output()
            .unwrap();
        assert!(env.status.success(), "{env:?}");
        let expected = format!(
            "export MACOSX_DEPLOYMENT_TARGET={}.{}",
            min_expected.0, min_expected.1
        );
        assert!(
            String::from_utf8_lossy(&env.stdout)
                .lines()
                .any(|line| line == expected)
        );
        let bin = build_hello(
            triple,
            dir.path(),
            &[("CARGO_TARGET_DIR", dir.path().to_str().unwrap())],
        );
        #[cfg(any(target_os = "linux", windows))]
        let wrappers = fs::read_dir(dir.path().join("cargo-portable").join(triple))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        #[cfg(target_os = "linux")]
        {
            let xcrun = dir.path().join("cargo-portable/darwin-bin/xcrun");
            let obj = dir.path().join("one.o");
            let src = dir.path().join("member.rs");
            fs::write(&src, "pub fn member() {}").unwrap();
            let out = Command::new("rustc")
                .args(["--target", triple, "--emit=obj", "--crate-type=lib", "-o"])
                .arg(&obj)
                .arg(src)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            let combine = |args: &[&str]| {
                Command::new(&xcrun)
                    .current_dir(dir.path())
                    .env("PATH", dir.path())
                    .args(["libtool", "-static"])
                    .args(args)
                    .output()
                    .unwrap()
            };
            let out = combine(&["-o", "first.a", "one.o"]);
            assert!(out.status.success(), "{out:?}");
            fs::rename(&obj, dir.path().join("two.o")).unwrap();
            let out = combine(&["first.a", "two.o", "-o", "both.a"]);
            assert!(out.status.success(), "{out:?}");
            let members = cross_sysroot::ar::read(&dir.path().join("both.a")).unwrap();
            assert_eq!(
                members.iter().map(|m| m.0.as_str()).collect::<Vec<_>>(),
                ["one.o", "two.o"]
            );
            assert!(!combine(&["-o", "bad.a", "member.rs"]).status.success());
            assert!(!dir.path().join("bad.a").exists());
            assert!(!wrappers.join("bin/libtool").exists());
            fs::create_dir(dir.path().join("objects")).unwrap();
            fs::rename(
                dir.path().join("two.o"),
                dir.path().join("objects/two words.o"),
            )
            .unwrap();
            fs::write(dir.path().join("cc.list"), "objects/two words.o\n").unwrap();
            let out = Command::new(wrappers.join("libtool"))
                .current_dir(dir.path())
                .env("PATH", dir.path())
                .args(["-static", "-D", "-o", "libtwo.a", "-filelist", "cc.list,"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            fs::write(dir.path().join("objects.list"), "two words.o\r\n").unwrap();
            fs::write(dir.path().join("rsp"), "-D \"objects/two words.o\"").unwrap();
            for args in [
                &["-filelist", "objects.list,objects"][..],
                &["-L.", "-ltwo"],
                &["-L", "objects", "-l", "two words.o"],
                &["@rsp"],
            ] {
                let out = combine(&[&["-o", "check.a"][..], args].concat());
                assert!(out.status.success(), "{args:?}: {out:?}");
                assert_eq!(
                    fs::read(dir.path().join("check.a")).unwrap(),
                    fs::read(dir.path().join("libtwo.a")).unwrap()
                );
            }
            // Stand in for a versioned LLVM install without requiring it in CI.
            fs::copy("/bin/echo", dir.path().join("llvm-libtool-darwin-19")).unwrap();
            let out = Command::new(&xcrun)
                .env("PATH", dir.path())
                .args(["libtool", "-static", "-o", "out.a", "in.a"])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(out.stdout, b"-static -o out.a in.a\n");
            let sdk = dir.path().join("Test SDK");
            fs::create_dir(&sdk).unwrap();
            fs::write(sdk.join("SDKSettings.json"), r#"{"Version":"15.2"}"#).unwrap();
            for (query, expected) in [
                (
                    ["--show-sdk-path", "--sdk", "macosx"],
                    sdk.to_str().unwrap(),
                ),
                (["--show-sdk-version", "--sdk", "macosx"], "15.2"),
                (["--sdk", "macosx", "--show-sdk-version"], "15.2"),
            ] {
                let out = Command::new(&xcrun)
                    .env("SDKROOT", &sdk)
                    .args(query)
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{out:?}");
                assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), expected);
            }
            let unsupported = Command::new(xcrun)
                .env("SDKROOT", &sdk)
                .args(["--show-sdk-path", "--sdk", "iphoneos"])
                .output()
                .unwrap();
            assert!(!unsupported.status.success());
        }
        #[cfg(any(target_os = "linux", windows))]
        {
            let tool = wrappers.join(format!(
                "bin/install_name_tool{}",
                std::env::consts::EXE_SUFFIX
            ));
            let out = Command::new(tool)
                .env_remove("LD_LIBRARY_PATH")
                .args(["-add_rpath", "@loader_path/test"])
                .arg(&bin)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let rpath = b"@loader_path/test\0";
            assert!(
                fs::read(&bin)
                    .unwrap()
                    .windows(rpath.len())
                    .any(|w| w == rpath)
            );
        }
        let bytes = fs::read(&bin).expect("read Mach-O binary");
        let macho = MachOFile64::<Endianness>::parse(&*bytes).expect("parse Mach-O 64");
        assert_eq!(
            macho.architecture(),
            expected_arch,
            "{triple}: architecture"
        );

        let endian = macho.endian();
        let mut commands = macho
            .macho_header()
            .load_commands(endian, &*bytes, 0)
            .expect("Mach-O load commands");
        let mut minos = None;
        let mut saw_build_version = false;
        while let Some(cmd) = commands.next().expect("next load command") {
            match cmd.variant().expect("load command") {
                LoadCommandVariant::BuildVersion(bv) => {
                    assert_eq!(
                        bv.platform.get(endian),
                        macho::PLATFORM_MACOS,
                        "{triple}: LC_BUILD_VERSION platform"
                    );
                    let v = bv.minos.get(endian);
                    minos = Some(((v >> 16) & 0xffff, (v >> 8) & 0xff, v & 0xff));
                    saw_build_version = true;
                    break;
                }
                LoadCommandVariant::VersionMin(vm)
                    if vm.cmd.get(endian) == macho::LC_VERSION_MIN_MACOSX =>
                {
                    let v = vm.version.get(endian);
                    minos = Some(((v >> 16) & 0xffff, (v >> 8) & 0xff, v & 0xff));
                    break;
                }
                _ => {}
            }
        }
        let minos = minos.unwrap_or_else(|| {
            panic!("{triple}: missing LC_BUILD_VERSION / LC_VERSION_MIN_MACOSX load command")
        });
        if expected_arch == Architecture::Aarch64 {
            assert!(
                saw_build_version,
                "{triple}: arm64 Mach-O must emit LC_BUILD_VERSION"
            );
        }
        assert!(
            minos >= min_expected,
            "{triple}: Mach-O minos {minos:?} < expected minimum {min_expected:?}"
        );
        let (ok, stdout, stderr) = audit(triple, &bin);
        assert!(
            ok && stdout.contains("libSystem.B.dylib"),
            "{stdout}{stderr}"
        );
        #[cfg(target_os = "linux")]
        assert!(stdout.contains("@loader_path/test"), "{stdout}");
    }

    if checked == 0 {
        eprintln!(
            "skipping macos_macho_architecture_and_build_version: no Darwin targets installed"
        );
    }
}

#[test]
fn macos_universal_all_targets_pairs_test_harnesses() {
    if !target_installed("aarch64-apple-darwin") || !target_installed("x86_64-apple-darwin") {
        return;
    }
    let dir = TempDir::new("universal-tests");
    let spec = "universal2-apple-darwin";
    let out = Command::new(cargo_portable_bin())
        .args([
            "build",
            "--target",
            spec,
            "--all-targets",
            "--message-format=json",
        ])
        .arg("--manifest-path")
        .arg(hello_manifest())
        .arg("--target-dir")
        .arg(dir.path())
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let arm = dir.path().join("aarch64-apple-darwin");
    let harness = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .find_map(|line| {
            let msg: serde_json::Value = serde_json::from_str(line).unwrap();
            if msg["profile"]["test"] != true {
                return None;
            }
            let path = Path::new(msg["executable"].as_str()?);
            Some(dir.path().join(spec).join(path.strip_prefix(&arm).ok()?))
        })
        .expect("ARM test executable");
    assert!(audit(spec, &harness).0);
    assert!(audit(spec, &dir.path().join(spec).join("debug/hello")).0);
}

#[test]
fn macos_universal_skips_arm_only_dependency_archive() {
    if !target_installed("aarch64-apple-darwin") || !target_installed("x86_64-apple-darwin") {
        return;
    }
    let dir = TempDir::new("universal-dep");
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir_all(root.join("dsp/src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        r#"[workspace]
[package]
name = "audio"
version = "0.1.0"
edition = "2024"
[target.'cfg(target_arch = "aarch64")'.dependencies]
dsp = { path = "dsp" }
"#,
    )
    .unwrap();
    fs::write(
        root.join("src/main.rs"),
        "fn main() { #[cfg(target_arch = \"aarch64\")] dsp::init(); }",
    )
    .unwrap();
    fs::write(
        root.join("dsp/Cargo.toml"),
        r#"[package]
name = "dsp"
version = "0.1.0"
edition = "2024"
[lib]
crate-type = ["rlib", "staticlib"]
"#,
    )
    .unwrap();
    fs::write(root.join("dsp/src/lib.rs"), "pub fn init() {}").unwrap();
    let spec = "universal2-apple-darwin";
    let out = Command::new(cargo_portable_bin())
        .current_dir(root)
        .args(["build", "--target", spec, "--target-dir", "target"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(audit(spec, &root.join("target").join(spec).join("debug/audio")).0);
}

#[test]
fn macos_universal_deployment_pin_overrides_environment() {
    if !target_installed("aarch64-apple-darwin") || !target_installed("x86_64-apple-darwin") {
        eprintln!("skipping universal2: needs both Darwin targets");
        return;
    }
    let dir = TempDir::new("universal2");
    let spec = "universal2-apple-darwin.12.0";
    let bin = build_hello(
        spec,
        dir.path(),
        &[
            ("MACOSX_DEPLOYMENT_TARGET", "15.1"),
            (
                "RUSTFLAGS",
                "--cfg macos_12 -C link-arg=-Wl,-platform_version,macos,14.0,15.0",
            ),
        ],
    );
    let (ok, stdout, stderr) = audit(spec, &bin);
    assert!(ok, "{stdout}{stderr}");
    assert_eq!(stdout.matches("min macOS:    12.0").count(), 2, "{stdout}");
    assert!(!audit("universal2-apple-darwin.11.9", &bin).0);
    assert!(audit("aarch64-apple-darwin.12.0", &bin).0);
    let thin = dir.path().join("aarch64-apple-darwin/debug/hello");
    assert!(audit("aarch64-apple-darwin.12.0", &thin).0);
    assert!(!audit("x86_64-apple-darwin", &thin).0);
    assert!(!audit(spec, &thin).0);
    assert!(!audit("aarch64-unknown-linux-gnu", &thin).0);
    let out = Command::new(cargo_portable_bin())
        .args(["portable", "audit", "--json", "--target", spec])
        .arg(&thin)
        .arg(&bin)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let reports: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reports[0]["ok"], false);
    assert_eq!(reports[1]["ok"], true);
    assert_eq!(reports[1]["format"], "macho");
    assert_eq!(reports[1]["target"], spec);
    assert_eq!(reports[1]["slices"].as_array().unwrap().len(), 2);
    assert_eq!(reports[1]["slices"][0]["min_macos"], "12.0");

    for triple in ["universal2-apple-darwin", "aarch64-apple-darwin"] {
        let mut cmd = Command::new(cargo_portable_bin());
        // An inherited marker must not leak into a thin build.
        let marker = cargo_portable::cross_sysroot::env_vars::CARGO_PORTABLE_UNIVERSAL2;
        if triple == "universal2-apple-darwin" {
            cmd.env_remove(marker);
        } else {
            cmd.env(marker, "1");
        }
        let failed = cmd
            .args([
                "build",
                "--target",
                &format!("{triple}.12.0"),
                "--manifest-path",
            ])
            .arg(hello_manifest())
            .env("CARGO_TARGET_DIR", dir.path())
            .env_remove("SDKROOT")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env("RUSTFLAGS", "-Clink-arg=-Wl,-u,_mkfifoat")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&failed.stderr);
        assert!(!failed.status.success(), "{stderr}");
        assert!(
            stderr.contains(&format!("--target {triple}.13.0")),
            "{stderr}"
        );
    }
}

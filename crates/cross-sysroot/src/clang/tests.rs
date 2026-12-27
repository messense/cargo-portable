use super::discovery::{ClangFlavor, parse_zig_lib_dir};
use super::flags::{TargetFlagOptions, build_target_flags};
use super::vfs::{build_vfs_overlay, windows_vfs_cache_key};
use super::*;

fn default_opts(libc: &Path) -> TargetFlagOptions<'_> {
    TargetFlagOptions {
        libc,
        libcxx: None,
        builtins: None,
        shims: None,
        vfs_overlay: None,
        sdkroot: None,
        no_default_config: false,
        no_stack_protector: false,
        codegen: true,
    }
}

#[test]
fn parses_clang_versions() {
    assert_eq!(
        parse_version("Ubuntu clang version 18.1.3 (1ubuntu1)"),
        Some(ClangVersion {
            flavor: ClangFlavor::Llvm,
            major: 18,
        })
    );
    assert_eq!(
        parse_version("Debian clang version 19.1.7 (3+b1)"),
        Some(ClangVersion {
            flavor: ClangFlavor::Llvm,
            major: 19,
        })
    );
    assert_eq!(
        parse_version("Apple clang version 17.0.0 (clang-1700.0.13.5)"),
        Some(ClangVersion {
            flavor: ClangFlavor::Apple,
            major: 17,
        })
    );
    assert_eq!(
        parse_version("clang version 20.1.8"),
        Some(ClangVersion {
            flavor: ClangFlavor::Llvm,
            major: 20,
        })
    );
    assert_eq!(parse_version("something else"), None);
}

#[test]
fn selects_libcxx_by_compiler_version() {
    let target = Target::parse("x86_64-unknown-linux-gnu").unwrap();
    for (line, expected) in [
        ("clang version 15.0.7", None),
        ("clang version 16.0.0", Some(Pack::V18)),
        ("Debian clang version 19.1.7", Some(Pack::V18)),
        ("clang version 20.1.0", Some(Pack::Current)),
        ("Apple clang version 14.0.3", None),
        ("Apple clang version 15.0.0", Some(Pack::V18)),
        ("Apple clang version 16.0.0", Some(Pack::V18)),
        ("Apple clang version 17.0.0", Some(Pack::Current)),
        ("custom compiler", Some(Pack::Current)),
    ] {
        let clang = Clang::from_parts("clang".into(), None, Some(line.into()));
        assert_eq!(clang.libcxx_pack(&target).ok(), expected, "{line}");
    }
}

#[test]
fn no_default_config_version_gating() {
    let stock15 = Clang::from_parts("clang".into(), None, Some("clang version 15.0.7".into()));
    let stock16 = Clang::from_parts("clang".into(), None, Some("clang version 16.0.0".into()));
    let apple14 = Clang::from_parts(
        "clang".into(),
        None,
        Some("Apple clang version 14.0.3 (clang-1403.0.22.14.1)".into()),
    );
    let apple15 = Clang::from_parts(
        "clang".into(),
        None,
        Some("Apple clang version 15.0.0 (clang-1500.0.40.1)".into()),
    );
    let zig = Clang::from_parts("zig".into(), Some(PathBuf::from("/zig/lib/include")), None);
    let unknown = Clang::from_parts(
        "custom-cc".into(),
        None,
        Some("custom compiler 99.0".into()),
    );

    assert!(!stock15.supports_no_default_config());
    assert!(stock16.supports_no_default_config());
    assert!(!apple14.supports_no_default_config());
    assert!(apple15.supports_no_default_config());
    assert!(zig.supports_no_default_config());
    assert!(!unknown.supports_no_default_config());

    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path();
    let t = Target::parse("aarch64-unknown-linux-gnu.2.28").unwrap();
    let with = build_target_flags(
        &t,
        &TargetFlagOptions {
            no_default_config: true,
            ..default_opts(pack)
        },
    );
    let without = build_target_flags(&t, &default_opts(pack));
    assert_eq!(
        with.first().map(String::as_str),
        Some("--no-default-config")
    );
    assert!(!without.iter().any(|a| a == "--no-default-config"));
}

#[test]
fn parses_zig_env() {
    let zon = ".{\n    .zig_exe = \"/z/bin/zig\",\n    .lib_dir = \"/z/lib/zig\",\n}";
    assert_eq!(parse_zig_lib_dir(zon), Some(PathBuf::from("/z/lib/zig")));
    let json = "{\n \"zig_exe\": \"C:\\\\z\\\\zig.exe\",\n \"lib_dir\": \"C:\\\\z\\\\lib\",\n}";
    assert_eq!(parse_zig_lib_dir(json), Some(PathBuf::from("C:\\z\\lib")));
}

#[test]
fn libcxx_headers_come_before_libc_headers() {
    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path();
    for d in [
        "include/aarch64-linux-gnu",
        "include/generic-glibc",
        "include/any-linux-any",
        "include/aarch64-linux-musl",
        "include/generic-musl",
        "include/any-darwin-any",
    ] {
        std::fs::create_dir_all(pack.join(d)).unwrap();
    }

    let glibc = Target::parse("aarch64-unknown-linux-gnu.2.28").unwrap();
    let f = build_target_flags(
        &glibc,
        &TargetFlagOptions {
            libcxx: Some((Path::new("/libcxx"), Pack::Current)),
            builtins: Some(Path::new("/zig/lib/include")),
            ..default_opts(pack)
        },
    );
    let pos = |s: &str| f.iter().position(|a| a.ends_with(s)).unwrap();
    assert_eq!(f[pos("libcxx/include") - 1], "-isystem");
    assert_eq!(f[pos("libcxxabi/include") - 1], "-isystem");
    assert_eq!(f[pos("/zig/lib/include") - 1], "-isystem");
    assert!(pos("libcxx/include") < pos("/zig/lib/include"));
    assert!(pos("/zig/lib/include") < pos("aarch64-linux-gnu"));
    assert!(pos("aarch64-linux-gnu") < pos("generic-glibc"));
    assert!(!f.iter().any(|a| a == "-idirafter"));
    for dir in ["aarch64-linux-gnu", "generic-glibc", "any-linux-any"] {
        let i = pos(dir);
        assert_eq!(
            &f[i - 3..i],
            ["-Xclang", "-internal-externc-isystem", "-Xclang"]
        );
    }
    assert!(f.contains(&"-D__GLIBC_MINOR__=28".to_string()));
    assert!(
        !build_target_flags(&glibc, &default_opts(pack))
            .iter()
            .any(|a| a.contains("libcxx"))
    );

    let musl = Target::parse("aarch64-unknown-linux-musl").unwrap();
    let mf = build_target_flags(&musl, &default_opts(pack));
    let mpos = |s: &str| mf.iter().position(|a| a.ends_with(s)).unwrap();
    assert!(!mf.iter().any(|a| a == "-idirafter"));
    assert!(!mf.iter().any(|a| a == "-internal-externc-isystem"));
    for dir in ["aarch64-linux-musl", "generic-musl", "any-linux-any"] {
        let i = mpos(dir);
        assert_eq!(&mf[i - 3..i], ["-Xclang", "-internal-isystem", "-Xclang"]);
    }

    let darwin = Target::parse("aarch64-apple-darwin").unwrap();
    let df = build_target_flags(
        &darwin,
        &TargetFlagOptions {
            shims: Some(Path::new("/darwin-shims")),
            ..default_opts(pack)
        },
    );
    let shim_pos = df.iter().position(|a| a == "/darwin-shims").unwrap();
    let libc_pos = df
        .iter()
        .position(|a| a.ends_with("any-darwin-any"))
        .unwrap();
    assert_eq!(df[shim_pos - 1], "-isystem");
    assert!(shim_pos < libc_pos);
    assert_eq!(
        &df[libc_pos - 3..libc_pos],
        ["-Xclang", "-internal-isystem", "-Xclang"]
    );
}

#[test]
fn riscv64_flags() {
    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path();
    for (spec, march) in [
        ("riscv64-oe-linux-gnu", "-march=rv64gc"),
        ("riscv64gc-unknown-linux-gnu.2.29", "-march=rv64gc"),
        ("riscv64a23-unknown-linux-gnu.2.39", "-march=rva23u64"),
    ] {
        let rv = Target::parse(spec).unwrap();
        let compile = build_target_flags(&rv, &default_opts(pack));
        assert!(compile.windows(4).any(|w| {
            w == [
                march,
                "-mabi=lp64d",
                "-mllvm",
                "-enable-machine-outliner=never",
            ]
        }));
    }

    let x86 = Target::parse("x86_64-unknown-linux-gnu.2.28").unwrap();
    let x86_flags = build_target_flags(&x86, &default_opts(pack));
    assert!(!x86_flags.iter().any(|a| a.starts_with("-march=")));
    assert!(!x86_flags.iter().any(|a| a == "-mllvm"));
}

#[test]
fn mingw_flags_and_case_insensitive_vfs_overlay() {
    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path();
    let inc = pack.join("include/any-windows-any");
    std::fs::create_dir_all(inc.join("sys")).unwrap();
    std::fs::create_dir_all(pack.join("parts")).unwrap();
    std::fs::write(pack.join("parts/windows"), "0.17.1-3\n").unwrap();
    std::fs::write(inc.join("windows.h"), "#define WIN_VFS_OK 42\n").unwrap();
    std::fs::write(inc.join("sys/sub.h"), "#define SUB_VFS_OK 7\n").unwrap();

    // Cache key includes pack id and hash of the include path.
    let key = windows_vfs_cache_key(pack, &inc);
    assert!(key.starts_with("windows/vfs-0.17.1-3-"), "key={key}");

    let extra = pack.join("another root");
    std::fs::create_dir(&extra).unwrap();
    let name = if cfg!(unix) {
        "a\"b\\c\n\t\x01.h"
    } else {
        "a b.h"
    };
    std::fs::write(extra.join(name), []).unwrap();
    let roots = [inc.clone(), extra.clone()];
    let json = build_vfs_overlay(&roots).unwrap();
    assert_eq!(json, build_vfs_overlay(&roots).unwrap());
    let overlay: serde_json::Value = serde_json::from_slice(&json).unwrap();
    assert_eq!(overlay["version"], 0);
    assert_eq!(overlay["case-sensitive"], false);
    let dirs = &overlay["roots"];
    assert_eq!(dirs[0]["name"], inc.to_string_lossy().as_ref());
    let contents = &dirs[0]["contents"];
    assert_eq!(contents[0]["name"], "sys");
    assert_eq!(contents[0]["contents"][0]["name"], "sub.h");
    assert_eq!(contents[1]["name"], "windows.h");
    let file = &dirs[1]["contents"][0];
    assert_eq!(file["name"], name);
    assert_eq!(
        file["external-contents"],
        extra.join(name).to_string_lossy().as_ref()
    );

    let vfs_path = pack.join("vfs.json");
    std::fs::write(&vfs_path, &json).unwrap();

    let gnu = Target::parse("x86_64-pc-windows-gnu").unwrap();
    let gnu_flags = build_target_flags(
        &gnu,
        &TargetFlagOptions {
            vfs_overlay: Some(&vfs_path),
            ..default_opts(pack)
        },
    );
    assert!(gnu_flags.contains(&"-D__MSVCRT_VERSION__=0x600".to_string()));
    assert!(gnu_flags.contains(&"-mno-incremental-linker-compatible".to_string()));
    assert!(
        gnu_flags
            .windows(2)
            .any(|w| w[0] == "-ivfsoverlay" && w[1] == vfs_path.display().to_string())
    );

    let gnullvm = Target::parse("x86_64-pc-windows-gnullvm").unwrap();
    let gnullvm_flags = build_target_flags(&gnullvm, &default_opts(pack));
    assert!(
        !gnullvm_flags
            .iter()
            .any(|a| a.contains("__MSVCRT_VERSION__"))
    );
    assert!(gnullvm_flags.contains(&"-mno-incremental-linker-compatible".to_string()));

    // Real clang compilation of mixed-case includes via the generated VFS overlay.
    if let Ok(clang) = find(&gnu) {
        let src = pack.join("test.c");
        std::fs::write(
            &src,
            "#include <WiNdOwS.H>\n#include <SyS/SuB.H>\nint v = WIN_VFS_OK + SUB_VFS_OK;\n",
        )
        .unwrap();
        let flags = build_target_flags(
            &gnu,
            &TargetFlagOptions {
                vfs_overlay: Some(&vfs_path),
                no_default_config: clang.supports_no_default_config(),
                ..default_opts(pack)
            },
        );
        let out = clang
            .command()
            .args(&flags)
            .args(["-fsyntax-only", "-H"])
            .arg(&src)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "clang failed:\n{stderr}");
        assert!(
            stderr.contains("windows.h") && stderr.contains("sub.h"),
            "VFS overlay did not resolve lowercase external-contents:\n{stderr}"
        );
    }
}

#[test]
fn bindgen_args_shape_and_clang_syntax_check() {
    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path();
    for d in [
        "include/any-darwin-any",
        "include/riscv-linux-gnu",
        "include/generic-glibc",
        "include/any-windows-any",
    ] {
        std::fs::create_dir_all(pack.join(d)).unwrap();
    }
    let sdk = pack.join("MacOSX.sdk");
    std::fs::create_dir_all(sdk.join("System/Library/Frameworks")).unwrap();
    std::fs::create_dir_all(sdk.join("usr/include")).unwrap();

    let darwin = Target::parse("aarch64-apple-darwin").unwrap();
    let df = build_target_flags(
        &darwin,
        &TargetFlagOptions {
            shims: Some(Path::new("/darwin-shims")),
            sdkroot: Some(&sdk),
            no_default_config: true,
            codegen: false,
            ..default_opts(pack)
        },
    );
    let libc_pos = df
        .iter()
        .position(|a| a.ends_with("any-darwin-any"))
        .unwrap();
    let fw_pos = df.iter().position(|a| a == "-iframework").unwrap();
    let sdk_inc_pos = df.iter().position(|a| a == "-idirafter").unwrap();
    assert_eq!(
        df[fw_pos + 1],
        sdk.join("System/Library/Frameworks").display().to_string()
    );
    assert_eq!(
        df[sdk_inc_pos + 1],
        sdk.join("usr/include").display().to_string()
    );
    assert!(libc_pos < sdk_inc_pos);
    assert!(!df.iter().any(|a| a.contains("libcxx")));

    let rv = Target::parse("riscv64gc-unknown-linux-gnu.2.29").unwrap();
    let rvf = build_target_flags(
        &rv,
        &TargetFlagOptions {
            sdkroot: Some(&sdk),
            no_default_config: true,
            codegen: false,
            ..default_opts(pack)
        },
    );
    assert!(rvf.contains(&"-march=rv64gc".to_string()));
    assert!(rvf.contains(&"-mabi=lp64d".to_string()));
    assert!(rvf.contains(&"-D__GLIBC_MINOR__=29".to_string()));
    assert!(!rvf.iter().any(|a| a == "-mllvm"));
    assert!(!rvf.iter().any(|a| a == "-enable-machine-outliner=never"));
    assert!(!rvf.iter().any(|a| a == "-iframework"));

    let mingw = Target::parse("x86_64-pc-windows-gnu").unwrap();
    let mf = build_target_flags(
        &mingw,
        &TargetFlagOptions {
            no_default_config: true,
            codegen: false,
            ..default_opts(pack)
        },
    );
    assert!(mf.contains(&"-D__MSVCRT_VERSION__=0x600".to_string()));
    assert!(!mf.iter().any(|a| a == "-mno-incremental-linker-compatible"));

    if let Ok(clang) = find(&darwin) {
        let src = pack.join("probe.c");
        std::fs::write(&src, "int ok(void) { return 0; }\n").unwrap();
        for (target, sdkroot) in [(&darwin, Some(sdk.as_path())), (&rv, None), (&mingw, None)] {
            let flags = build_target_flags(
                target,
                &TargetFlagOptions {
                    sdkroot,
                    no_default_config: clang.supports_no_default_config(),
                    codegen: false,
                    ..default_opts(pack)
                },
            );
            let out = clang
                .command()
                .args(&flags)
                .args(["-fsyntax-only", "-Werror"])
                .arg(&src)
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success(),
                "clang -fsyntax-only -Werror failed for {target}:\n{stderr}"
            );
        }
    }
}

#[test]
fn wasi_cxx_defines_and_target_flags() {
    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path();
    for d in ["include/wasm-wasi-musl", "include/generic-musl"] {
        std::fs::create_dir_all(pack.join(d)).unwrap();
    }

    let clang20 = Clang::from_parts("clang".into(), None, Some("clang version 20.1.0".into()));

    for spec in ["wasm32-wasip1", "wasm32-wasip2", "wasm32-wasip3"] {
        let t = Target::parse(spec).unwrap();
        clang20.check_cxx_version(&t).unwrap();
        let defs = libcxx_defines(&t);
        assert!(
            defs.contains(&"-D_LIBCPP_HAS_THREADS=0".to_string()),
            "{spec}"
        );
        assert!(
            defs.contains(&"-D_LIBCPP_HAS_FILESYSTEM=0".to_string()),
            "{spec}"
        );
        assert!(
            defs.contains(&"-D_LIBCPP_HAS_MUSL_LIBC=1".to_string()),
            "{spec}"
        );
        assert!(
            !defs.contains(&"-D_LIBCPP_HAS_TIME_ZONE_DATABASE".to_string()),
            "{spec}"
        );

        let c_flags = build_target_flags(&t, &default_opts(pack));
        assert!(!c_flags.contains(&"-fno-exceptions".to_string()));
        assert!(!c_flags.contains(&"-pthread".to_string()));

        let cxx_flags = build_target_flags(
            &t,
            &TargetFlagOptions {
                libcxx: Some((Path::new("/libcxx"), Pack::Current)),
                ..default_opts(pack)
            },
        );
        assert!(cxx_flags.contains(&"-fno-exceptions".to_string()));
        assert!(!cxx_flags.contains(&"-pthread".to_string()));
    }

    let threads = Target::parse("wasm32-wasip1-threads").unwrap();
    clang20.check_cxx_version(&threads).unwrap();
    let defs = libcxx_defines(&threads);
    assert!(defs.contains(&"-D_LIBCPP_HAS_THREADS=1".to_string()));
    assert!(defs.contains(&"-D_LIBCPP_HAS_FILESYSTEM=0".to_string()));
    assert!(defs.contains(&"-D_LIBCPP_HAS_MUSL_LIBC=1".to_string()));

    let c_flags = build_target_flags(&threads, &default_opts(pack));
    for flag in ["-pthread", "-matomics", "-mbulk-memory", "-D_REENTRANT"] {
        assert!(c_flags.contains(&flag.to_string()), "missing {flag}");
    }
    assert!(!c_flags.contains(&"-fno-exceptions".to_string()));

    let cxx_flags = build_target_flags(
        &threads,
        &TargetFlagOptions {
            libcxx: Some((Path::new("/libcxx"), Pack::Current)),
            ..default_opts(pack)
        },
    );
    for flag in [
        "-fno-exceptions",
        "-pthread",
        "-matomics",
        "-mbulk-memory",
        "-D_REENTRANT",
    ] {
        assert!(cxx_flags.contains(&flag.to_string()), "missing {flag}");
    }
}

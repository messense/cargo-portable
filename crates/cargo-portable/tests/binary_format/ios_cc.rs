use super::*;
use object::read::macho::{LoadCommandVariant, MachOFile64};
use object::{Architecture, LittleEndian, Object as _, macho};

fn cc(target: &str) -> Command {
    driver("cc", target)
}

fn driver(name: &str, target: &str) -> Command {
    let mut cmd = Command::new(cargo_portable_bin());
    cmd.args([name, "--offline", "--target", target])
        .env_remove("SDKROOT")
        .env_remove("IPHONEOS_DEPLOYMENT_TARGET");
    cmd
}

#[test]
fn ios_rejects_incomplete_options_before_adding_driver_flags() {
    let dir = TempDir::new("ios operands");
    for (tool, mode) in [("cc", "-c"), ("c++", "--native-prefix=.")] {
        for flag in ["-include", "-Xclang", "-o"] {
            let out = driver(tool, "aarch64-apple-ios")
                .current_dir(dir.path())
                .env("SDKROOT", dir.path())
                .env("CLANG", dir.path().join("missing"))
                .args([mode, "probe.c", flag])
                .output()
                .unwrap();
            assert!(
                !out.status.success()
                    && String::from_utf8_lossy(&out.stderr)
                        .contains(&format!("missing operand for {flag}")),
                "{out:?}"
            );
        }
    }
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
fn ios_queries_use_only_target_paths() {
    let dir = TempDir::new("ios-queries");
    let sdk = dir.path().join("My SDK");
    let lib = sdk.join("usr/lib");
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("libSystem.tbd"), "").unwrap();
    let query = |arg: &str, with_sdk: bool| {
        let mut cmd = cc("aarch64-apple-ios.15.2.1");
        if with_sdk {
            cmd.arg("-isysroot").arg(&sdk);
        }
        let out = cmd
            .env("CLANG", dir.path().join("missing"))
            .arg(arg)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    for tool in ["ar", "ranlib"] {
        let out = Command::new(query(&format!("-print-prog-name={tool}"), false))
            .env("IPHONEOS_DEPLOYMENT_TARGET", "bad")
            .arg("--version")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    let ld = PathBuf::from(query("-print-prog-name=ld", false));
    assert!(
        ld.is_file()
            && matches!(
                ld.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .strip_suffix(std::env::consts::EXE_SUFFIX),
                Some("ld64.lld" | "rust-lld")
            )
    );
    assert_eq!(query("--print-sysroot", true), sdk.to_string_lossy());
    assert_eq!(
        query("-print-file-name=libSystem.tbd", true),
        lib.join("libSystem.tbd").to_string_lossy()
    );
    assert_eq!(
        query("-print-file-name=libSystem.tbd", false),
        "libSystem.tbd"
    );
    assert_eq!(
        query("--print-search-dirs", true).lines().last().unwrap(),
        format!("libraries: ={}", lib.display())
    );
}

#[test]
fn ios_cxx_requires_sdk_and_libcxx() {
    for (args, expected) in [
        (vec!["-c", "probe.cpp"], "iPhoneSimulator SDK"),
        (vec!["-stdlib=libstdc++", "probe.cpp"], "requires libc++"),
    ] {
        let out = driver("c++", "aarch64-apple-ios-sim")
            .args(args)
            .output()
            .unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(expected),
            "{out:?}"
        );
    }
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

// Enough SDK declarations to compile the real compiler-rt availability helper.
fn availability_headers(sdk: &Path) {
    let include = sdk.join("usr/include");
    fs::create_dir_all(include.join("dispatch")).unwrap();
    for header in [
        "TargetConditionals.h",
        "assert.h",
        "stdlib.h",
        "string.h",
        "dlfcn.h",
        "stdio.h",
    ] {
        fs::write(include.join(header), "").unwrap();
    }
    fs::write(
        include.join("dispatch/dispatch.h"),
        r#"
        #include <stddef.h>
        #define RTLD_DEFAULT 0
        #define SEEK_END 2
        typedef long dispatch_once_t;
        void dispatch_once_f(dispatch_once_t*, void*, void (*)(void*));
        void *dlsym(void*, const char*);
        typedef struct FILE FILE;
        FILE *fopen(const char*, const char*);
        int fseek(FILE*, long, int);
        long ftell(FILE*);
        void rewind(FILE*);
        size_t fread(void*, size_t, size_t, FILE*);
        int fclose(FILE*);
        void *malloc(size_t);
        void free(void*);
        char *getenv(const char*);
        size_t strlen(const char*);
        char *strcpy(char*, const char*);
        char *strcat(char*, const char*);
        int sscanf(const char*, const char*, ...);
    "#,
    )
    .unwrap();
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
        for (forwarded, value) in [
            (&["-Wl,-rpath"][..], "-Wl,@loader_path/lib"),
            (&["-Xlinker", "-rpath"], "-Wl,@loader_path/lib"),
            (&["-Wl,-map"], "-Wl,link.map"),
            (&["-Wl,-exported_symbol"], "-Wl,_main"),
        ] {
            let mut cmd = cc(&spec);
            cmd.current_dir(root)
                .env("SDKROOT", &sdk)
                .args(["--native-prefix=.", "main.o", "probe.o", "-o", "forwarded"])
                .args(forwarded);
            let out = cmd.output().unwrap();
            assert!(
                !out.status.success()
                    && String::from_utf8_lossy(&out.stderr).contains("missing operand"),
                "{out:?}"
            );
            run(cmd.arg(value));
        }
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
        availability_headers(&sdk);
        // Even a compiler that cannot build the helper must not block plain object links.
        let dispatch = sdk.join("usr/include/dispatch/dispatch.h");
        fs::write(&dispatch, "#error unusable helper headers").unwrap();
        run(cc(&spec)
            .env("SDKROOT", &sdk)
            .args(["main.o", "probe.o", "-o", "plain"]));
        availability_headers(&sdk);
        fs::write(sdk.join("usr/lib/libSystem.tbd"), format!("--- !tapi-tbd\ntbd-version: 4\ntargets: [ {tbd} ]\ninstall-name: '/usr/lib/libSystem.B.dylib'\nexports:\n  - targets: [ {tbd} ]\n    symbols: [ dyld_stub_binder, __availability_version_check, _dispatch_once_f, _dlsym, _fopen, _fseek, _ftell, _rewind, _fread, _fclose, _malloc, _free, _sscanf, _getenv, _strlen, _strcpy, _strcat, _memcpy, ___chkstk_darwin ]\n...\n")).unwrap();
        fs::write(
            root.join("available.c"),
            "int main(void) { if (__builtin_available(iOS 18.0, *)) return 1; return 0; }",
        )
        .unwrap();
        run(cc(&spec)
            .env("SDKROOT", &sdk)
            .args(["available.c", "-o", "available"]));
        check(&root.join("available"), arch, id, true);
        fs::write(
            root.join("available.m"),
            "int main(void) { if (@available(iOS 18.0, *)) return 1; return 0; }",
        )
        .unwrap();
        run(cc(&spec).args(["-c", "available.m", "-o", "available.o"]));
        fs::write(root.join("TargetConditionals.h"), "#error host header").unwrap();
        run(cc(&spec)
            .env("CARGO_PORTABLE_CACHE_DIR", root.join("isolated-cache"))
            .env("CPATH", root)
            .env("C_INCLUDE_PATH", root)
            .env("SDKROOT", &sdk)
            .args(["available.o", "-o", "objc"]));
        check(&root.join("objc"), arch, id, true);
        let headers = sdk.join("usr/include/c++/v1");
        fs::create_dir_all(&headers).unwrap();
        fs::write(headers.join("probe.hpp"), "extern \"C\" int sdk_cpp();").unwrap();
        fs::write(
            root.join("cpp.c"),
            "#include <probe.hpp>\nint main() { return sdk_cpp(); }",
        )
        .unwrap();
        fs::write(sdk.join("usr/lib/libc++.tbd"), format!("--- !tapi-tbd\ntbd-version: 4\ntargets: [ {tbd} ]\ninstall-name: '/usr/lib/libc++.1.dylib'\nexports:\n  - targets: [ {tbd} ]\n    symbols: [ _sdk_cpp ]\n...\n")).unwrap();
        let cxx = || {
            let mut cmd = driver("c++", &spec);
            cmd.current_dir(root).env("SDKROOT", &sdk);
            cmd
        };
        run(cxx().args(["-stdlib=libc++", "cpp.c", "-o", "combined-cxx"]));
        check(&root.join("combined-cxx"), arch, id, true);
        run(cxx().args(["-c", "cpp.c", "-o", "cpp.o"]));
        run(cxx().args(["cpp.o", "-o", "cpp"]));
        check(&root.join("cpp"), arch, id, true);
        for flag in ["-nostdinc++", "-nostdinc", "-nostdlibinc"] {
            let out = cxx().args([flag, "-E", "cpp.c"]).output().unwrap();
            assert!(
                !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("probe.hpp"),
                "{out:?}"
            );
        }
        for flag in ["-nostdlib++", "-nodefaultlibs", "-nostdlib"] {
            let out = cxx()
                .args([flag, "cpp.o", "-o", "suppressed"])
                .output()
                .unwrap();
            assert!(
                !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("_sdk_cpp"),
                "{out:?}"
            );
        }
        run(cxx().args(["-nostdlib++", "cpp.o", "-lc++", "-o", "explicit"]));
    }
}

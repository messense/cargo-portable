use super::*;
#[cfg(feature = "embedded-clang")]
use object::{Architecture, LittleEndian, Object as _, read::elf::ElfFile64};

#[test]
fn hexagon_musl_standalone() {
    let tmp = TempDir::new("hexagon");
    let run = |args: &[&str]| {
        Command::new(cargo_portable_bin())
            .current_dir(tmp.path())
            .args(["cc", "-target", "hexagon-linux-musl", "--offline"])
            .args(args)
            .output()
            .unwrap()
    };
    for flag in [
        "-shared",
        "-Wl,-shared",
        "-pie",
        "-static-pie",
        "-Wl,--pic-executable",
        "-pic-executable",
        "-Wl,--Bshareable",
        "-Bshareable",
        "--Bdynamic",
        "-Wl,--call_shared",
        "-call_shared",
        "-Wl,--dy",
        "-dy",
        "-Wl,@flags.rsp",
        "-Wl,-z,@flags.rsp",
        "-lstdc++",
        "-lgcc_s",
    ] {
        for args in [&[flag, "input.o"][..], &["-r", flag, "input.o"]] {
            let out = run(args);
            assert!(
                !out.status.success()
                    && String::from_utf8_lossy(&out.stderr).contains("Hexagon musl"),
                "{args:?}: {out:?}"
            );
        }
    }
    let target = cargo_portable::Target::parse("hexagon-unknown-linux-musl").unwrap();
    assert!(!target.is_64_bit());
    let Ok(cc) = cross_sysroot::clang::find(&target) else {
        return;
    };
    if std::env::var_os("CARGO_PORTABLE_DATA").is_none()
        || !cc
            .assembler_command(&target)
            .current_dir(tmp.path())
            .args(["-x", "c", "-c", "-", "-o", "probe.o"])
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    {
        eprintln!("skipping Hexagon compilation: missing pack or backend");
        return;
    }
    fs::write(
        tmp.path().join("main.c"),
        "#include <stdio.h>\nint main(void) { return puts(\"hello\") < 0; }\n",
    )
    .unwrap();
    let out = run(&["--target=hexagon-unknown-linux-musl", "-c", "main.c"]);
    assert!(out.status.success(), "{out:?}");
    let bytes = fs::read(tmp.path().join("main.o")).unwrap();
    let elf = object::read::elf::ElfFile32::<object::LittleEndian>::parse(&*bytes).unwrap();
    assert_eq!(
        elf.elf_header().e_machine.get(object::LittleEndian),
        object::elf::EM_HEXAGON
    );
}

#[test]
#[ignore = "downloads pinned Hexagon sources and requires a Hexagon Clang backend and qemu-hexagon"]
fn hexagon_static_hello() {
    let tmp = TempDir::new("hexagon link");
    fs::write(
        tmp.path().join("hello.c"),
        r#"#include <stdio.h>
int main(int argc, char **argv) {
    if (__builtin_powi(2.0, argc + 2) != 8.0 || __builtin_powif(2.0f, -argc) != 0.5f) return 1;
    printf("hello %d\n", 42 / argc);
    return 0;
}
"#,
    )
    .unwrap();
    // Build the runtime with hostile host include paths, but leave the
    // application compile environment unchanged.
    fs::write(tmp.path().join("stdint.h"), "#error host header\n").unwrap();
    for args in [
        &["-c", "hello.c"][..],
        &["-static", "hello.o", "-lm", "-o", "hello"],
        &["--offline", "hello.c", "-o", "hello"],
        &["--offline", "hello.o", "-o", "hello"],
    ] {
        let mut cc = Command::new(cargo_portable_bin());
        if args.contains(&"hello.o") {
            cc.env("CPATH", tmp.path())
                .env("C_INCLUDE_PATH", tmp.path());
        }
        let out = cc
            .current_dir(tmp.path())
            .args(["cc", "--target=hexagon-linux-musl"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        if !args.contains(&"-c") {
            let out = Command::new("qemu-hexagon")
                .current_dir(tmp.path())
                .arg("hello")
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            assert_eq!(out.stdout, b"hello 42\n");
        }
    }
}

#[test]
fn raw_assembly_keeps_user_diagnostics_and_respects_language_overrides() {
    let target = "aarch64-unknown-linux-gnu.2.17";
    if cross_sysroot::clang::find(&cargo_portable::Target::parse(target).unwrap()).is_err() {
        return;
    }
    let tmp = TempDir::new("assembly");
    // The assembler treats the preprocessor directives as comments.
    for file in ["raw.s", "cpp.S"] {
        fs::write(
            tmp.path().join(file),
            "#if __GLIBC_MINOR__ != 17\n#error missing target flags\n#endif\n.text\nnop\n",
        )
        .unwrap();
    }
    let cc = |args: &[&str]| {
        Command::new(cargo_portable_bin())
            .current_dir(tmp.path())
            .args(["cc", "--target", target, "-Werror", "-c"])
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        &["raw.s"][..],
        &["cpp.S"],
        &["-xassembler", "cpp.S"],
        &["-x", "assembler-with-cpp", "raw.s"],
    ] {
        let out = cc(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
    }
    let out = cc(&["-DUSER_FLAG", "raw.s"]);
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("USER_FLAG"),
        "{out:?}"
    );
}

#[test]
fn wasi_cxx_partial_link_finds_runtime_in_linker_response_file() {
    let triple = "wasm32-wasip1";
    if !target_installed(triple) || std::env::var_os("CARGO_PORTABLE_DATA").is_none() {
        return;
    }
    let target = cargo_portable::Target::parse(triple).unwrap();
    let Ok(cc) = cross_sysroot::clang::find(&target) else {
        return;
    };
    let tmp = TempDir::new("wasi-cxx-response");
    if !cc
        .assembler_command(&target)
        .current_dir(tmp.path())
        .args(["-x", "c", "-c", "-", "-o", "input.o"])
        .stdin(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
    {
        eprintln!("skipping {triple}: unsupported clang backend");
        return;
    }
    fs::write(tmp.path().join("libs.rsp"), "-lc++\n").unwrap();
    for flag in ["-Wl,@libs.rsp", "-l:libc++.a", "-l:libc++abi.a"] {
        let out = Command::new(cargo_portable_bin())
            .current_dir(tmp.path())
            .args([
                "c++",
                "--target",
                triple,
                "-r",
                flag,
                "input.o",
                "-o",
                "combined.o",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{flag}: {out:?}");
    }
}

#[test]
fn standalone_linker_queries_use_target_paths_without_host_clang() {
    let tmp = TempDir::new("driver-query");
    let run = |args: &[&str]| {
        let out = Command::new(cargo_portable_bin())
            .current_dir(tmp.path())
            .env_remove("SDKROOT")
            .env("CLANG", tmp.path().join("missing-clang"))
            .args(["cc", "-target", "aarch64-macos.13.0", "--offline"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let ld = run(&["-print-prog-name=ld"]);
    assert!(Path::new(&ld).is_file());
    assert!(matches!(
        Path::new(&ld)
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .strip_suffix(std::env::consts::EXE_SUFFIX),
        Some("ld64.lld" | "rust-lld")
    ));
    let system = run(&["-print-file-name=libSystem.tbd"]);
    assert!(Path::new(&system).is_file(), "{system}");
    assert_eq!(
        Path::new(&run(&["--print-sysroot"])).join("usr/lib/libSystem.tbd"),
        Path::new(&system)
    );
    for tool in ["ar", "ranlib", "nm"] {
        let path = run(&[&format!("-print-prog-name={tool}")]);
        let out = Command::new(&path).arg("--version").output().unwrap();
        assert!(
            out.status.success() && path.contains("aarch64-apple-darwin.13.0-"),
            "{path}: {out:?}"
        );
    }
    let paths = run(&["--print-search-dirs"]);
    assert!(
        paths.contains(Path::new(&system).parent().unwrap().to_str().unwrap()),
        "{paths}"
    );
    assert_eq!(run(&["-print-file-name=absent.a"]), "absent.a");
    let output = tmp.path().join("app");
    fs::write(&output, "").unwrap();
    fs::write(tmp.path().join("absent.a"), "").unwrap();
    assert_eq!(
        run(&["-o", output.to_str().unwrap(), "-print-file-name=absent.a"]),
        "absent.a"
    );
    assert_eq!(
        run(&["-o", output.to_str().unwrap(), "-print-file-name=app"]),
        "app"
    );
}

#[test]
fn tool_queries_reject_path_like_targets() {
    let tmp = TempDir::new("query");
    let root = tmp.path();
    for spec in [
        root.join("bad-pc-windows-msvc"),
        "../bad-pc-windows-msvc".into(),
        r"C:\bad-pc-windows-msvc".into(),
    ] {
        let out = Command::new(cargo_portable_bin())
            .current_dir(root)
            .env("CARGO_PORTABLE_CACHE_DIR", root.join("cache"))
            .args(["cc", "-target"])
            .arg(spec)
            .arg("-print-prog-name=ar")
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    }
    assert!(!root.join("cache/driver-tools").exists());
}

#[test]
fn standalone_queries_report_target_builtins_and_cxx_alias() {
    let triple = "aarch64-unknown-linux-gnu";
    if !target_installed(triple) {
        return;
    }
    let query = |flag: &str| {
        let out = Command::new(cargo_portable_bin())
            .env_remove("CARGO_PORTABLE_GXX")
            .args(["c++", "--target", triple, "--offline", flag])
            .output()
            .unwrap();
        assert!(out.status.success(), "{flag}: {out:?}");
        PathBuf::from(String::from_utf8(out.stdout).unwrap().trim())
    };
    let builtins = query("-print-libgcc-file-name");
    assert!(
        builtins.is_file()
            && builtins
                .parent()
                .unwrap()
                .ends_with(format!("{triple}/lib")),
        "{builtins:?}"
    );
    assert!(
        builtins
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("libcompiler_builtins-")
    );
    if std::env::var_os("CARGO_PORTABLE_DATA").is_some()
        && cross_sysroot::clang::find(&cargo_portable::Target::parse(triple).unwrap()).is_ok()
    {
        let alias = query("-print-file-name=libstdc++.a");
        assert!(alias.ends_with("libstdc++.a"));
        assert_eq!(
            fs::metadata(alias).unwrap().len(),
            fs::metadata(query("-print-file-name=libc++.a"))
                .unwrap()
                .len()
        );
    }
}

#[test]
fn standalone_cpu_and_verbose_probes_use_clang() {
    let target = cargo_portable::Target::parse("x86_64-unknown-linux-gnu").unwrap();
    if cross_sysroot::clang::find(&target).is_err()
        || std::env::var_os("CARGO_PORTABLE_DATA").is_none()
    {
        return;
    }
    let run = |args: &[&str]| {
        let out = Command::new(cargo_portable_bin())
            .args(["cc", "-target", "x86_64-linux-gnu"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    run(&["-I", ".", "-v"]);
    for (cpu, avx2) in [("-mcpu=baseline", false), ("-mcpu=x86_64_v3", true)] {
        let macros = run(&[cpu, "-Werror", "-dM", "-E", "-x", "c", "-"]);
        assert!(macros.contains("#define __x86_64__ 1"));
        assert_eq!(macros.contains("#define __AVX2__ 1"), avx2);
    }
}

#[test]
fn macos_availability_checks_link_without_rust_std() {
    let tmp = TempDir::new("availability");
    for triple in ["aarch64-apple-darwin", "x86_64-apple-darwin"] {
        let target = cargo_portable::Target::parse(triple).unwrap();
        let Ok(cc) = cross_sysroot::clang::find(&target) else {
            continue;
        };
        if !cc
            .assembler_command(&target)
            .args(["-x", "c", "-c", "-", "-o"])
            .arg(tmp.path().join("probe.o"))
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
        {
            eprintln!("skipping {triple}: unsupported clang backend");
            continue;
        }
        fs::write(
            tmp.path().join("-plugin.c"),
            "extern int host(void); int plugin(void) {return host();}",
        )
        .unwrap();
        fs::write(
            tmp.path().join("target.rsp"),
            format!("-target {triple}.13.0 --target={triple}"),
        )
        .unwrap();
        fs::write(tmp.path().join("compile.rsp"), "@target.rsp -Werror -bundle -undefined dynamic_lookup -platform_version macos 12.0 14.0 -sectcreate __TEXT __info -plugin.c -MJ 'compile db.json' -o plugin.so -- -plugin.c").unwrap();
        let out = Command::new(cargo_portable_bin())
            .current_dir(tmp.path())
            .env_remove("SDKROOT")
            .args(["cc", "@compile.rsp"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{triple}: {out:?}");
        assert!(
            fs::read_to_string(tmp.path().join("compile db.json"))
                .unwrap()
                .contains("-plugin.c")
        );
        assert!(tmp.path().join("plugin.so").is_file());
        for (file, check) in [
            ("check.c", "__builtin_available"),
            ("check.m", "@available"),
        ] {
            fs::write(
                tmp.path().join(file),
                format!("int main(void) {{ if ({check}(macOS 14.0, *)) return 0; return 1; }}"),
            )
            .unwrap();
            let out = Command::new(cargo_portable_bin())
                .current_dir(tmp.path())
                .env_remove("SDKROOT")
                .env_remove("MACOSX_DEPLOYMENT_TARGET")
                .args(["cc", "--target", triple, file, "-o", "check"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{triple} {file}: {out:?}");
        }
    }
}

#[test]
fn mingw_stat_redirects_link_for_both_file_sizes() {
    let tmp = TempDir::new("stat");
    fs::write(
        tmp.path().join("stat.c"),
        r#"
#include <stdio.h>
#include <sys/stat.h>
int main(void) {
    struct stat a, b, c;
    FILE *f = fopen("stat.c", "rb");
    if (!f || stat("stat.c", &a) || fstat(fileno(f), &b) || wstat(L"stat.c", &c)) return 1;
    return a.st_size <= 0 || a.st_size != b.st_size || a.st_size != c.st_size ||
           a.st_mtime <= 0 || a.st_mtime != b.st_mtime || a.st_mtime != c.st_mtime;
}
"#,
    )
    .unwrap();
    for triple in ["i686-pc-windows-gnu", "x86_64-pc-windows-gnu"] {
        if !target_installed(triple)
            || cross_sysroot::clang::find(&cargo_portable::Target::parse(triple).unwrap()).is_err()
        {
            continue;
        }
        for bits in [32, 64] {
            let out = Command::new(cargo_portable_bin())
                .current_dir(tmp.path())
                .args([
                    "cc",
                    "--target",
                    triple,
                    &format!("-D_FILE_OFFSET_BITS={bits}"),
                    "stat.c",
                    "-o",
                    "stat.exe",
                ])
                .output()
                .unwrap();
            assert!(out.status.success(), "{triple} {bits}: {out:?}");
            if cfg!(windows) {
                assert!(
                    Command::new(tmp.path().join("stat.exe"))
                        .current_dir(tmp.path())
                        .status()
                        .unwrap()
                        .success()
                );
            }
        }
    }
}

#[test]
fn standalone_compile_validates_abi_before_discovery() {
    for (target, error) in [
        (
            "x86_64-unknown-linux-gnu.2.99",
            "unknown glibc version 2.99",
        ),
        (
            "aarch64-unknown-linux-gnu.2.16",
            "glibc 2.16 is older than 2.17",
        ),
        ("x86_64-unknown-netbsd.9", "older than every release"),
        ("x86_64-unknown-freebsd.12", "older than every release"),
        ("aarch64-unknown-freebsd.13", "older than every release"),
        ("x86_64-unknown-openbsd.7.7", "older than every release"),
        ("riscv64gc-unknown-netbsd.10.1", "requires release 11.0"),
    ] {
        let out = Command::new(cargo_portable_bin())
            .env("RUSTC", "missing-rustc")
            .env("CLANG", "missing-clang")
            .args(["cc", "--target", target, "-c", "probe.c"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(error),
            "{out:?}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn bare_clang_reuses_system_probe_but_follows_path_changes() {
    use std::os::unix::fs::PermissionsExt;
    let Some(clang) = cross_sysroot::toolchain::which_versioned("clang") else {
        return;
    };
    if cross_sysroot::cache::compiler_id(&clang, "clang").is_none() {
        return;
    }
    let tmp = TempDir::new("bare-clang");
    let root = tmp.path();
    let cache = root.join("cache");
    let name = clang.file_name().unwrap();
    let mut cmd = Command::new(cargo_portable_bin());
    cmd.current_dir(root)
        .env("CLANG", name)
        .env("PATH", clang.parent().unwrap())
        .env("CARGO_PORTABLE_CACHE_DIR", &cache)
        .args([
            "cc",
            "-target",
            "x86_64-linux-gnu",
            "-c",
            "empty.s",
            "-o",
            "empty.o",
        ]);
    fs::write(root.join("empty.s"), "").unwrap();
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(cache.join("clang").is_dir());
    let launcher = root.join(name);
    fs::write(
        &launcher,
        "#!/bin/sh\n[ \"$1\" = --version ] || exit 0\necho custom-launcher >&2\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    let out = cmd.env("PATH", root).output().unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("custom-launcher"),
        "{out:?}"
    );
}

#[cfg(unix)]
#[test]
fn standalone_compile_skips_rust_and_tracks_clang_launcher() {
    let tmp = TempDir::new("standalone");
    let root = tmp.path();
    fs::create_dir(root.join("parts")).unwrap();
    fs::write(root.join("parts/linux"), []).unwrap();
    fs::write(root.join("args.rsp"), "-c probe.c").unwrap();
    let clang = root.join("clang");
    // A native launcher can change its compiler without changing its own file.
    fs::write(
        root.join("launcher.rs"),
        r#"fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args[0] == "--version" {
        let Ok(major) = std::env::var("MAJOR") else { std::process::exit(1) };
        println!("clang version {}.0.0", major);
    } else {
        println!("{} {}", std::process::id(), args.join(" "));
    }
}
"#,
    )
    .unwrap();
    let status = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg(root.join("launcher.rs"))
        .arg("-o")
        .arg(&clang)
        .status()
        .unwrap();
    assert!(status.success());
    let mut cmd = Command::new(cargo_portable_bin());
    cmd.current_dir(root)
        .env_clear()
        .env("CLANG", &clang)
        .env("RUSTC", root.join("missing-rustc"))
        .env("CARGO_PORTABLE_DATA", root)
        .env("CARGO_PORTABLE_CACHE_DIR", root.join("cache"))
        .args(["cc", "--target=aarch64-unknown-linux-gnu", "@args.rsp"])
        .stdout(std::process::Stdio::piped());
    let mut compile = |major: &str| {
        let child = cmd.env("MAJOR", major).spawn().unwrap();
        let pid = child.id();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let args = String::from_utf8(out.stdout).unwrap();
        assert!(args.starts_with(&format!("{pid} ")), "{args}");
        assert!(args.contains("-c probe.c"));
        args.contains("--no-default-config")
    };
    assert!(!compile("15"));
    assert!(compile("20"));
    let out = cmd.env_remove("MAJOR").output().unwrap();
    assert!(!out.status.success(), "explicit CLANG must pass --version");
    #[cfg(not(feature = "embedded-clang"))]
    {
        cmd.env_remove("CLANG").env("PATH", root);
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let args = String::from_utf8(out.stdout).unwrap();
        assert!(args.contains("-c probe.c") && !args.contains("--no-default-config"));
    }
    fs::write(root.join("args.rsp"), "probe.o -o probe").unwrap();
    let out = cmd.output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("missing-rustc"));
}

#[test]
fn compiler_rt_waits_for_objects_and_only_joins_final_links() {
    let triple = "x86_64-unknown-linux-gnu";
    let target = cargo_portable::Target::parse(triple).unwrap();
    if !target_installed(triple) || cross_sysroot::clang::find(&target).is_err() {
        return;
    }
    let tmp = TempDir::new("compiler-rt");
    let root = tmp.path();
    let cache = root.join("cache");
    fs::create_dir(root.join("parts")).unwrap();
    fs::write(root.join("parts/linux"), []).unwrap();
    fs::write(
        root.join("value.c"),
        r#"
extern __int128 convert(long double) __asm__("__fixxfti");
__int128 value(void) { return convert(0x1p70L); }
"#,
    )
    .unwrap();
    let cc = |args: &[&str]| {
        let out = Command::new(cargo_portable_bin())
            .current_dir(root)
            .env("CARGO_PORTABLE_DATA", root)
            .env("CARGO_PORTABLE_CACHE_DIR", &cache)
            .env("CARGO_PORTABLE_VERBOSE", "1")
            .args(["cc", "--target", triple])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stderr).unwrap()
    };
    for flag in ["-E", "-M", "-fsyntax-only", "-###"] {
        cc(&[flag, "-c", "value.c"]);
    }
    assert!(!cache.join("compiler-rt").exists());
    cc(&["-c", "-fPIC", "-D__fixxfti=wrong", "value.c"]);
    let link = [
        "-shared",
        "-nodefaultlibs",
        "-Wl,-z,defs",
        "value.o",
        "-o",
        "libvalue.so",
    ];
    let log = cc(&link);
    assert_eq!(log.matches("libcompiler_rt.a").count(), 1, "{log}");
    // Simulate Cargo retaining the object after a cache clean.
    fs::remove_dir_all(cache.join("compiler-rt")).unwrap();
    let out = Command::new(cargo_portable_bin())
        .current_dir(root)
        .env("CARGO_PORTABLE_DATA", root)
        .env("CARGO_PORTABLE_CACHE_DIR", &cache)
        .args(["prepare", "--offline", "--compiler-rt", "--target", triple])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(cc(&link).contains("libcompiler_rt.a"));
    for log in [
        cc(&["-nostdlib", "-shared", "value.o", "-o", "bare.so"]),
        cc(&[
            "-Wl,-r",
            "-no-pie",
            "-nostartfiles",
            "-nodefaultlibs",
            "value.o",
            "-o",
            "partial.o",
        ]),
    ] {
        assert!(!log.contains("libcompiler_rt.a"), "{log}");
    }
}

#[cfg(feature = "embedded-clang")]
#[test]
fn embedded_clang_supplies_bindgen_before_any_wrapper_runs() {
    let Some(lib) = cross_sysroot::clang::Embedded::LIBRARY else {
        return;
    };
    if !target_installed("wasm32-wasip1") {
        return;
    }
    let tmp = TempDir::new("bindgen cache");
    fs::create_dir(tmp.path().join("parts")).unwrap();
    fs::write(tmp.path().join("parts/wasi"), []).unwrap();
    let mut cmd = Command::new(cargo_portable_bin());
    cmd.current_dir(tmp.path())
        .env_remove("CLANG")
        .env_remove("CARGO_TARGET_DIR")
        .env("CARGO_PORTABLE_DATA", tmp.path())
        .env("CARGO_PORTABLE_CACHE_DIR", tmp.path())
        .args([
            "env",
            "--json",
            "--target=wasm32-wasip1",
            "--offline",
            "--bindgen",
        ]);
    let run = |cmd: &mut Command| {
        let output = cmd.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let explicit = run(cmd.env("LIBCLANG_PATH", "custom"));
    assert!(explicit["env"].get("LIBCLANG_PATH").is_none());
    assert!(explicit["env"].get("CLANG_PATH").is_none());
    assert!(!tmp.path().join("clang").exists());
    let custom = run(cmd.env_remove("LIBCLANG_PATH").env("CLANG_PATH", "custom"));
    assert!(custom["env"].get("CLANG_PATH").is_none());
    let automatic = run(cmd.env_remove("CLANG_PATH"));
    let driver = Path::new(automatic["env"]["CLANG_PATH"].as_str().unwrap());
    assert!(driver.is_file() && driver.starts_with(tmp.path().join("clang")));
    let dir = Path::new(automatic["env"]["LIBCLANG_PATH"].as_str().unwrap());
    let library = dir.join(Path::new(lib).file_name().unwrap());
    assert!(library.starts_with(tmp.path().join("clang")));
    assert!(automatic["env"]["BINDGEN_EXTRA_CLANG_ARGS_wasm32_wasip1"].is_string());
    let expected = cross_sysroot::data::hash_file(&library).unwrap();
    let len = library.metadata().unwrap().len();
    fs::File::create(&library).unwrap().set_len(len).unwrap();
    assert_eq!(run(&mut cmd), automatic);
    assert_eq!(cross_sysroot::data::hash_file(&library).unwrap(), expected);

    // A missing header pack must not hide the local library from build.rs.
    fs::remove_file(tmp.path().join("parts/wasi")).unwrap();
    fs::write(
        tmp.path().join("Cargo.toml"),
        r#"
        [package]
        name = "bindgen"
        version = "0.1.0"
        edition = "2024"
        [lib]
        path = "lib.rs"
        [build-dependencies]
        clang-sys = { path = "dep" }
        [features]
        load = ["clang-sys/runtime"]
        [workspace]
    "#,
    )
    .unwrap();
    let dep = tmp.path().join("dep");
    fs::create_dir_all(dep.join("src")).unwrap();
    fs::write(dep.join("src/lib.rs"), "").unwrap();
    fs::write(
        dep.join("Cargo.toml"),
        "[package]\nname='clang-sys'\nversion='1.0.0'\nedition='2024'\n[features]\nruntime=[]\n",
    )
    .unwrap();
    fs::write(tmp.path().join("lib.rs"), "").unwrap();
    fs::write(
        tmp.path().join("build.rs"),
        r#"
        fn main() {
            for (key, expected) in [("LIBCLANG_PATH", "EXPECTED_DIR"), ("CLANG_PATH", "EXPECTED_DRIVER")] {
                println!("cargo:rerun-if-env-changed={expected}");
                assert_eq!(std::env::var_os(key), if cfg!(feature = "load") { std::env::var_os(expected) } else { None });
            }
            assert!(std::env::var_os("BINDGEN_EXTRA_CLANG_ARGS_wasm32_wasip1").is_none());
        }
    "#,
    )
    .unwrap();
    let mut check = Command::new(cargo_portable_bin());
    check
        .current_dir(tmp.path())
        .env_remove("CLANG")
        .env_remove("CLANG_PATH")
        .env_remove("LIBCLANG_PATH")
        .env_remove("CARGO_PORTABLE_BINDGEN")
        .env_remove("BINDGEN_EXTRA_CLANG_ARGS_wasm32_wasip1")
        .env_remove("CARGO_TARGET_DIR")
        .env("EXPECTED_DIR", dir)
        .env("EXPECTED_DRIVER", driver)
        .env("CARGO_PORTABLE_DATA", tmp.path())
        .env("CARGO_PORTABLE_CACHE_DIR", tmp.path())
        .args(["check", "--offline", "--target=wasm32-wasip1"]);
    let out = check.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let out = check.arg("-Fload").output().unwrap();
    assert!(out.status.success(), "{out:?}");

    // Cargo's [env] defaults would lose to any values exported by the wrapper.
    let cargo = tmp.path().join(".cargo");
    fs::create_dir_all(&cargo).unwrap();
    let config = cargo.join("config.toml");
    fs::write(&config, "[env]\nLIBCLANG_PATH = { value = 'local-lib' }\n").unwrap();
    let out = check
        .env("EXPECTED_DIR", "local-lib")
        .env_remove("EXPECTED_DRIVER")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");

    fs::remove_file(config).unwrap();
    let out = check
        .args(["--config", "env.CLANG_PATH='local-driver'"])
        .env("EXPECTED_DIR", dir)
        .env("EXPECTED_DRIVER", "local-driver")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[cfg(feature = "embedded-clang")]
#[test]
fn embedded_clang_waits_for_native_wrappers() {
    if !target_installed("wasm32-wasip1") {
        return;
    }
    let tmp = TempDir::new("lazy-clang");
    let cache = tmp.path().join("cache");
    let mut env = Command::new(cargo_portable_bin());
    env.current_dir(tmp.path())
        .env_remove("CLANG")
        .env_remove("CARGO_TARGET_DIR")
        .env("CARGO_PORTABLE_CACHE_DIR", &cache)
        .args(["env", "--shell=sh", "--target=wasm32-wasip1", "--offline"]);
    let out = env.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    let cc = PathBuf::from(unquote_sh_value(
        stdout
            .lines()
            .find_map(|l| l.strip_prefix("export CC_wasm32_wasip1="))
            .unwrap(),
    ));
    assert!(!cache.join("clang").exists());

    // Exported wrappers must not rediscover the compiler in the caller's shell.
    fs::create_dir(tmp.path().join("parts")).unwrap();
    fs::write(tmp.path().join("parts/wasi"), []).unwrap();
    fs::write(
        tmp.path().join("probe.c"),
        "#include <stddef.h>\nsize_t n;\n",
    )
    .unwrap();
    let compile = |i| {
        Command::new(&cc)
            .current_dir(tmp.path())
            .env("CARGO_PORTABLE_DATA", tmp.path())
            .env("CARGO_PORTABLE_CACHE_DIR", tmp.path().join("other"))
            .env("CLANG", "missing")
            .env("RUSTC", "missing")
            .env("PATH", "")
            .args(["-c", "probe.c", "-o"])
            .arg(format!("{i}.o"))
            .spawn()
            .unwrap()
    };
    let children: Vec<_> = (0..4).map(compile).collect();
    for (i, mut child) in children.into_iter().enumerate() {
        assert!(child.wait().unwrap().success());
        assert!(
            fs::read(tmp.path().join(format!("{i}.o")))
                .unwrap()
                .starts_with(b"\0asm")
        );
    }
    let config = cargo_portable::wrapper::Config::read(cc.parent().unwrap()).unwrap();
    let (exe, _, version) = config.clang.unwrap();
    let runtime =
        cross_sysroot::compiler_rt::cached(&cache, &config.target, Some((&exe, &version))).unwrap();
    assert!(!tmp.path().join("other/compiler-rt").exists());
    assert!(exe.is_file() && exe.starts_with(cache.join("clang")));
    let marker = exe.with_file_name("reuse-marker");
    fs::write(&marker, []).unwrap();
    assert_eq!(env.output().unwrap().stdout, stdout.as_bytes());
    assert!(compile(4).wait().unwrap().success());
    assert!(marker.exists(), "warm wrapper replaced the cache entry");
    // Setup must detect same-length corruption before probing, without
    // relying on a later wrapper invocation to repair the entry.
    let expected = cross_sysroot::data::hash_file(&exe).unwrap();
    let len = exe.metadata().unwrap().len();
    fs::File::create(&exe).unwrap().set_len(len).unwrap();
    assert_eq!(env.output().unwrap().stdout, stdout.as_bytes());
    assert_eq!(cross_sysroot::data::hash_file(&exe).unwrap(), expected);
    // Warm wrappers still catch incomplete restores without a full hash.
    fs::write(&exe, []).unwrap();
    assert!(compile(5).wait().unwrap().success());
    assert_eq!(cross_sysroot::data::hash_file(&exe).unwrap(), expected);
    // Wrappers don't populate standalone driver metadata. Block its lock
    // even for privileged test users so the link must use the compile result.
    let driver = format!(
        "driver-{}-{}-{}.lock",
        config.target.spec(),
        cross_sysroot::VERSION,
        cross_sysroot::cache::hash(b"")
    );
    fs::create_dir(cache.join("compiler-rt").join(driver)).unwrap();
    let standalone = |args: &[&str]| {
        let out = Command::new(cargo_portable_bin())
            .current_dir(tmp.path())
            .env_remove("CLANG")
            .env("CARGO_PORTABLE_DATA", tmp.path())
            .env("CARGO_PORTABLE_CACHE_DIR", &cache)
            .env("CARGO_PORTABLE_VERBOSE", "1")
            .args(["cc", "--target=wasm32-wasip1"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        out
    };
    standalone(&["-c", "probe.c", "-o", "standalone.o"]);
    fs::File::create(&exe).unwrap().set_len(len).unwrap();
    standalone(&["-c", "probe.c", "-o", "standalone.o"]);
    assert_eq!(cross_sysroot::data::hash_file(&exe).unwrap(), expected);
    for input in ["probe.c", "standalone.o"] {
        let out = standalone(&[
            "-nodefaultlibs",
            "-nostartfiles",
            "-Wl,--no-entry",
            input,
            "-o",
            "standalone.wasm",
        ]);
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(runtime.to_str().unwrap()),
            "{out:?}"
        );
    }
    fs::remove_file(&exe).unwrap();
    let out = Command::new(&cc)
        .current_dir(tmp.path())
        .env("CARGO_PORTABLE_VERBOSE", "1")
        .env("CARGO_PORTABLE_CACHE_DIR", tmp.path().join("other"))
        .env("PATH", "")
        .args([
            "-nodefaultlibs",
            "-nostartfiles",
            "-Wl,--no-entry",
            "0.o",
            "-o",
            "out.wasm",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(runtime.to_str().unwrap()),
        "{out:?}"
    );
    assert!(!exe.exists(), "link re-extracted the driver");
}

#[cfg(feature = "embedded-clang")]
#[test]
fn embedded_clang_compiles_without_a_system_compiler() {
    let tmp = TempDir::new("embedded-clang");
    let mut cmd = Command::new(cargo_portable_bin());
    #[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
    cmd.env(
        "RUSTC",
        cargo_portable::Toolchain::detect()
            .unwrap()
            .sysroot
            .join("bin/rustc"),
    );
    cmd.current_dir(tmp.path())
        .env("CARGO_PORTABLE_CACHE_DIR", tmp.path())
        .env("CLANG", "missing-clang")
        .env("PATH", "")
        .args([
            "clang",
            "--target=aarch64-linux-musl",
            "-ffreestanding",
            "-c",
            "probe.c",
        ]);
    fs::write(
        tmp.path().join("probe.c"),
        "#include <stddef.h>\nsize_t n;\n",
    )
    .unwrap();
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = fs::read(tmp.path().join("probe.o")).unwrap();
    let obj = ElfFile64::<LittleEndian>::parse(&*bytes).unwrap();
    assert_eq!(obj.architecture(), Architecture::Aarch64);
    let cache = |op: &str, success: bool| {
        let out = Command::new(cargo_portable_bin())
            .env("CARGO_PORTABLE_CACHE_DIR", tmp.path())
            .args(["cache", op])
            .output()
            .unwrap();
        assert_eq!(out.status.success(), success, "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let list = cache("list", true);
    assert!(list.starts_with("clang/"), "{list}");
    let entry = tmp.path().join(list.trim());
    cache("verify", true);
    fs::remove_file(
        entry
            .join("bin")
            .join(format!("clang{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    cache("verify", false);
    assert!(cmd.output().unwrap().status.success());
    cache("verify", true);
    let major = if cfg!(any(
        target_os = "macos",
        all(target_os = "linux", target_env = "gnu")
    )) {
        23
    } else {
        22
    };
    fs::remove_file(entry.join(format!("lib/clang/{major}/include/stdarg.h"))).unwrap();
    assert!(cmd.output().unwrap().status.success());
    cache("verify", true);
    assert!(
        !cmd.arg("-invalid-option")
            .output()
            .unwrap()
            .status
            .success()
    );

    #[cfg(unix)]
    if target_installed("wasm32-wasip1") {
        use std::os::unix::fs::PermissionsExt;
        let fallback = tmp.path().join("clang-20");
        fs::write(&fallback, "#!/bin/sh\necho 'clang version 20 (fallback)'\n").unwrap();
        fs::set_permissions(&fallback, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir(tmp.path().join("parts")).unwrap();
        fs::write(tmp.path().join("parts/wasi"), []).unwrap();
        let mut cc = Command::new(cargo_portable_bin());
        cc.env_clear()
            .env(
                "RUSTC",
                cargo_portable::Toolchain::detect()
                    .unwrap()
                    .sysroot
                    .join("bin/rustc"),
            )
            .env("PATH", tmp.path())
            .env("CARGO_PORTABLE_CACHE_DIR", tmp.path())
            .env("CARGO_PORTABLE_DATA", tmp.path())
            .args(["cc", "--target=wasm32-wasip1", "--version"]);
        // Warm the standalone version cache before disabling execution.
        for _ in 0..2 {
            let out = cc.output().unwrap();
            assert!(
                out.status.success()
                    && !String::from_utf8_lossy(&out.stdout).contains("(fallback)"),
                "{out:?}"
            );
        }
        assert!(
            cache("list", true)
                .lines()
                .any(|key| key.starts_with("clang/embedded-version-"))
        );
        // Preserve the pinned bytes so the loader failure exercises fallback
        // rather than the corrupt-entry repair path.
        fs::set_permissions(entry.join("bin/clang"), fs::Permissions::from_mode(0o644)).unwrap();
        let out = cc.output().unwrap();
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains("(fallback)"),
            "{out:?}"
        );
        let warning = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            warning
                .matches("warning: embedded clang unavailable")
                .count(),
            1,
            "{warning}"
        );
        assert!(
            warning.contains("failed to start") && warning.contains("clang-20"),
            "{warning}"
        );
        fs::remove_file(fallback).unwrap();
        let out = cc.output().unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success()
                && error.contains("failed to start")
                && error.contains("install clang"),
            "{out:?}"
        );
    }
    cache("clean", true);
    assert!(!entry.exists());
}

#[test]
fn glibc_header_probes_follow_the_version_pin() {
    let triple = "x86_64-unknown-linux-gnu";
    if !target_installed(triple)
        || cross_sysroot::clang::find(&cargo_portable::Target::parse(triple).unwrap()).is_err()
    {
        return;
    }
    let tmp = TempDir::new("glibc-headers");
    let src = tmp.path().join("probe.c");
    fs::write(
        &src,
        r#"
        #include <features.h>
        #if __has_include(<threads.h>) != (__GLIBC_MINOR__ >= 28)
        #error wrong threads.h visibility
        #endif
        #if __has_include(<sys/single_threaded.h>) != (__GLIBC_MINOR__ >= 32)
        #error wrong single_threaded.h visibility
        #endif
    "#,
    )
    .unwrap();
    for minor in [27, 28, 31, 32] {
        let out = Command::new(cargo_portable_bin())
            .args([
                "cc",
                "--target",
                &format!("{triple}.2.{minor}"),
                "-fsyntax-only",
            ])
            .arg(&src)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "glibc 2.{minor}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[test]
fn libstdcxx_uses_gcc_headers_and_static_runtime_in_exported_wrappers() {
    let spec = "x86_64-unknown-linux-gnu.2.44";
    let target = cargo_portable::Target::parse(spec).unwrap();
    if Command::new("g++").arg("-dumpmachine").output().is_err()
        || cross_sysroot::clang::find(&target).is_err()
    {
        eprintln!("skipping libstdc++ test: needs g++ and clang");
        return;
    }
    let tmp = TempDir::new("libstdcxx");
    let out = Command::new(cargo_portable_bin())
        .args(["env", "--shell", "sh", "--target", spec])
        .env("CARGO_PORTABLE_GXX", "g++")
        .env("CARGO_TARGET_DIR", tmp.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let vars = String::from_utf8(out.stdout).unwrap();
    let get = |name: &str| {
        let prefix = format!("export {name}_x86_64_unknown_linux_gnu=");
        unquote_sh_value(vars.lines().find_map(|l| l.strip_prefix(&prefix)).unwrap())
    };
    assert_eq!(get("CXXSTDLIB"), "stdc++");
    fs::write(
        tmp.path().join("hello.cpp"),
        r#"
        #include <string>
        #ifndef __GLIBCXX__
        #error expected GCC headers
        #endif
        int main() { return std::string(100, 'x').size() != 100; }
    "#,
    )
    .unwrap();
    let mut direct = Command::new(cargo_portable_bin());
    direct.args([
        "c++",
        "--target",
        spec,
        "-stdlib=libstdc++",
        "-Wl,--trace-symbol,-lc++",
        "-Werror",
        "hello.cpp",
        "-o",
        "direct",
    ]);
    let mut compile = Command::new(get("CXX"));
    compile.args(["-c", "hello.cpp", "-o", "hello.o"]);
    let mut link = Command::new(get("CC"));
    link.args(["hello.o", "-l", "stdc++", "-o", "wrapped"]);
    for mut cmd in [direct, compile, link] {
        let out = cmd
            .current_dir(tmp.path())
            .env_remove("CARGO_PORTABLE_GXX")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{cmd:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let mixed = Command::new(get("CC"))
        .current_dir(tmp.path())
        .args(["hello.o", "-Wl,-lc++", "-o", "mixed"])
        .output()
        .unwrap();
    assert!(!mixed.status.success());
    assert!(String::from_utf8_lossy(&mixed.stderr).contains("cannot mix libc++ and libstdc++"));
    for name in ["direct", "wrapped"] {
        let exe = tmp.path().join(name);
        let (ok, stdout, stderr) = audit(spec, &exe);
        assert!(ok && !stdout.contains("libstdc++.so"), "{stdout}{stderr}");
        assert!(Command::new(exe).status().unwrap().success());
    }
}

#[cfg(unix)]
#[test]
fn automatic_libstdcxx_tracks_gxx_launcher() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let tmp = TempDir::new("gxx-probes");
    let root = tmp.path();
    symlink(cargo_portable_bin(), root.join("c++")).unwrap();
    fs::write(
        root.join("config"),
        "target=x86_64-unknown-linux-gnu\nrust_sysroot=/\nrust_lld=/unused\n\
         clang=/usr/bin/true\nclang_version=clang version 20\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("include/c++/bits")).unwrap();
    fs::create_dir(root.join("parts")).unwrap();
    for file in [
        "parts/linux",
        "libstdc++.a",
        "include/c++/vector",
        "include/c++/bits/c++config.h",
    ] {
        fs::write(root.join(file), []).unwrap();
    }
    let gxx = root.join("g++");
    fs::write(
        &gxx,
        r#"#!/bin/sh
case "$1" in
    -dumpmachine) echo "$MACHINE" ;;
    -print-file-name=*) echo "$PWD/libstdc++.a" ;;
    -E) echo '#include <...>' >&2; echo " $PWD/include/c++" >&2 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&gxx, fs::Permissions::from_mode(0o755)).unwrap();
    let mut cmd = Command::new(root.join("c++"));
    cmd.current_dir(root)
        .env_clear()
        .env("PATH", root)
        .env("CARGO_PORTABLE_DATA", root)
        .env("CARGO_PORTABLE_CACHE_DIR", root.join("cache"))
        // This probe tests g++ discovery. /usr/bin/true cannot produce objects.
        .args(["-stdlib=libstdc++", "-fsyntax-only", "test.cpp"]);
    assert!(
        cmd.env("MACHINE", "x86_64-linux-gnu")
            .status()
            .unwrap()
            .success()
    );
    let out = cmd.env("MACHINE", "aarch64-linux-gnu").output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("targets aarch64-linux-gnu"));
}

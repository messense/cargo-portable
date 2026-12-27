//! Exercise the cc driver's split compile-and-link path.
use cross_sysroot::{Target, Toolchain, clang};
use std::fs;
use std::path::Path;
use std::process::Command;

const TARGET: &str = "x86_64-unknown-linux-gnu";

fn with_driver(label: &str, test: impl FnOnce(&Path)) {
    let tc = Toolchain::detect().unwrap();
    if tc.check_target_installed(TARGET).is_err()
        || clang::find(&Target::parse(TARGET).unwrap()).is_err()
    {
        eprintln!("skipping {TARGET}: missing target or C compiler");
        return;
    }
    let dir = tempfile::Builder::new().prefix(label).tempdir().unwrap();
    test(dir.path());
}

fn cc(dir: &Path, args: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_cargo-portable"))
        .current_dir(dir)
        .args(["cc", "--target", TARGET])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

#[test]
fn legacy_glibc_standalone_link_does_not_lower_rust_floor() {
    with_driver("legacy-glibc", |dir| {
        let run = |args: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_cargo-portable"))
                .current_dir(dir)
                .args(args)
                .output()
                .unwrap()
        };
        fs::write(
            dir.join("main.c"),
            r#"
            #define _GNU_SOURCE
            #include <pthread.h>
            #include <string.h>
            #if __GLIBC_MINOR__ != EXPECTED_MINOR
            #error wrong header version
            #endif
            int main(void) {
                char name[5];
                memcpy(name, "test", 5);
                return pthread_setname_np(pthread_self(), name);
            }
        "#,
        )
        .unwrap();
        for minor in 12..=16 {
            let pin = format!("{TARGET}.2.{minor}");
            let compile = run(&[
                "cc",
                "-target",
                &format!("x86_64-linux-gnu.2.{minor}"),
                &format!("-DEXPECTED_MINOR={minor}"),
                "-fno-builtin",
                "-c",
                "main.c",
            ]);
            assert!(compile.status.success(), "{compile:?}");
            let link = run(&["cc", "--target", &pin, "main.o", "-lpthread", "-o", "app"]);
            assert!(link.status.success(), "{link:?}");
            let audit = run(&["audit", "--target", &pin, "app"]);
            assert!(audit.status.success(), "{audit:?}");
            // memcpy raises the requirement above pthread_setname_np starting at 2.14.
            let expected = if minor < 14 {
                "GLIBC_2.12"
            } else {
                "GLIBC_2.14"
            };
            assert!(
                String::from_utf8_lossy(&audit.stdout).contains(expected),
                "{audit:?}"
            );
            let rust = run(&["sysroot", "--target", &pin]);
            assert!(!rust.status.success(), "{rust:?}");
            assert!(String::from_utf8_lossy(&rust.stderr).contains("older than 2.17"));
        }

        // Pull in libc++'s aligned new, which normally calls glibc 2.16's aligned_alloc.
        let pin = "x86_64-unknown-linux-gnu.2.12";
        fs::write(
            dir.join("aligned.cpp"),
            "#include <chrono>\nstruct alignas(64) A {}; int main() { delete new A; return std::chrono::steady_clock::now().time_since_epoch().count() == 0; }",
        )
        .unwrap();
        let cxx = run(&[
            "c++",
            "--target",
            pin,
            "-std=c++17",
            "aligned.cpp",
            "-o",
            "cpp",
        ]);
        assert!(cxx.status.success(), "{cxx:?}");
        let audit = run(&["audit", "--target", pin, "cpp"]);
        assert!(audit.status.success(), "{audit:?}");
    });
}

#[test]
fn glibc_c_links_math_only_when_used() {
    with_driver("glibc-math", |dir| {
        // SQLite probes ceil, then assumes the same flags also resolve log.
        for (expr, needs_math) in [("argc", false), ("ceil(argc) + log(argc)", true)] {
            fs::write(
                dir.join("math.c"),
                format!(
                    "#include <math.h>\nint main(int argc, char **argv) {{ return (int)({expr}); }}"
                ),
            )
            .unwrap();
            cc(dir, &["-fno-builtin", "math.c", "-o", "app"]);
            let bytes = fs::read(dir.join("app")).unwrap();
            let elf = goblin::elf::Elf::parse(&bytes).unwrap();
            assert_eq!(elf.libraries.contains(&"libm.so.6"), needs_math);
        }
    });
}

#[test]
fn arm_warns_only_when_overriding_immediate_binding() {
    let triple = "armv7-unknown-linux-gnueabihf";
    if Toolchain::detect()
        .unwrap()
        .check_target_installed(triple)
        .is_err()
        || clang::find(&Target::parse(triple).unwrap()).is_err()
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.c"), "int main(void) { return 0; }").unwrap();
    for (version, flags, warn) in [
        ("2.17", "-Wl,-z,now", true),
        ("2.22", "-Wl,-zlazy,-znow", true),
        ("2.22", "-Wl,-znow,-z,lazy", false),
        ("2.23", "-Wl,-z,now", false),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_cargo-portable"))
            .current_dir(dir.path())
            .args([
                "cc",
                "--target",
                &format!("{triple}.{version}"),
                "main.c",
                flags,
                "-o",
                "app",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            stderr.contains("overriding `-z now` with `-z lazy`"),
            warn,
            "{version} {flags}: {stderr}"
        );
    }
}

#[test]
fn long_link_preserves_paths_through_both_response_files() {
    with_driver("response", |dir| {
        fs::write(dir.join("main.c"), "int main(void) { return 0; }").unwrap();
        cc(dir, &["-c", "main.c", "-o", "entrée point.o"]);
        let padding = "-L'unused search path' ".repeat(240);
        fs::write(
            dir.join("link.rsp"),
            format!("{padding}'entrée point.o' -o 'linked app'"),
        )
        .unwrap();
        cc(dir, &["@link.rsp"]);
        assert!(dir.join("linked app").is_file());
    });
}

#[test]
fn file_probe_matches_linker_specific_glibc_startup_object() {
    if Toolchain::detect()
        .unwrap()
        .check_target_installed(TARGET)
        .is_err()
    {
        return;
    }
    let probe = |linker: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_cargo-portable"))
            .args([
                "cc",
                "-target",
                "x86_64-linux-gnu",
                linker,
                "-print-file-name=crtbeginS.o",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let path = std::path::PathBuf::from(String::from_utf8(out.stdout).unwrap().trim());
        assert!(path.is_file(), "{path:?}");
        path
    };
    let ordinary = probe("-fuse-ld=mold");
    assert_eq!(
        probe("-fuse-ld=lld"),
        ordinary.with_file_name("lld").join("crtbeginS.o")
    );
}

#[test]
fn compiler_and_linker_flags_stay_in_their_phase() {
    with_driver("phases", |dir| {
        fs::write(dir.join("main.c"), "int main(void) { return 0; }").unwrap();
        cc(
            dir,
            &[
                "-c",
                "-Werror",
                "-fuse-ld=mold",
                "--ld-path=lld",
                "main.c",
                "-o",
                "main.o",
            ],
        );
        cc(dir, &["-isysroot", ".", "main.o", "-o", "app"]);
        cc(dir, &["main.o", "-l", "-Wl,m", "-o", "forwarded"]);
        cc(dir, &["-isysroot", ".", "main.c", "-o", "one-step"]);
    });
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[test]
fn msan_tracks_c_writes_to_rust_memory() {
    let triple = "x86_64-unknown-linux-gnumsan";
    let target = Target::parse(triple).unwrap();
    let tc = Toolchain::detect().unwrap();
    if tc.check_target_installed(triple).is_err() || clang::find(&target).is_err() {
        eprintln!("skipping {triple}: missing target or C compiler");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let setup = cargo_portable::Setup::prepare_with_exe(
        &tc,
        &[target],
        dir,
        Path::new(env!("CARGO_BIN_EXE_cargo-portable")),
    )
    .unwrap();
    let (_, cc) = setup
        .env
        .iter()
        .find(|(k, _)| k.starts_with("CC_"))
        .unwrap();
    let run = |cmd: &mut Command| {
        let out = cmd.current_dir(dir).output().unwrap();
        assert!(out.status.success(), "{cmd:?}: {out:?}");
    };
    fs::write(
        dir.join("fill.c"),
        "void fill(unsigned char *p) { *p = 42; }",
    )
    .unwrap();
    run(Command::new(cc).args(["-c", "fill.c", "-o", "fill.o"]));
    fs::write(
        dir.join("main.rs"),
        r#"unsafe extern "C" { fn fill(p: *mut u8); }
        fn main() {
            let mut byte = std::mem::MaybeUninit::uninit();
            unsafe { fill(byte.as_mut_ptr()); assert_eq!(byte.assume_init(), 42); }
        }"#,
    )
    .unwrap();
    run(Command::new(&tc.rustc)
        .args([
            "--target",
            triple,
            "main.rs",
            "-Clink-arg=fill.o",
            "-o",
            "app",
        ])
        .arg(format!("-Clinker={cc}")));
    run(&mut Command::new(dir.join("app")));

    // Native configure probes must link without rustc providing the runtime.
    fs::write(
        dir.join("probe.c"),
        "#include <sanitizer/msan_interface.h>\nint main(void) { int x = 42; __msan_check_mem_is_initialized(&x, sizeof x); return 0; }",
    )
    .unwrap();
    run(Command::new(cc).args(["probe.c", "fill.o", "-o", "probe"]));
    run(&mut Command::new(dir.join("probe")));
}

#[test]
fn language_applies_to_following_inputs_until_reset() {
    with_driver("language", |dir| {
        fs::write(
            dir.join("main.c.in"),
            "int class; int calc(void); int main(void) { return calc() + class; }",
        )
        .unwrap();
        fs::write(
            dir.join("calc.c"),
            "extern \"C\" int calc(void) { return 0; }",
        )
        .unwrap();
        fs::write(dir.join("tail.c"), "int namespace;").unwrap();
        cc(
            dir,
            &[
                "-x",
                "c",
                "main.c.in",
                "-xc++",
                "calc.c",
                "-x",
                "none",
                "tail.c",
                "-o",
                "app",
            ],
        );
    });
}

#[test]
fn dependencies_use_driver_outputs_not_temporary_objects() {
    with_driver("dependencies", |dir| {
        fs::write(dir.join("main.c"), "int main(void) { return 0; }\n").unwrap();
        let check = |args: &[&str], file: &str, target: &str| {
            cc(dir, args);
            let rule = fs::read_to_string(dir.join(file)).unwrap();
            assert_eq!(rule.trim(), format!("{target}: main.c"), "{args:?}");
        };
        check(
            &["-MD", "main.c", "-o", "my app.exe"],
            "my app.d",
            r"my\ app.exe",
        );
        check(&["-MMD", "main.c", "-oapp"], "app.d", "app");
        check(
            &["-MMD", "-MF", "inputs.d", "main.c", "-o", "prog"],
            "inputs.d",
            "prog",
        );
        check(
            &[
                "-MD",
                "-MFcustom.d",
                "-MTcustom",
                "-MQ",
                "two words",
                "main.c",
            ],
            "custom.d",
            r"custom two\ words",
        );
        check(&["-MMD", "main.c"], "main.d", "main.o");
    });
}

#[test]
fn thin_archive_alias_resolves_members_beside_the_original() {
    use ar_archive_writer::{
        ArchiveKind, DEFAULT_OBJECT_READER, NewArchiveMember, write_archive_to_stream,
    };
    with_driver("thin", |dir| {
        fs::write(dir.join("member.c"), "int member(void) { return 0; }").unwrap();
        cc(dir, &["-c", "member.c", "-o", "member.o"]);
        let archive = dir.join("thin.a");
        let member = NewArchiveMember::new(
            fs::read(dir.join("member.o")).unwrap(),
            &DEFAULT_OBJECT_READER,
            "member.o".into(),
        );
        write_archive_to_stream(
            &mut fs::File::create(&archive).unwrap(),
            &[member],
            ArchiveKind::Gnu,
            true,
            None,
        )
        .unwrap();
        let alias = cross_sysroot::stub_libs(&[("alias", Some(&archive))]).unwrap();
        fs::write(
            dir.join("main.c"),
            "int member(void); int main(void) { return member(); }",
        )
        .unwrap();
        cc(
            dir,
            &[
                "main.c",
                "-L",
                alias.to_str().unwrap(),
                "-lalias",
                "-o",
                "app",
            ],
        );
    });
}

#[test]
fn prepared_musl_cache_covers_c_and_explicit_cxx_links() {
    let triple = "x86_64-unknown-linux-musl";
    if Toolchain::detect()
        .unwrap()
        .check_target_installed(triple)
        .is_err()
        || clang::find(&Target::parse(triple).unwrap()).is_err()
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let name = if cfg!(windows) { "caché" } else { "caché\"" };
    let cache = dir.path().join(name);
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_cargo-portable"))
            .current_dir(dir.path())
            .env("CARGO_PORTABLE_CACHE_DIR", &cache)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        out.stdout
    };
    fs::write(dir.path().join("main.c"), "int main(void) { return 0; }").unwrap();
    fs::write(
        dir.path().join("throw.cpp"),
        "int main() { try { throw 42; } catch (int) { return 0; } }",
    )
    .unwrap();
    run(&["prepare", "--target", triple, "--compiler-rt", "--cxx"]);
    #[cfg(unix)]
    let _restore = {
        // Restore owner writes before TempDir cleanup, even on assertion failure.
        struct Restore<'a>(&'a Path);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                let _ = Command::new("chmod")
                    .args(["-R", "u+w"])
                    .arg(self.0)
                    .status();
            }
        }
        let restore = Restore(&cache);
        assert!(
            Command::new("chmod")
                .args(["-R", "a-w"])
                .arg(&cache)
                .status()
                .unwrap()
                .success()
        );
        restore
    };
    // Writable hosts can add optional Clang version metadata during compilation.
    for (src, obj) in [("main.c", "main.o"), ("throw.cpp", "throw.o")] {
        run(&["cc", "--target", triple, "-c", src, "-o", obj]);
    }
    let prepared = run(&["cache", "list"]);
    run(&["cc", "--target", triple, "main.o", "-o", "app"]);
    for lib in ["-lc++", "-lstdc++"] {
        run(&["cc", "--target", triple, "throw.o", lib, "-o", "app"]);
    }
    assert_eq!(run(&["cache", "list"]), prepared);
}

/// Build scripts written for gcc name libraries that these targets have under
/// another name or inside libc.
#[test]
fn linker_finds_gcc_library_names() {
    let tc = Toolchain::detect().unwrap();
    let folded: &[&str] = &["-lm", "-lpthread"];
    let mut tested = 0;
    for (triple, libs) in [
        ("x86_64-unknown-linux-gnu", &["-lgcc", "-lstdc++"][..]),
        (
            "x86_64-unknown-linux-musl",
            &["-lgcc", "-lgcc_s", "-lstdc++", "-ldl"],
        ),
        ("x86_64-unknown-linux-ohos", &["-lgcc", "-ldl"]),
        ("x86_64-unknown-freebsd", &["-lgcc", "-lstdc++"]),
        ("x86_64-unknown-netbsd", &["-lgcc"]),
        ("x86_64-pc-windows-gnu", &["-lwinpthread"]),
        ("wasm32-wasip1", &[]),
    ] {
        if tc.check_target_installed(triple).is_err()
            || clang::find(&Target::parse(triple).unwrap()).is_err()
        {
            eprintln!("skipping {triple}: missing target or C compiler");
            continue;
        }
        tested += 1;
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_cargo-portable"))
                .current_dir(dir.path())
                .args(["cc", "--target", triple])
                .args(args)
                .output()
                .unwrap()
        };
        let ok = |args: &[&str]| {
            let out = run(args);
            assert!(out.status.success(), "{triple} {args:?}: {out:?}");
        };
        fs::write(dir.path().join("main.c"), "int main(void) { return 0; }").unwrap();
        ok(&["-c", "main.c", "-o", "main.o"]);
        for lib in folded.iter().chain(libs) {
            ok(&["main.o", lib, "-o", "app"]);
        }
        ok(&["main.o", "-Wl,--wrap,-lm", "-o", "app"]);
        if triple == "x86_64-unknown-linux-musl" {
            for (arg, expected) in [
                ("-Wl,--trace-symbol,-lgcc_s", None),
                ("-Wl,-l,gcc_s", Some("/lib/ld-musl-x86_64.so.1")),
            ] {
                ok(&["main.o", arg, "-o", "app"]);
                let bytes = fs::read(dir.path().join("app")).unwrap();
                let elf = cargo_portable::audit::Audit::parse(&bytes).unwrap();
                assert_eq!(elf.interpreter.as_deref(), expected, "{arg}");
            }
        }
        let out = run(&["main.o", "-lmissing", "-o", "app"]);
        assert!(!out.status.success(), "{triple}: {out:?}");
        if triple.starts_with("wasm") {
            continue;
        }

        ok(&["main.o", "-latomic", "-o", "app"]);
        // A supplied libatomic wins over the fallback.
        fs::write(
            dir.path().join("own.c"),
            "int own(void); int main(void) { return own(); }",
        )
        .unwrap();
        fs::write(dir.path().join("atomic.c"), "int own(void) { return 0; }").unwrap();
        ok(&["-c", "own.c", "-o", "own.o"]);
        ok(&["-c", "atomic.c", "-o", "atomic.o"]);
        let object = fs::read(dir.path().join("atomic.o")).unwrap();
        fs::create_dir(dir.path().join("native")).unwrap();
        cross_sysroot::ar::write(
            &dir.path().join("native/libatomic.a"),
            &[("atomic.o".into(), object)],
            cross_sysroot::ar::Kind::Gnu,
        )
        .unwrap();
        ok(&["own.o", "-Lnative", "-latomic", "-o", "app"]);
        // Caller archives must beat both empty aliases and sysroot DSOs.
        if Target::parse(triple).unwrap().is_elf() {
            for lib in ["util", "m", "rt", "crypt"] {
                fs::copy(
                    dir.path().join("native/libatomic.a"),
                    dir.path().join(format!("native/lib{lib}.a")),
                )
                .unwrap();
                ok(&["own.o", "-Lnative", &format!("-l{lib}"), "-o", "app"]);
            }
        }
    }
    eprintln!("linked for {tested} targets");
}

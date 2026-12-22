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
    let dir = std::env::temp_dir().join(format!("portable-driver-{label}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    test(&dir);
    fs::remove_dir_all(dir).unwrap();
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

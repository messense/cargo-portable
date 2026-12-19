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

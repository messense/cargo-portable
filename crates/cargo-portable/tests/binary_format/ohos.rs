use super::*;
use cargo_portable::audit::Audit;
use cross_sysroot::{Libc, Target, clang};

#[test]
fn ohos_rust_and_c_use_the_platform_loader_and_static_unwinder() {
    let fixture = workspace_root().join("tests/fixtures/ohos");
    let dir = TempDir::new("ohos");
    for (arch, loader) in [
        ("aarch64", "aarch64"),
        ("armv7", "arm"),
        ("x86_64", "x86_64"),
        ("loongarch64", "loongarch64"),
    ] {
        let triple = format!("{arch}-unknown-linux-ohos");
        let target = Target::parse(&triple).unwrap();
        assert_eq!(target.libc, Libc::Ohos);
        assert_eq!(target.pack_part(), "ohos");
        assert!(Target::supported_triples().any(|t| t == triple));
        assert!(Target::parse(&format!("{triple}.26")).is_err());
        if !target_installed(&triple) {
            eprintln!("skipping {triple}: no installed std");
            continue;
        }
        let Ok(cc) = clang::find(&target) else {
            eprintln!("skipping {triple}: missing clang");
            continue;
        };
        if !cc
            .assembler_command(&target)
            .args(["-x", "c", "-c", "-", "-o"])
            .arg(dir.path().join("probe.o"))
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
        {
            eprintln!("skipping {triple}: unsupported clang backend");
            continue;
        }
        let run = |args: &[&str]| {
            let out = Command::new(cargo_portable_bin())
                .args(args)
                .current_dir(&fixture)
                .env("CARGO_TARGET_DIR", dir.path())
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        let c = dir.path().join(arch);
        run(&[
            "cc",
            "--target",
            &triple,
            "-DSTANDALONE",
            "native.c",
            "-pthread",
            "-o",
            c.to_str().unwrap(),
        ]);
        run(&["build", "--locked", "--target", &triple]);
        for path in [c, dir.path().join(&triple).join("debug/ohos-probe")] {
            let image = Audit::parse(&fs::read(path).unwrap()).unwrap();
            image.check(&target).unwrap();
            assert_eq!(
                image.interpreter,
                Some(format!("/lib/ld-musl-{loader}.so.1"))
            );
            assert_eq!(image.needed, ["libc.so"]);
        }
    }
}

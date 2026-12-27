use super::*;
use object::{BinaryFormat, Object};

#[test]
fn standalone_object_tools_use_cargo_rustc() {
    let dir = TempDir::new("object tool config");
    let root = dir.path();
    fs::create_dir(root.join(".cargo")).unwrap();
    fs::write(
        root.join(".cargo/config.toml"),
        "build.rustc='./selected-rustc'",
    )
    .unwrap();
    for tool in ["strip", "objcopy"] {
        let alias = wrappers::tool_link(root, &format!("x86_64-linux-gnu-{tool}"));
        for exe in [cargo_portable_bin(), &alias] {
            let mut cmd = Command::new(exe);
            cmd.current_dir(root)
                .env_remove("RUSTC")
                .env_remove("CARGO_BUILD_RUSTC");
            if exe == cargo_portable_bin() {
                cmd.arg(tool);
            }
            cmd.arg("--version");
            let out = cmd.output().unwrap();
            assert!(
                !out.status.success()
                    && String::from_utf8_lossy(&out.stderr).contains("selected-rustc"),
                "{out:?}"
            );
            let out = cmd.env("RUSTC", "rustc").output().unwrap();
            assert!(out.status.success(), "{out:?}");
        }
    }
}

#[test]
fn host_objcopy_and_strip_edit_objects_without_target_setup() {
    let dir = TempDir::new("host tools");
    let root = dir.path();
    let input = archive::object(BinaryFormat::Elf, "original");
    fs::write(root.join("source file.o"), &input).unwrap();
    let run = |exe: &Path, args: &[&str]| {
        Command::new(exe)
            .current_dir(root)
            .env_remove("LD_LIBRARY_PATH")
            .env_remove("DYLD_FALLBACK_LIBRARY_PATH")
            .env("CARGO", root.join("missing-cargo"))
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(
        cargo_portable_bin(),
        &[
            "portable",
            "objcopy",
            "--redefine-sym",
            "original=renamed",
            "source file.o",
            "copy.o",
        ],
    );
    assert!(out.status.success(), "{out:?}");
    let copy = fs::read(root.join("copy.o")).unwrap();
    assert!(
        object::File::parse(copy.as_slice())
            .unwrap()
            .symbol_by_name("renamed")
            .is_some()
    );
    let out = run(cargo_portable_bin(), &["strip", "copy.o"]);
    assert!(out.status.success(), "{out:?}");
    let stripped = fs::read(root.join("copy.o")).unwrap();
    assert!(
        object::File::parse(stripped.as_slice())
            .unwrap()
            .symbol_by_name("renamed")
            .is_none()
    );
    assert_eq!(fs::read(root.join("source file.o")).unwrap(), input);
    for tool in ["strip", "objcopy"] {
        let help = run(cargo_portable_bin(), &["help", tool]);
        assert!(help.status.success(), "{help:?}");
        for prefix in ["portable", "x86_64-linux-gnu.2.17"] {
            let link = wrappers::tool_link(root, &format!("{prefix}-{tool}"));
            let out = run(&link, &["--help"]);
            assert!(out.status.success(), "{out:?}");
            assert_eq!(out.stdout, help.stdout);
            assert!(!run(&link, &["missing.o"]).status.success());
        }
    }
}

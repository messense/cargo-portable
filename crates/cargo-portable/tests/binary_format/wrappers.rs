use super::*;

pub(super) fn tool_link(dir: &Path, name: &str) -> PathBuf {
    let link = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    #[cfg(unix)]
    std::os::unix::fs::symlink(cargo_portable_bin(), &link).unwrap();
    #[cfg(windows)]
    fs::copy(cargo_portable_bin(), &link).unwrap();
    link
}

#[test]
fn locked_pkg_config_is_relocatable_and_keeps_private_libs_out() {
    let tmp = TempDir::new("locked prefix");
    let root = tmp.path().join("native prefix");
    let pc = root.join("lib/pkgconfig");
    fs::create_dir_all(&pc).unwrap();
    fs::create_dir_all(root.join("include")).unwrap();
    let digest = "a".repeat(64);
    let receipt = root.join(".cargo-portable-v1");
    fs::write(&receipt, format!("native-v2/native prefix\n{digest}")).unwrap();
    fs::write(root.join("lib/libpublic.so"), []).unwrap();
    fs::write(
        pc.join("public.pc"),
        "Name: public\nVersion: 2.1\nRequires.private: helper >= 1\nLibs: -L${pcfiledir}/.. -lpublic\n",
    )
    .unwrap();
    fs::write(
        pc.join("helper.pc"),
        "Name: helper\nVersion: 1\nCflags: -I${pcfiledir}/../../include\nLibs: -lprivate\n",
    )
    .unwrap();
    fs::write(
        tmp.path().join("config"),
        format!(
            "target=aarch64-unknown-linux-gnu\nrust_sysroot=.\nrust_lld=lld\nnative_prefix={}\nnative_tree={digest}\n",
            root.display()
        ),
    )
    .unwrap();
    let tool = tool_link(tmp.path(), "pkg-config");
    let query = |arg: &str| {
        Command::new(&tool)
            .env("PATH", "")
            .args(["--libs", "--cflags", arg])
            .output()
            .unwrap()
    };
    let result = query("public >= 2");
    assert!(result.status.success(), "{result:?}");
    let flags = String::from_utf8(result.stdout).unwrap();
    assert!(
        flags.contains("native\\ prefix")
            && flags.contains("include")
            && flags.contains("-lpublic"),
        "{flags}"
    );
    assert!(!flags.contains("-lprivate"));
    assert!(!query("public >= 3").status.success());
    assert!(!query("--static").status.success());
    fs::write(
        pc.join("helper.pc"),
        "Name: helper\nVersion: 1\nCflags: -I${pcfiledir}/../../..\n",
    )
    .unwrap();
    assert!(!query("public").status.success());
    fs::remove_file(receipt).unwrap();
    let result = query("public");
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("missing native prefix receipt"),
        "{result:?}"
    );
}

#[test]
fn locked_msvc_drivers_check_competing_inputs_only_for_links() {
    let tmp = TempDir::new("locked MSVC");
    let root = tmp.path().join("prefix");
    fs::create_dir_all(root.join("lib")).unwrap();
    let digest = "a".repeat(64);
    fs::write(
        root.join(".cargo-portable-v1"),
        format!("native-v2/prefix\n{digest}"),
    )
    .unwrap();
    fs::write(root.join(".native-libraries"), r#"["libssl"]"#).unwrap();
    fs::write(root.join("lib/libssl.lib"), []).unwrap();
    fs::write(tmp.path().join("libssl.lib"), []).unwrap();
    fs::write(tmp.path().join("link.rsp"), "\"libssl.lib\"").unwrap();
    fs::write(
        tmp.path().join("config"),
        format!("target=x86_64-pc-windows-msvc\nrust_sysroot=.\nrust_lld=lld\nnative_prefix={}\nnative_tree={digest}\n", root.display()),
    ).unwrap();
    let clang_cl = tool_link(tmp.path(), "clang-cl");
    let lld_link = tool_link(tmp.path(), "lld-link");
    for (exe, name) in [
        (&clang_cl, "CL"),
        (&clang_cl, "_CL_"),
        (&lld_link, "LINK"),
        (&lld_link, "_LINK_"),
    ] {
        let out = Command::new(exe)
            .current_dir(&root)
            .env(name, "/libpath:..")
            .arg("probe.obj")
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(&format!("unset {name}")),
            "{out:?}"
        );
    }
    for exe in [&clang_cl, &lld_link] {
        let search = format!("unused;{}", tmp.path().display());
        for (cwd, lib) in [(tmp.path(), ""), (root.as_path(), search.as_str())] {
            let out = Command::new(exe)
                .current_dir(cwd)
                .env("LIB", lib)
                .arg(format!("@{}", tmp.path().join("link.rsp").display()))
                .output()
                .unwrap();
            assert!(!out.status.success());
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("libssl.lib conflicts with locked"),
                "{out:?}"
            );
        }
    }
    for args in [
        "/clang:-Xlinker /clang:/LIBPATH:.. libssl.lib",
        "-clang:-Wl,/LIBPATH:..,/DEFAULTLIB:libssl",
        "/clang:-llibssl /link /LIBPATH:..",
        "/clang:-l /clang:libssl /link /LIBPATH:..",
        "/clang:-llibssl.lib /link /LIBPATH:..",
    ] {
        fs::write(root.join("forward.rsp"), args).unwrap();
        let out = Command::new(&clang_cl)
            .current_dir(&root)
            .env_remove("LIB")
            .arg("@forward.rsp")
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("libssl.lib conflicts with locked"),
            "{out:?}"
        );
    }

    let target = cross_sysroot::Target::parse("x86_64-pc-windows-msvc").unwrap();
    if cross_sysroot::clang::find(&target).is_err() {
        return;
    }
    for dir in [
        "include",
        "crt/include",
        "crt/lib/x86_64",
        "sdk/include/ucrt",
        "sdk/include/um",
        "sdk/include/shared",
        "sdk/include/winrt",
    ] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(root.join("probe.c"), "int main(void) { return 0; }").unwrap();
    for flag in ["/Zs", "/clang:-fsyntax-only"] {
        let out = Command::new(&clang_cl)
            .current_dir(&root)
            .env("CARGO_PORTABLE_MSVC_SDK", &root)
            .env("CL", "/DPROBE")
            .env("LINK", "/libpath:..")
            .args(["/WX", flag, "probe.c"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{flag}: {out:?}");
    }
}

#[test]
fn archive_probes_report_only_supported_modes() {
    let tmp = TempDir::new("archive probes");
    fs::write(
        tmp.path().join("config"),
        "target=x86_64-unknown-linux-gnu\nrust_sysroot=.\nrust_lld=lld\n",
    )
    .unwrap();
    for tool in ["ar", "ranlib"] {
        let link = tool_link(tmp.path(), tool);
        for standalone in [false, true] {
            let probe = |flag: &str| {
                let mut cmd = if standalone {
                    let mut cmd = Command::new(cargo_portable_bin());
                    cmd.arg(tool);
                    cmd
                } else {
                    Command::new(&link)
                };
                let out = cmd.arg(flag).output().unwrap();
                assert!(out.status.success(), "{out:?}");
                String::from_utf8(out.stdout).unwrap()
            };
            assert!(probe("--version").contains(&format!("GNU {tool}")));
            let text = probe("--help");
            assert_eq!(probe("-h"), text);
            assert!(text.contains(tool) && !text.contains("thin") && !text.contains("[T]"));
        }
        if tool == "ar" {
            let out = Command::new(link)
                .current_dir(tmp.path())
                .args(["csr", "meson.a", "config"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            let members = cross_sysroot::ar::read(&tmp.path().join("meson.a")).unwrap();
            assert_eq!(members[0].0, "config");
        }
    }
}

#[test]
fn standalone_compiler_links_use_driver_target_rules() {
    let tmp = TempDir::new("compiler links");
    let root = tmp.path();
    fs::write(root.join("flags"), "-target aarch64-linux-gnu.2.28").unwrap();
    for (suffix, driver) in [
        ("cc", "cc"),
        ("c++", "c++"),
        ("clang", "cc"),
        ("clang++", "c++"),
    ] {
        let link = tool_link(root, &format!("portable-{suffix}"));
        let out = Command::new(&link).arg("--help").output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("--native-prefix"));
        // The diagnostic identifies the selected language without needing Clang.
        let out = Command::new(link)
            .args(["-target", "wasm32v1-none"])
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .contains(&format!("`{driver}` requires a native toolchain")),
            "{out:?}"
        );
    }
    for suffix in ["cc", "c++", "gcc", "g++", "clang", "clang++"] {
        let link = tool_link(root, &format!("aarch64-linux-gnu.2.17-{suffix}"));
        let out = Command::new(link)
            .current_dir(root)
            .arg("@flags")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && err.contains("conflicting deployment targets"),
            "{out:?}"
        );
        assert!(err.contains("2.17") && err.contains("2.28"), "{out:?}");
    }
}

#[test]
fn prefixed_compiler_on_path_respects_wrapper_config() {
    let tmp = TempDir::new("compiler-bin");
    let bin = tmp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let name = "aarch64-linux-gnu-cc";
    tool_link(&bin, name);
    let run = |path: &Path| {
        Command::new(name)
            .env("PATH", path)
            .arg("--target=x86_64-linux-gnu")
            .output()
            .unwrap()
    };
    let out = run(&bin);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("conflicting deployment targets"),
        "{out:?}"
    );
    fs::write(tmp.path().join("config"), "broken").unwrap();
    for suffix in ["ar", "ranlib", "nm", "clang", "clang++"] {
        let link = tool_link(&bin, &format!("aarch64-linux-gnu-{suffix}"));
        let out = Command::new(link).arg("--help").output().unwrap();
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("config has no target"),
            "{out:?}"
        );
    }
    let out = run(&bin);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("config has no target"),
        "{out:?}"
    );
    #[cfg(unix)]
    {
        let tools = tmp.path().join("tools");
        std::os::unix::fs::symlink("bin", &tools).unwrap();
        let out = run(&tools);
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("config has no target"),
            "{out:?}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn env_json_keeps_path_additions_in_search_order() {
    let targets = ["aarch64-apple-darwin", "x86_64-apple-darwin"];
    if !targets.into_iter().all(target_installed) {
        return;
    }
    let tmp = TempDir::new("env-json");
    let out = Command::new(cargo_portable_bin())
        .current_dir(tmp.path())
        .env("CARGO_TARGET_DIR", tmp.path().join("build dir's $tools"))
        .args([
            "env", "--json", "--cmake", "--target", targets[0], "--target", targets[1],
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let config: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let env = config["env"].as_object().unwrap();
    assert!(!env.contains_key("PATH"));
    let prepend = config["path_prepend"].as_array().unwrap();
    assert_eq!(prepend.len(), 2);
    for (target, dir) in targets.into_iter().zip(prepend) {
        let key = format!("CMAKE_TOOLCHAIN_FILE_{}", target.replace('-', "_"));
        let file = Path::new(env[&key].as_str().unwrap());
        assert!(file.is_file());
        assert_eq!(
            Path::new(dir.as_str().unwrap()),
            file.parent().unwrap().join("bin")
        );
    }
    let append = config["path_append"].as_array().unwrap();
    assert_eq!(append.len(), 1);
    assert!(
        Path::new(append[0].as_str().unwrap())
            .join("xcrun")
            .is_file()
    );
}

#[test]
fn broken_clang_override_fails_before_exporting_wrappers() {
    let tmp = TempDir::new("bad-clang");
    for command in ["env", "cc"] {
        let out = Command::new(cargo_portable_bin())
            .current_dir(tmp.path())
            .env("CLANG", tmp.path().join("missing-clang"))
            .env("CARGO_PORTABLE_CACHE_DIR", tmp.path())
            .args([command, "--target=x86_64-unknown-linux-gnu.2.17"])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            error.contains("CLANG=") && error.contains("missing-clang"),
            "{error}"
        );
    }
}

#[cfg(unix)]
#[test]
fn project_wrappers_track_clang_upgrades_within_a_pack() {
    use std::os::unix::fs::PermissionsExt;
    let triple = "x86_64-unknown-linux-gnu";
    if !target_installed(triple) {
        return;
    }
    let tmp = TempDir::new("clang-upgrade");
    let clang = tmp.path().join("clang");
    let wrapper = |major: u8| {
        fs::write(
            &clang,
            format!("#!/bin/sh\necho 'clang version {major}.0.0'\n"),
        )
        .unwrap();
        fs::set_permissions(&clang, fs::Permissions::from_mode(0o755)).unwrap();
        let out = Command::new(cargo_portable_bin())
            .args(["env", "--shell", "sh", "--target", triple])
            .current_dir(tmp.path())
            .env("CLANG", "./clang")
            .env("CARGO_TARGET_DIR", tmp.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        PathBuf::from(unquote_sh_value(
            stdout
                .lines()
                .find_map(|l| l.strip_prefix("export CXX_x86_64_unknown_linux_gnu="))
                .unwrap(),
        ))
    };
    let old = wrapper(20);
    assert_eq!(old, wrapper(20));
    fs::create_dir(tmp.path().join("parts")).unwrap();
    fs::write(tmp.path().join("parts/linux"), []).unwrap();
    let out = Command::new(old.with_file_name("cc"))
        .current_dir(old.parent().unwrap())
        .env("CLANG", "./clang")
        .env("CARGO_PORTABLE_DATA", tmp.path())
        .arg("--version")
        .output()
        .unwrap();
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("clang version 20"),
        "{out:?}"
    );
    assert_ne!(old, wrapper(21));
    assert!(
        fs::read_to_string(old.with_file_name("config"))
            .unwrap()
            .contains("clang version 20.0.0")
    );
}

/// `env` outside a project keeps wrappers in the cache directory. A second
/// run with another `SDKROOT` must get its own wrappers and leave the first
/// shell's config alone.
#[test]
fn cached_env_wrappers_are_isolated_by_sdkroot() {
    let triple = "aarch64-apple-darwin";
    if !target_installed(triple) {
        eprintln!("skipping {triple}: rustup target `{triple}` is not installed");
        return;
    }
    let tmp = TempDir::new("sdkroot-cache");
    let cwd = tmp.path().join("shell");
    fs::create_dir_all(&cwd).unwrap();
    let env_linker = |sdkroot: Option<&Path>| {
        let mut cmd = Command::new(cargo_portable_bin());
        cmd.args(["portable", "env", "--shell", "sh", "--target", triple])
            .current_dir(&cwd)
            .env("CARGO_PORTABLE_CACHE_DIR", tmp.path().join("cache"))
            .env_remove("CARGO_TARGET_DIR");
        match sdkroot {
            Some(sdk) => cmd.env("SDKROOT", sdk),
            None => cmd.env_remove("SDKROOT"),
        };
        let out = cmd.output().expect("spawn cargo-portable env");
        assert!(
            out.status.success(),
            "cargo-portable env --target {triple} failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).expect("env UTF-8");
        let linker = stdout
            .lines()
            .find_map(|line| line.strip_prefix("export CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER="))
            .map(unquote_sh_value)
            .unwrap_or_else(|| panic!("linker missing from env output:\n{stdout}"));
        PathBuf::from(linker)
    };
    let config = |linker: &Path| fs::read_to_string(linker.with_file_name("config")).unwrap();

    let (sdk_a, sdk_b) = (tmp.path().join("sdk-A"), tmp.path().join("sdk-B"));
    let a = env_linker(Some(&sdk_a));
    let b = env_linker(Some(&sdk_b));
    let unset = env_linker(None);
    assert_ne!(a, b);
    assert_ne!(a, unset);
    assert_ne!(b, unset);
    let sdk_line = |sdk: &Path| format!("sdkroot={}\n", sdk.display());
    assert!(config(&a).contains(&sdk_line(&sdk_a)), "{}", config(&a));
    assert!(config(&b).contains(&sdk_line(&sdk_b)), "{}", config(&b));
    assert!(!config(&unset).contains("sdkroot="), "{}", config(&unset));
    assert_eq!(env_linker(Some(&sdk_a)), a);
    assert!(
        fs::read_dir(&cwd).unwrap().next().is_none(),
        "env wrote to the current directory"
    );
}

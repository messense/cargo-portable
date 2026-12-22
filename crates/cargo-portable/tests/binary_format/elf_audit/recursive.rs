use super::*;

fn recursive_versions(root: &Path, input: &Path, ok: bool) -> serde_json::Value {
    let out = Command::new(cargo_portable_bin())
        .current_dir(root.parent().unwrap())
        .args([
            "audit",
            "--recursive",
            "--json",
            "--target",
            "x86_64-unknown-linux-gnu.2.17",
            "--sysroot",
        ])
        .arg(root)
        .arg(input)
        .output()
        .unwrap();
    let mut reports: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.success(), ok, "{reports:?}");
    assert_eq!(reports[0]["ok"], ok);
    reports.remove(0)
}

#[test]
fn audit_recursive_input_soname_cycle() {
    use serde_json::json;
    let dir = TempDir::new("audit-input-cycle");
    let host = dir.path();
    let Some(build) = elf_builder(host) else {
        return;
    };
    let root = host.join("root");
    fs::create_dir_all(root.join("lib")).unwrap();
    build("x86_64", "standalone", "void _start(void) {}", &["-static"]);
    let standalone = recursive_versions(&root, Path::new("standalone"), true);
    assert_eq!(standalone["dependencies"], json!([]));
    let provider = |output: &str, version: &str, deps: &[&str]| {
        fs::write(
            host.join("versions"),
            format!("{version} {{ global: foo; }};"),
        )
        .unwrap();
        let mut args = vec!["-shared", "-soname", "a.so", "--version-script=versions"];
        args.extend_from_slice(deps);
        build("x86_64", output, "int foo;", &args);
    };
    provider("root/lib/a.so", "V2", &[]);
    build(
        "x86_64",
        "root/lib/b.so",
        "extern int foo; int get(void) { return foo; }",
        &["-shared", "-soname", "b.so", "root/lib/a.so"],
    );
    // b.so binds back to the input by SONAME, not to the link-time a.so.
    provider("root/lib/old.so", "V1", &["root/lib/b.so"]);
    let staged = recursive_versions(&root, Path::new("root/lib/old.so"), false);
    let failure = &staged["dependencies"][1];
    assert_eq!(failure["chain"], json!(["root/lib/old.so", "b.so", "a.so"]));
    assert_eq!(failure["path"], "/lib/old.so");
    assert_eq!(failure["errors"][0], "/lib/old.so: version `V2` not found");

    provider("a.so", "V2", &["root/lib/b.so"]);
    for input in [PathBuf::from("a.so"), host.join("a.so")] {
        let report = recursive_versions(&root, &input, true);
        let deps = report["dependencies"].as_array().unwrap();
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0]["chain"], json!([input, "b.so"]));
        assert_eq!(deps[0]["path"], "/lib/b.so");
    }
}

#[test]
fn audit_recursive_first_loaded_soname() {
    use serde_json::json;
    let dir = TempDir::new("audit-soname");
    let root = dir.path();
    let Some(build) = elf_builder(root) else {
        return;
    };
    fs::create_dir(root.join("lib")).unwrap();
    fs::create_dir(root.join("vendor")).unwrap();
    let app = root.join("app.so");
    let vendor = root.join("vendor/first.so");
    let system = root.join("lib/libcodec.so.1");
    // Link against an absolute name, then replace it with a DSO advertising
    // the SONAME that the bridge requests later.
    build(
        "x86_64",
        "vendor/first.so",
        "int first;",
        &["-shared", "-soname", "/vendor/first.so"],
    );
    let codec = |version: &str| {
        fs::write(
            root.join("versions"),
            format!("{version} {{ global: codec; }};"),
        )
        .unwrap();
        build(
            "x86_64",
            "lib/libcodec.so.1",
            "int codec;",
            &[
                "-shared",
                "-soname",
                "libcodec.so.1",
                "--version-script=versions",
            ],
        );
    };
    codec("CODEC_2");
    let good = fs::read(&system).unwrap();
    build(
        "x86_64",
        "lib/bridge.so",
        "extern int codec; int f(void) { return codec; }",
        &["-shared", "-soname", "bridge.so", "lib/libcodec.so.1"],
    );
    build(
        "x86_64",
        "app.so",
        "int app;",
        &["-shared", "vendor/first.so", "lib/bridge.so"],
    );
    codec("CODEC_1");
    let old = fs::read(&system).unwrap();
    fs::write(&vendor, &old).unwrap();
    fs::write(&system, &good).unwrap();
    let failed = recursive_versions(root, &app, false);
    let failure = &failed["dependencies"][2];
    assert_eq!(failure["chain"], json!([app, "bridge.so", "libcodec.so.1"]));
    assert_eq!(failure["path"], "/vendor/first.so");
    assert!(failure["errors"][0].as_str().unwrap().contains("CODEC_2"));

    fs::write(&vendor, &good).unwrap();
    fs::write(&system, &old).unwrap();
    assert_eq!(
        recursive_versions(root, &app, true)["dependencies"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    // The unused candidate's children must not enter the active graph.
    build("x86_64", "unused.so", "int unused;", &["-shared"]);
    build(
        "x86_64",
        "lib/libcodec.so.1",
        "int codec;",
        &["-shared", "-soname", "libcodec.so.1", "unused.so"],
    );
    fs::remove_file(root.join("unused.so")).unwrap();
    recursive_versions(root, &app, true);
    fs::remove_file(system).unwrap();
    recursive_versions(root, &app, true);

    // Both the unused codec and the live plugin request extra.so. Only the
    // plugin's RUNPATH may choose it, in either direction.
    for dir in ["unused", "active"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    build(
        "x86_64",
        "unused/extra.so",
        "int extra;",
        &["-shared", "-soname", "extra.so"],
    );
    for (name, dir) in [("libcodec.so.1", "/unused"), ("plugin.so", "/active")] {
        build(
            "x86_64",
            &format!("lib/{name}"),
            "int unused;",
            &["-shared", "-soname", name, "-rpath", dir, "unused/extra.so"],
        );
    }
    build(
        "x86_64",
        "lib/bridge.so",
        "int bridge;",
        &[
            "-shared",
            "-soname",
            "bridge.so",
            "lib/libcodec.so.1",
            "lib/plugin.so",
        ],
    );
    let failed = recursive_versions(root, &app, false);
    assert_eq!(
        failed["dependencies"][3]["chain"],
        json!([app, "bridge.so", "plugin.so", "extra.so"])
    );
    fs::rename(root.join("unused/extra.so"), root.join("active/extra.so")).unwrap();
    assert_eq!(
        recursive_versions(root, &app, true)["dependencies"][3]["path"],
        "/active/extra.so"
    );
}

#[test]
fn audit_recursive_origin_is_per_consumer() {
    use serde_json::json;
    let dir = TempDir::new("audit-origin");
    let root = dir.path();
    let Some(build) = elf_builder(root) else {
        return;
    };
    let app = root.join("app.so");
    for dir in ["a", "b"] {
        fs::create_dir(root.join(dir)).unwrap();
        build(
            "x86_64",
            &format!("{dir}/codec.so"),
            "int codec;",
            &["-shared", "-soname", "$ORIGIN/codec.so"],
        );
        build(
            "x86_64",
            &format!("{dir}/plugin.so"),
            "int plugin;",
            &[
                "-shared",
                "-soname",
                &format!("/{dir}/plugin.so"),
                &format!("{dir}/codec.so"),
            ],
        );
    }
    build(
        "x86_64",
        "app.so",
        "int app;",
        &["-shared", "a/plugin.so", "b/plugin.so"],
    );
    let report = recursive_versions(root, &app, true);
    assert_eq!(report["dependencies"][2]["path"], "/a/codec.so");
    assert_eq!(report["dependencies"][3]["path"], "/b/codec.so");
    fs::remove_file(root.join("b/codec.so")).unwrap();
    let failed = recursive_versions(root, &app, false);
    assert_eq!(
        failed["dependencies"][3]["chain"],
        json!([app, "/b/plugin.so", "$ORIGIN/codec.so"])
    );
}

#[test]
fn audit_recursive_literal_dollar() {
    let dir = TempDir::new("audit-dollar");
    let root = dir.path();
    let Some(build) = elf_builder(root) else {
        return;
    };
    fs::create_dir(root.join("build$")).unwrap();
    build(
        "x86_64",
        "build$/one.so",
        "int one;",
        &["-shared", "-soname", "one.so"],
    );
    build(
        "x86_64",
        "build$/two.so",
        "int two;",
        &["-shared", "-soname", "/build$/two.so"],
    );
    build(
        "x86_64",
        "app.so",
        "int app;",
        &[
            "-shared",
            "-rpath",
            "/build$",
            "build$/one.so",
            "build$/two.so",
        ],
    );
    let report = recursive_versions(root, &root.join("app.so"), true);
    assert_eq!(report["dependencies"][0]["path"], "/build$/one.so");
    assert_eq!(report["dependencies"][1]["path"], "/build$/two.so");
}

#[test]
fn audit_recursive_provider_versions() {
    use serde_json::json;

    let dir = TempDir::new("audit-providers");
    let root = dir.path();
    let Some(build) = elf_builder(root) else {
        return;
    };
    fs::create_dir(root.join("lib")).unwrap();
    fs::create_dir(root.join("vendor")).unwrap();
    let provider = root.join("lib/libcodec.so.1");
    let bridge = root.join("lib/bridge.so");
    let app = root.join("app.so");
    let codec = |versions: &str| {
        fs::write(root.join("versions"), versions).unwrap();
        build(
            "x86_64",
            "lib/libcodec.so.1",
            "int old, recent;",
            &[
                "-shared",
                "-soname",
                "libcodec.so.1",
                "--version-script=versions",
            ],
        );
    };
    codec("CODEC_1 { global: old; }; CODEC_2 { global: recent; };");
    build(
        "x86_64",
        "lib/bridge.so",
        "extern __attribute__((weak)) int recent; int f(void) { return &recent ? recent : 0; }",
        &[
            "-shared",
            "-soname",
            "bridge.so",
            "-rpath",
            "/lib:/lib/libcodec.so.1",
            "lib/libcodec.so.1",
        ],
    );
    // The first edge only needs CODEC_1. The second consumer needs CODEC_2.
    build(
        "x86_64",
        "app.so",
        "extern int old; int g(void) { return old; }",
        &[
            "-shared",
            "-rpath",
            "/vendor:/lib",
            "lib/libcodec.so.1",
            "lib/bridge.so",
        ],
    );
    let run = |input: &Path, ok: bool| recursive_versions(root, input, ok);
    let fails_with = |input: &Path, message: &str| {
        let report = run(input, false);
        let error = report["errors"][0].as_str().unwrap();
        assert!(error.contains(message), "expected {message:?} in {error:?}");
        report
    };
    let mut bytes = fs::read(&bridge).unwrap();
    let flags = version_flags_offset(&goblin::elf::Elf::parse(&bytes).unwrap(), "CODEC_2");
    bytes[flags] = 0;
    fs::write(&bridge, &bytes).unwrap();
    let good = fs::read(&provider).unwrap();
    assert_eq!(run(&app, true)["dependencies"].as_array().unwrap().len(), 2);

    // The loader compares the hash as well as the version string.
    let mut bad_hash = bytes.clone();
    bad_hash[flags - std::mem::offset_of!(elf::Vernaux<LittleEndian>, vna_flags)] ^= 1;
    fs::write(&bridge, bad_hash).unwrap();
    fails_with(&bridge, "CODEC_2");
    fs::write(&bridge, &bytes).unwrap();

    let shadow = root.join("vendor/libcodec.so.1");
    for broken in [b"broken".as_slice(), &good[..45]] {
        fs::write(&shadow, broken).unwrap();
        let report = fails_with(&app, "truncated ELF");
        assert_eq!(report["dependencies"][0]["path"], "/vendor/libcodec.so.1");
    }
    for (offset, value) in [
        (5, 2),
        (6, 2),
        (7, elf::ELFOSABI_FREEBSD),
        (8, 9),
        (16, elf::ET_EXEC as u8),
    ] {
        let mut invalid = good.clone();
        invalid[offset] = value;
        fs::write(&shadow, invalid).unwrap();
        assert_eq!(
            run(&app, false)["dependencies"][0]["path"],
            "/vendor/libcodec.so.1"
        );
    }
    let mut wrong_arch = good.clone();
    wrong_arch[18..20].copy_from_slice(&elf::EM_AARCH64.to_le_bytes());
    fs::write(&shadow, &wrong_arch).unwrap();
    run(&app, true);
    #[cfg(unix)]
    {
        fs::remove_file(&provider).unwrap();
        std::os::unix::fs::symlink("libcodec.so.1", &provider).unwrap();
        let report = fails_with(
            &app,
            "too many levels of symbolic links: /lib/libcodec.so.1",
        );
        assert_eq!(report["dependencies"][0]["path"], "/lib/libcodec.so.1");
        fs::remove_file(&provider).unwrap();
        fs::write(&provider, &good).unwrap();
    }
    // glibc checks the machine before it needs anything beyond the header.
    let shoff = goblin::elf::Elf::parse(&good).unwrap().header.e_shoff as usize;
    fs::write(&shadow, &wrong_arch[..shoff]).unwrap();
    run(&app, true);
    fs::write(&shadow, &wrong_arch[..45]).unwrap();
    run(&app, false);
    fs::remove_file(shadow).unwrap();

    codec("CODEC_1 { global: old; }; CODEC_3 { global: recent; };");
    let report = fails_with(
        &app,
        "bridge.so -> libcodec.so.1: /lib/libcodec.so.1: version `CODEC_2` not found",
    );
    let failure = &report["dependencies"][2];
    assert_eq!(failure["chain"], json!([app, "bridge.so", "libcodec.so.1"]));
    assert_eq!(failure["path"], "/lib/libcodec.so.1");
    run(&bridge, false);

    // Keep the foreign candidate's architecture diagnostic, but do not
    // validate its imports against libraries loaded by the application.
    let mut foreign = bytes.clone();
    foreign[18..20].copy_from_slice(&elf::EM_AARCH64.to_le_bytes());
    fs::write(&bridge, foreign).unwrap();
    let rejected = fails_with(&app, "aarch64");
    assert_eq!(rejected["errors"].as_array().unwrap().len(), 1);
    fs::write(&bridge, &bytes).unwrap();

    let bad = fs::read(&provider).unwrap();
    // Keep all mapped bytes intact but end the advertised file range just
    // before DT_VERDEF. The loader continues until DT_NULL.
    let parsed = goblin::elf::Elf::parse(&bad).unwrap();
    let ph = parsed
        .program_headers
        .iter()
        .position(|p| p.p_type == elf::PT_DYNAMIC)
        .unwrap();
    let start = parsed.header.e_phoff as usize + ph * parsed.header.e_phentsize as usize;
    let size = start + std::mem::offset_of!(elf::ProgramHeader64<LittleEndian>, p_filesz);
    let count = parsed
        .dynamic
        .unwrap()
        .dyns
        .iter()
        .position(|d| d.d_tag == goblin::elf::dynamic::DT_VERDEF)
        .unwrap();
    let mut short = bad.clone();
    short[size..size + 8].copy_from_slice(&(count as u64 * 16).to_le_bytes());

    // Hide the definitions only in the detached copy that Goblin reads.
    let mut detached = detach_dynamic(&bad);
    for entry in detached[bad.len()..].as_chunks_mut::<16>().0 {
        let tag = u64::from_le_bytes(entry[..8].try_into().unwrap());
        if matches!(
            tag,
            goblin::elf::dynamic::DT_VERDEF | goblin::elf::dynamic::DT_VERDEFNUM
        ) {
            entry[..8].copy_from_slice(&goblin::elf::dynamic::DT_BIND_NOW.to_le_bytes());
        }
    }
    for invalid in [short, detached] {
        fs::write(&provider, invalid).unwrap();
        fails_with(&bridge, "PT_DYNAMIC");
    }
    fs::write(&provider, &bad).unwrap();
    fs::write(&bridge, detach_dynamic(&bytes)).unwrap();
    fails_with(&bridge, "PT_DYNAMIC");

    // vn_file may name the loaded filename rather than the DT_NEEDED string.
    let elf = goblin::elf::Elf::parse(&bytes).unwrap();
    let section = |kind| {
        elf.section_headers
            .iter()
            .find(|s| s.sh_type == kind)
            .unwrap()
    };
    let needs = section(elf::SHT_GNU_VERNEED);
    let strings = &elf.section_headers[needs.sh_link as usize];
    let path = b"/lib/libcodec.so.1\0";
    let index = bytes[strings.file_range().unwrap()]
        .windows(path.len())
        .position(|s| s == path)
        .unwrap();
    let file = needs.sh_offset as usize + std::mem::offset_of!(elf::Verneed<LittleEndian>, vn_file);
    let mut alias = bytes.clone();
    alias[file..file + 4].copy_from_slice(&(index as u32).to_le_bytes());
    fs::write(&bridge, &alias).unwrap();
    assert_eq!(run(&app, false)["errors"], report["errors"]);
    let direct = run(&bridge, false);
    let deps = direct["dependencies"].as_array().unwrap();
    assert_eq!(deps.len(), 1);
    assert_eq!(deps[0]["chain"], json!([bridge, "libcodec.so.1"]));
    assert_eq!(deps[0]["path"], "/lib/libcodec.so.1");
    assert_eq!(deps[0]["ok"], false);
    assert!(deps[0]["errors"][0].as_str().unwrap().contains("CODEC_2"));

    // The app loads the absolute path first, but the bridge's DT_NEEDED
    // still names the SONAME. Its failure must retain that spelling.
    build(
        "x86_64",
        "absolute.so",
        "int codec;",
        &["-shared", "-soname", "/lib/libcodec.so.1"],
    );
    build(
        "x86_64",
        "other.so",
        "int app;",
        &["-shared", "absolute.so", "lib/bridge.so"],
    );
    let other = root.join("other.so");
    let transitive = run(&other, false);
    let deps = transitive["dependencies"].as_array().unwrap();
    assert_eq!(deps.len(), 3);
    assert_eq!(deps[0]["chain"], json!([other, "/lib/libcodec.so.1"]));
    assert_eq!(deps[0]["ok"], true);
    assert_eq!(
        deps[2]["chain"],
        json!([other, "bridge.so", "libcodec.so.1"])
    );
    assert_eq!(deps[2]["path"], "/lib/libcodec.so.1");
    assert_eq!(deps[2]["ok"], false);

    fs::write(&provider, &good).unwrap();
    run(&app, true);
    alias[file..file + 4].copy_from_slice(&((index + 1) as u32).to_le_bytes());
    fs::write(&bridge, alias).unwrap();
    fails_with(&app, "lib/libcodec.so.1");

    // Strip ELF64 section headers from both sides of the failing edge.
    let sectionless = |mut data: Vec<u8>| {
        data[40..48].fill(0); // e_shoff
        data[58..64].fill(0); // e_shentsize, e_shnum, e_shstrndx
        data
    };
    let mut no_dynamic = sectionless(bad.clone());
    no_dynamic[start..start + 4].copy_from_slice(&elf::PT_NULL.to_le_bytes());
    fs::write(&provider, no_dynamic).unwrap();
    fails_with(&app, "/lib/libcodec.so.1: invalid or truncated ELF library");
    fs::write(&provider, sectionless(bad)).unwrap();
    fs::write(&bridge, sectionless(bytes.clone())).unwrap();
    fails_with(&app, "CODEC_2");
    bytes[flags] = elf::VER_FLG_WEAK as u8;
    fs::write(&bridge, sectionless(bytes)).unwrap();
    run(&app, true);
    build(
        "x86_64",
        "lib/libcodec.so.1",
        "int old, recent;",
        &["-shared", "-soname", "libcodec.so.1"],
    );
    run(&app, true);
}

#[cfg(unix)]
#[test]
fn audit_recursive_elf() {
    use serde_json::{Value, json};
    use std::os::unix::fs::symlink;

    let pin = "aarch64-unknown-linux-gnu.2.17";
    let newer = "aarch64-unknown-linux-gnu.2.34";
    let dir = TempDir::new("audit-recursive");
    let host = dir.path();
    let Some(build_for) = elf_builder(host) else {
        return;
    };
    let root = host.join("root");
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join("private")).unwrap();
    let build = |output: &str, src: &str, args: &[&str]| build_for("aarch64", output, src, args);
    fs::write(
        host.join("versions"),
        "GLIBC_2.17 { global: old*; }; GLIBC_2.34 { global: recent*; };",
    )
    .unwrap();
    let leaf = "int recent(void) { return 1; }";
    build(
        "root/private/libleaf.so",
        leaf,
        &[
            "-shared",
            "-soname",
            "libleaf.so",
            "--version-script=versions",
        ],
    );
    build(
        "root/private/libbridge.so",
        "extern int recent(void); int old(void) { return recent(); }",
        &[
            "-shared",
            "-soname",
            "libbridge.so",
            "--version-script=versions",
            "root/private/libleaf.so",
        ],
    );
    // Close a cycle, and put compatible decoys on the host search path.
    build(
        "root/private/libleaf.so",
        leaf,
        &[
            "-shared",
            "-soname",
            "libleaf.so",
            "--version-script=versions",
            "root/private/libbridge.so",
        ],
    );
    build("libbridge.so", "int old(void) { return 0; }", &["-shared"]);
    fs::copy(host.join("libbridge.so"), host.join("libleaf.so")).unwrap();
    let app = root.join("bin/app");
    let interp = "--dynamic-linker=/lib/ld-linux-aarch64.so.1";
    let link = |tags: &str| {
        build(
            "root/bin/app",
            "extern int old(void); int _start(void) { return old(); }",
            &[
                interp,
                tags,
                "-rpath",
                "${ORIGIN}/../private",
                "root/private/libbridge.so",
            ],
        )
    };
    let run = |target: &str, json: bool| {
        let mut cmd = Command::new(cargo_portable_bin());
        cmd.env("LD_LIBRARY_PATH", host)
            .current_dir(host)
            .args([
                "portable",
                "audit",
                "--recursive",
                "--target",
                target,
                "--sysroot",
            ])
            .arg(&root);
        if json {
            cmd.arg("--json");
        }
        cmd.arg(&app).output().unwrap()
    };
    let entry = "int _start(void) { return 0; }";
    for flags in [vec![], vec!["-pie"]] {
        build("root/bin/app", entry, &flags);
        assert!(audit(pin, &app).0, "static {flags:?}");
        assert!(run(pin, false).status.success(), "static {flags:?}");
        let mut dynamic = flags;
        dynamic.push("libbridge.so");
        build(
            "root/bin/app",
            "extern int old(void); int _start(void) { return old(); }",
            &dynamic,
        );
        let (ok, _, stderr) = audit(pin, &app);
        assert!(!ok && stderr.contains("interpreter is missing"), "{stderr}");
    }
    build("root/bin/app", entry, &["-shared"]);
    assert!(run(pin, false).status.success());

    // A DT_NEEDED match in RUNPATH must not stand in for the exact PT_INTERP path.
    let name = "ld-linux-aarch64.so.1";
    build(
        "root/private/ld-linux-aarch64.so.1",
        leaf,
        &["-shared", "-soname", name],
    );
    build(
        "root/bin/app",
        entry,
        &[
            interp,
            "-rpath",
            "$ORIGIN/../private",
            "root/private/ld-linux-aarch64.so.1",
        ],
    );
    let out = run(pin, true);
    assert!(!out.status.success());
    let reports: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reports[0]["dependencies"][0]["ok"], true);
    assert!(
        reports[0]["errors"][0]
            .as_str()
            .unwrap()
            .contains("/lib/ld-linux-aarch64.so.1")
    );

    fs::create_dir_all(root.join("usr/loaders")).unwrap();
    symlink("/usr/loaders", root.join("lib")).unwrap();
    let loader = root.join("usr/loaders").join(name);
    for dest in [
        host.join("libbridge.so"),
        "../../../libbridge.so".into(),
        name.into(),
    ] {
        symlink(dest, &loader).unwrap();
        let out = run(pin, false);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("/lib/ld-linux-aarch64.so.1"));
        fs::remove_file(&loader).unwrap();
    }
    symlink("../../private/loader", &loader).unwrap();
    let real = root.join("private/loader");
    assert!(!run(pin, false).status.success());
    fs::write(&real, "not ELF").unwrap();
    assert!(!run(pin, false).status.success());
    for (arch, expected) in [("x86_64", "x86_64"), ("i686", "ELF32")] {
        build_for(arch, "root/private/loader", entry, &["-shared"]);
        if arch == "i686" {
            // Isolate the class mismatch from the machine check.
            let mut bytes = fs::read(&real).unwrap();
            bytes[18..20].copy_from_slice(&elf::EM_AARCH64.to_le_bytes());
            fs::write(&real, bytes).unwrap();
        }
        let out = run(pin, false);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains(expected));
    }
    build("root/private/loader", entry, &["-shared"]);
    assert!(run(pin, false).status.success());

    let custom = root.join("private/custom");
    symlink("loader", &custom).unwrap();
    build("root/bin/app", entry, &["--dynamic-linker=/private/custom"]);
    let out = run(pin, true);
    let reports: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(!out.status.success());
    assert_eq!(reports[0]["errors"].as_array().unwrap().len(), 1);
    assert!(
        reports[0]["errors"][0]
            .as_str()
            .unwrap()
            .contains("expected /lib/")
    );
    fs::remove_file(custom).unwrap();
    let out = run(pin, false);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("expected /lib/")
            && stderr.contains("/private/custom: not found in sysroot")
    );

    link("--disable-new-dtags");
    assert!(audit(pin, &app).0);
    let out = run(pin, true);
    assert!(!out.status.success());
    let reports: Value = serde_json::from_slice(&out.stdout).unwrap();
    let report = &reports[0];
    assert_eq!(report["min_glibc"], "2.17");
    assert_eq!(report["ok"], false);
    let deps = report["dependencies"].as_array().unwrap();
    assert_eq!(deps.len(), 2);
    assert_eq!(deps[0]["min_glibc"], "2.34");
    assert_eq!(deps[0]["ok"], false);
    assert_eq!(deps[1]["needed"], json!(["libbridge.so"]));
    assert!(String::from_utf8_lossy(&run(pin, false).stderr).contains("recent@GLIBC_2.34"));
    assert!(run(newer, false).status.success());

    // RUNPATH finds the bridge but cannot find its child. The audit ignores
    // both host search paths and the staged loader configuration.
    fs::create_dir_all(root.join("etc")).unwrap();
    fs::write(root.join("etc/ld.so.conf"), "/private\n").unwrap();
    link("--enable-new-dtags");
    let out = run(newer, true);
    assert!(!out.status.success());
    let reports: Value = serde_json::from_slice(&out.stdout).unwrap();
    let missing = &reports[0]["dependencies"][1];
    assert_eq!(
        missing,
        &json!({"chain":[app, "libbridge.so", "libleaf.so"],
        "path":null, "ok":false, "errors":["not found in sysroot"]})
    );
    assert_eq!(
        reports[0]["errors"],
        json!([format!(
            "{} -> libbridge.so -> libleaf.so: not found in sysroot",
            app.display()
        )])
    );
    assert!(
        String::from_utf8_lossy(&run(newer, false).stderr)
            .contains("app -> libbridge.so -> libleaf.so: not found")
    );

    let lib = root.join("usr/lib/aarch64-linux-gnu");
    fs::create_dir_all(&lib).unwrap();
    let alias = lib.join("libleaf.so");
    for escape in [
        host.join("libleaf.so"),
        PathBuf::from("../../../../libleaf.so"),
    ] {
        symlink(escape, &alias).unwrap();
        assert!(!run(newer, false).status.success());
        fs::remove_file(&alias).unwrap();
    }
    symlink("/private/libleaf.so", &alias).unwrap();
    let out = run(newer, true);
    assert!(out.status.success());
    let reports: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        reports[0]["dependencies"][1]["path"],
        "/usr/lib/aarch64-linux-gnu/libleaf.so"
    );
    let mut bytes = fs::read(root.join("private/libleaf.so")).unwrap();
    bytes[18..20].copy_from_slice(&elf::EM_X86_64.to_le_bytes());
    fs::write(root.join("private/libleaf.so"), bytes).unwrap();
    let out = run(newer, false);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("libbridge.so -> libleaf.so: the file is x86_64")
    );

    // An absolute DT_NEEDED must not bypass the root even if that exact
    // file exists on the host. Only its staged counterpart can satisfy it.
    let absolute = host.join("libbridge.so");
    build(
        "root/bin/app",
        "extern int old(void); int _start(void) { return old(); }",
        &[interp, absolute.to_str().unwrap()],
    );
    let out = run(pin, true);
    assert!(!out.status.success());
    let reports: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reports[0]["needed"], json!([absolute]));
    let staged = root.join(absolute.strip_prefix("/").unwrap());
    fs::create_dir_all(staged.parent().unwrap()).unwrap();
    fs::copy(absolute, staged).unwrap();
    assert!(run(pin, false).status.success());
}

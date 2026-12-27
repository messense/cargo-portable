use super::*;

#[test]
fn requested_reads_codegen_options_like_rustc() {
    for args in [
        &["-Cprofile-generate"][..],
        &["-C", "profile-generate=/tmp/pgo"],
        &["--codegen=profile_generate"],
        &["--codegen", "instrument-coverage"],
        &["-Cinstrument-coverage=no", "-Cinstrument-coverage=yes"],
        &["-Cinstrument-coverage=off", "-Cprofile-generate"],
    ] {
        assert!(requested(args.iter().copied()), "{args:?}");
    }
    for args in [
        &[][..],
        &["-Cprofile-use=/tmp/merged.profdata"],
        &["-Cinstrument-coverage", "-Cinstrument-coverage=n"],
        &["-C", "opt-level=3", "--cfg", "profile_generate"],
        &["-Zinstrument-coverage"],
    ] {
        assert!(!requested(args.iter().copied()), "{args:?}");
    }
}

#[test]
fn prepare_requires_a_build_only_for_missing_runtimes_on_ported_targets() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("sysroot");
    // Any attempt to build the runtime fails.
    let tc = Toolchain {
        rustc: root.join("missing-rustc"),
        sysroot: root.clone(),
        target_root: None,
        host: "x86_64-unknown-linux-gnu".into(),
        release: "1.100.1".into(),
        commit_date: None,
    };
    let target = Target::parse("armv7-unknown-linux-musleabihf").unwrap();
    let lib = tc.target_libdir(&target.triple);
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("libprofiler_builtins-0123456789abcdef.rlib"), b"").unwrap();
    assert_eq!(prepare(&tc, &root, &target).unwrap(), None);
    // Without a port, rustc reports the missing crate itself.
    let openbsd = Target::parse("x86_64-unknown-openbsd").unwrap();
    assert_eq!(prepare(&tc, &root, &openbsd).unwrap(), None);
    // On PowerPC only the replacement for an installed runtime is optional.
    let ppc = Target::parse("powerpc-unknown-linux-gnu").unwrap();
    let lib = tc.target_libdir(&ppc.triple);
    fs::create_dir_all(&lib).unwrap();
    assert!(prepare(&tc, &root, &ppc).is_err());
    fs::write(lib.join("libprofiler_builtins-0123456789abcdef.rlib"), b"").unwrap();
    assert_eq!(prepare(&tc, &root, &ppc).unwrap(), None);
}

#[test]
fn embeds_the_profile_runtime_sources() {
    for name in [
        "InstrProfilingRuntime.cpp",
        "include/profile/InstrProfData.inc",
    ] {
        assert!(FILES.iter().any(|(file, _)| *file == name), "{name}");
    }
    let data = FILES
        .iter()
        .find(|(file, _)| *file == "include/profile/InstrProfData.inc")
        .unwrap()
        .1;
    // rustc's LLVM 23 writes raw profile version 11.
    assert!(
        std::str::from_utf8(data)
            .unwrap()
            .contains("#define INSTR_PROF_RAW_VERSION 11\n")
    );
}

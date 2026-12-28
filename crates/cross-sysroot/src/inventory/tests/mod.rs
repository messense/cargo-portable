use super::*;
use crate::Toolchain;

mod adapters;

#[test]
fn vega_requires_matching_build_time_sources_for_llvm_attribution() -> Result<()> {
    let root = tempfile::tempdir()?;
    let probe = Toolchain::probe_read_only()?;
    let Some(commit) = &probe.versions()?.commit else {
        return Ok(());
    };
    let target = Target::parse("x86_64-vega-linux-gnu")?;
    let key = crate::glibc_key(probe.toolchain(), &target, target.glibc().unwrap())?;
    let files = BTreeMap::from([
        ("src/libunwind.cpp".into(), hex_sha256(b"source")),
        ("include/unwind.h".into(), hex_sha256(b"header")),
        ("LICENSE.TXT".into(), hex_sha256(b"license")),
    ]);
    cache::checked_entry(
        root.path(),
        &key,
        |_| Ok(()),
        |dir| {
            fs::write(dir.join("libunwind.a"), b"archive")?;
            fs::write(
                dir.join("libunwind.sources.json"),
                serde_json::to_vec(&files)?,
            )?;
            fs::write(dir.join("libunwind.LICENSE"), b"license")?;
            Ok(())
        },
    )?;
    let report = collect_at(&probe, &target, root.path(), None)?;
    assert!(report.gaps.iter().any(|gap| gap.contains("libunwind")));
    assert!(
        report.materials["sysroot/libunwind.a"]
            .source
            .as_ref()
            .unwrap()
            .declared_license
            .is_none()
    );
    let export = |files| {
        collect_at(
            &probe,
            &target,
            root.path(),
            Some(Evidence::Src(RustSrcProvenance {
                rust_commit: commit.clone(),
                archive_sha256: "a".repeat(64),
                llvm_revision: "b".repeat(40),
                files,
            })),
        )
    };
    let report = export(files.clone())?;
    assert_eq!(report.materials.len(), 1);
    let source = report.materials["sysroot/libunwind.a"]
        .source
        .as_ref()
        .unwrap();
    assert_eq!(
        source.declared_license,
        Some("Apache-2.0 WITH LLVM-exception")
    );
    assert_eq!(
        report.notices[source.notice_sha256.as_ref().unwrap()],
        "license"
    );
    let mut changed = files;
    changed.insert("include/unwind.h".into(), hex_sha256(b"modified"));
    assert!(export(changed).is_err());
    Ok(())
}

#[test]
fn mixed_archive_preserves_unknowns_and_rejects_changed_cache() -> Result<()> {
    use object::{Architecture, BinaryFormat, Endianness, SectionKind, write::Object};
    let sibling = |unique: &[u8]| -> Result<Vec<u8>> {
        let mut obj = Object::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
        for name in [b".text.shared".as_slice(), unique] {
            let id = obj.add_section(vec![], name.to_vec(), SectionKind::Text);
            obj.append_section_data(id, &[1], 1);
        }
        Ok(obj.write()?)
    };
    let root = tempfile::tempdir()?;
    let probe = Toolchain::probe_read_only()?;
    let target = Target::parse("x86_64-unknown-linux-gnu.2.28")?;
    let key = crate::glibc_key(probe.toolchain(), &target, target.glibc().unwrap())?;
    let dir = cache::checked_entry(
        root.path(),
        &key,
        |_| Ok(()),
        |dir| {
            fs::write(dir.join("Scrt1.o"), b"startup")?;
            fs::write(dir.join("dso_fini.o"), b"finalizer")?;
            fs::create_dir(dir.join("lld"))?;
            fs::write(dir.join("crtbeginS.o"), b"ordinary")?;
            fs::write(dir.join("lld/crtbeginS.o"), b"begin")?;
            fs::write(dir.join("lld/crtendS.o"), b"end")?;
            fs::write(dir.join("extra.o"), b"unknown")?;
            ar::write(
                &dir.join("libc_nonshared.a"),
                &[
                    ("ns_stat.o".into(), vec![1]),
                    ("ns_atomic.o".into(), vec![2]),
                    ("ns_unknown.o".into(), sibling(b".text.first")?),
                    ("ns_unknown.o".into(), sibling(b".text.second")?),
                    ("ns_cpu_model.o".into(), vec![5]),
                    ("ns_unlinked.o".into(), vec![6]),
                ],
                ar::Kind::Gnu,
            )
        },
    )?;
    let report = collect_at(&probe, &target, root.path(), None)?;
    assert_eq!(report.glibc_floor.as_deref(), Some("2.28"));
    adapters::check_paths(&report)?;
    let startup = report.materials["sysroot/Scrt1.o"].source.as_ref().unwrap();
    assert_eq!(startup.path.as_deref(), Some("glibc/linux_entry.rs"));
    assert_eq!(startup.declared_license, Some("MIT"));
    for (key, path) in [
        ("sysroot/crtbeginS.o", "elf.rs"),
        ("sysroot/lld/crtbeginS.o", "glibc/lld_begin.rs"),
        ("sysroot/lld/crtendS.o", "glibc/lld_end.rs"),
    ] {
        let source = report.materials[key].source.as_ref().unwrap();
        assert_eq!(source.path.as_deref(), Some(path), "{key}");
        assert_eq!(source.declared_license, Some("MIT"));
    }
    let fini = &report.materials["sysroot/dso_fini.o"];
    assert_eq!(fini.role, Role::DsoFini);
    assert_eq!(
        fini.source.as_ref().unwrap().path.as_deref(),
        Some("glibc/dso_fini.rs")
    );
    let archive = &report.materials["sysroot/libc_nonshared.a"];
    assert!(archive.source.is_none());
    let members = &archive.members;
    let wrapper = members[0].source.as_ref().unwrap();
    assert_eq!(wrapper.path.as_deref(), Some("glibc/nonshared.rs"));
    assert_eq!(wrapper.notice_sha256, startup.notice_sha256);
    let atomic = members[1].source.as_ref().unwrap();
    assert_eq!(atomic.basis, Basis::DeclaredPort);
    assert_eq!(atomic.version.as_deref(), Some("20.1.8"));
    assert_eq!(
        atomic.upstream_revision,
        Some("87f0227cb60147a26a1eeb4fb06e3b505e9c7261")
    );
    assert!(
        atomic
            .upstream_url
            .as_deref()
            .unwrap()
            .ends_with("/atomic.c")
    );
    assert!(!report.gaps.iter().any(|gap| gap.contains("rt/atomic.rs")));
    let cpu = members[4].source.as_ref().unwrap();
    assert_eq!(cpu.version.as_deref(), Some("19.1.7"));
    assert_eq!(cpu.path.as_deref(), Some("rt/cpu_model.rs"));
    assert_eq!(
        cpu.upstream_revision,
        Some("cd708029e0b2869e80abe31ddb175f7c35361f90")
    );
    assert!(
        cpu.upstream_url
            .as_deref()
            .unwrap()
            .ends_with("/cpu_model/x86.c")
    );
    assert!(
        !report
            .gaps
            .iter()
            .any(|gap| gap.contains("rt/cpu_model.rs"))
    );
    assert_eq!(
        report.notices[atomic.notice_sha256.as_ref().unwrap()],
        include_str!("../../rt/LICENSE.TXT")
    );
    assert!(members[2].source.is_none() && members[3].source.is_none());
    assert_eq!(members[3].ordinal, 3);
    assert_ne!(members[2].sha256, members[3].sha256);
    assert!(report.gaps.iter().any(|gap| gap.contains("ns_unknown.o")));
    for gap in ["extra.o", "ns_unlinked.o"] {
        assert!(report.gaps.iter().any(|g| g.contains(gap)), "{gap}");
    }
    let hit = LinkedInput {
        sha256: archive.sha256.clone(),
        members: BTreeMap::from([
            ("ns_atomic.o".into(), BTreeSet::new()),
            (
                "ns_unknown.o".into(),
                BTreeSet::from([".text.shared".into(), ".text.second".into()]),
            ),
        ]),
    };
    let archive_path = dir.join("libc_nonshared.a").canonicalize()?;
    let linked = report.linked(BTreeMap::from([(archive_path, hit)]))?;
    assert_eq!(linked.materials.len(), 1);
    let selected = &linked.materials["sysroot/libc_nonshared.a"].members;
    // The shared section cannot prove the first sibling contributed.
    assert_eq!(
        selected.iter().map(|m| m.ordinal).collect::<Vec<_>>(),
        [1, 3]
    );
    assert!(
        linked
            .gaps
            .iter()
            .any(|g| g.contains("ambiguous or missing archive member"))
    );
    // Gaps follow the linked files and members, not every candidate.
    let gaps: Vec<_> = linked.gaps.iter().map(String::as_str).collect();
    assert_eq!(
        gaps,
        [
            "ambiguous or missing archive member: sysroot/libc_nonshared.a(ns_unknown.o)",
            "unidentified member: sysroot/libc_nonshared.a(ns_unknown.o)",
        ]
    );
    fs::write(dir.join("Scrt1.o"), b"replaced")?;
    assert!(collect_at(&probe, &target, root.path(), None).is_err());
    Ok(())
}

#[test]
fn source_musl_keeps_copyright_separate_from_local_crt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut tc = Toolchain::detect_read_only()?;
    tc.target_root = Some(root.path().join("private"));
    let probe = Probe::from(&tc);
    let target = Target::parse("thumbv7neon-unknown-linux-musleabihf")?;
    let key = crate::musl_key(&tc, &target, true);
    assert!(
        collect_at(&probe, &target, root.path(), None)?
            .materials
            .is_empty()
    );
    assert!(!root.path().join(&key).exists());
    cache::checked_entry(
        root.path(),
        &key,
        |_| Ok(()),
        |dir| {
            fs::write(dir.join("musl.COPYRIGHT"), "example copyright\n")?;
            fs::write(dir.join("crtbeginS.o"), b"local")?;
            fs::write(dir.join("Scrt1.o"), b"musl")?;
            Ok(())
        },
    )?;
    let report = collect_at(&probe, &target, root.path(), None)?;
    let startup = report.materials["sysroot/Scrt1.o"].source.as_ref().unwrap();
    assert_eq!(startup.basis, Basis::PinnedSource);
    assert_eq!(startup.archive_sha256, Some(musl::SHA256));
    assert_eq!(
        report.notices[startup.notice_sha256.as_ref().unwrap()],
        "example copyright\n"
    );
    let local = report.materials["sysroot/crtbeginS.o"]
        .source
        .as_ref()
        .unwrap();
    assert_eq!(local.basis, Basis::Generated);
    assert_eq!(
        report.notices[local.notice_sha256.as_ref().unwrap()],
        include_str!("../../rt/LICENSE-MIT")
    );
    assert!(report.musl_version.is_none());
    Ok(())
}

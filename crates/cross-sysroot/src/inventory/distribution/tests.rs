use super::*;

#[test]
fn distribution_requires_matching_commit_and_target_files() -> Result<()> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, data) in [
        ("dist/git-commit-hash", "commit\n"),
        (
            "dist/rust-std-t/lib/rustlib/t/lib/self-contained/libc.a",
            "runtime",
        ),
        ("dist/rust-std-t/lib/rustlib/t/lib/libc.a", "other"),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        tar.append_data(&mut header, path, data.as_bytes())?;
    }
    let bytes = tar.into_inner()?;
    assert_eq!(
        archive_files(&bytes[..], "dist", "t", "commit")?,
        BTreeMap::from([("self-contained/libc.a".into(), hex_sha256(b"runtime"))])
    );
    assert!(archive_files(&bytes[..], "dist", "other", "commit").is_err());
    assert!(archive_files(&bytes[..], "dist", "t", "different").is_err());
    Ok(())
}

#[test]
fn offline_collection_rechecks_cached_musl_evidence() -> Result<()> {
    let probe = Toolchain::probe_read_only()?;
    let target = Target::parse("x86_64-unknown-linux-musl")?;
    if probe
        .toolchain()
        .check_target_installed(&target.triple)
        .is_err()
    {
        return Ok(());
    }
    let installed = musl::inventory::collect(&probe, &target)?;
    let (Some(commit), Some(version)) = (installed.rust_commit, installed.musl_version) else {
        return Ok(());
    };
    let std = RustStdProvenance {
        target: target.triple.clone(),
        rust_commit: commit.clone(),
        musl_version: version,
        archive_sha256: "a".repeat(64),
        llvm_revision: "b".repeat(40),
        musl_recipe: RECIPE.into(),
        files: installed
            .materials
            .into_iter()
            .map(|(name, file)| (name, file.sha256))
            .collect(),
    };
    let export = |std| {
        let root = tempfile::tempdir()?;
        cache::checked_entry(
            root.path(),
            &key(&target, &commit),
            |_| Ok(()),
            |dir| {
                fs::write(
                    dir.join("distribution.json"),
                    serde_json::to_vec(&Evidence::Std(std))?,
                )?;
                Ok(())
            },
        )?;
        super::super::collect_at(&probe, &target, root.path(), None)
    };
    let mut changed = export(std)?.rust_std.unwrap();
    changed
        .files
        .insert("self-contained/libc.a".into(), "0".repeat(64));
    assert!(
        export(changed)
            .unwrap_err()
            .to_string()
            .contains("digest mismatch")
    );
    Ok(())
}

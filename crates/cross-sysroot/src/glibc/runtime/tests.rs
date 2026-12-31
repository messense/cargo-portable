use super::*;

#[test]
fn runtime_manifest_uses_canonical_specs_and_pinned_archives() -> Result<()> {
    let packages = manifest()?;
    assert!(!packages.is_empty());
    for (spec, sources) in packages {
        let target = Target::parse(&spec)?;
        assert_eq!(target.spec(), spec);
        assert!(target.glibc().is_some() && !target.is_hurd(), "{spec}");
        assert!(!sources.is_empty(), "{spec}");
        for source in sources {
            assert!(source.url.starts_with("https://"), "{spec}");
            assert!(digest::is_hex_len(&source.sha256, 64), "{}", source.url);
        }
    }
    Ok(())
}

#[test]
fn runtime_cache_follows_package_contents_not_mirrors() {
    let (spec, mut packages) = manifest().unwrap().into_iter().next().unwrap();
    let original = runtime_key(&spec, &packages);
    packages[0].url = "https://mirror.example/runtime".into();
    assert_eq!(runtime_key(&spec, &packages), original);
    packages.last_mut().unwrap().sha256 = "0".repeat(64);
    assert_ne!(runtime_key(&spec, &packages), original);
}

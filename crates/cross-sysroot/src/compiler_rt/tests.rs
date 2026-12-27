use super::*;

#[test]
fn elfv2_supplies_clear_cache_on_both_endiannesses() {
    for triple in [
        "powerpc64-unknown-linux-gnuelfv2",
        "powerpc64le-oe-linux-gnu",
    ] {
        let target = Target::parse(triple).unwrap();
        assert!(
            sources(&target)
                .unwrap()
                .split_whitespace()
                .any(|s| s == "clear_cache")
        );
    }
}

#[test]
fn ohos_quad_helpers_share_the_sysroots_atomic_runtime() {
    let target = Target::parse("x86_64-unknown-linux-ohos").unwrap();
    let names: Vec<_> = sources(&target).unwrap().split_whitespace().collect();
    assert!(names.contains(&"multc3") && names.contains(&"divtc3"));
    assert!(!names.contains(&"atomic"));
}

#[test]
fn manifest_has_unique_targets_and_embedded_sources() {
    let mut triples = std::collections::HashSet::new();
    for line in TARGETS.lines() {
        let (triple, names) = line.split_once(' ').unwrap();
        assert!(triples.insert(triple));
        assert!(Target::supported_triples().any(|t| t == triple), "{triple}");
        for name in names.split_whitespace() {
            assert!(
                FILES.iter().any(|(file, _)| *file == format!("{name}.c")),
                "{name}"
            );
        }
    }
}

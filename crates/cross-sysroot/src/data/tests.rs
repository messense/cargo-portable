use super::*;

#[test]
fn local_hint_only_accepts_extraction_basenames_for_this_part() {
    let (name, pinned) = PARTS[0];
    let custom = format!("{name}-0123456789abcdef");
    assert!(valid_hint(&pinned_basename(name, pinned), name, pinned));
    assert!(valid_hint(&custom, name, pinned));
    for invalid in [
        format!("../{custom}"),
        format!("{custom}/.."),
        format!("{PACK_VERSION}-{custom}"),
        format!("{custom}0"),
        format!("{name}-0123456789abcdeg"),
        "other-0123456789abcdef".to_string(),
    ] {
        assert!(!valid_hint(&invalid, name, pinned), "{invalid}");
    }
}

#[test]
fn parse_base_urls_handles_commas_whitespace_and_defaults() {
    assert_eq!(parse_base_urls(None, BASE_URL), vec![BASE_URL]);
    assert_eq!(parse_base_urls(Some(""), BASE_URL), vec![BASE_URL]);
    assert_eq!(parse_base_urls(Some(" , , \t "), BASE_URL), vec![BASE_URL]);
    assert_eq!(
        parse_base_urls(Some("https://mirror1.example/data/"), BASE_URL),
        vec!["https://mirror1.example/data"]
    );
    assert_eq!(
        parse_base_urls(
            Some(" https://mirror1.example/data/ , , https://mirror2.example/data/// , "),
            BASE_URL
        ),
        vec![
            "https://mirror1.example/data",
            "https://mirror2.example/data",
        ]
    );
}

#[test]
fn allow_unverified_only_on_explicit_opt_out() {
    let (name, pinned) = PARTS[0];
    let checksum = |raw| resolve_download_plan(None, raw, name, pinned).expected_sha256;
    for truthy in ["1", " 1 ", "true", "TRUE", "yes", " Yes "] {
        assert_eq!(checksum(Some(truthy)), None, "{truthy:?}");
    }
    for falsy in [
        None,
        Some(""),
        Some("0"),
        Some("false"),
        Some("no"),
        Some("2"),
    ] {
        assert_eq!(checksum(falsy).as_deref(), Some(pinned), "{falsy:?}");
    }
}

#[test]
fn download_plan_preserves_sha256_verification_for_mirrors_by_default() {
    let pinned = PARTS[0].1;
    let part_name = PARTS[0].0;
    let filename = asset(part_name);

    let plan = resolve_download_plan(
        Some("https://mirror1.example/data, https://mirror2.example/data/"),
        None,
        part_name,
        pinned,
    );
    assert_eq!(
        plan.urls,
        vec![
            format!("https://mirror1.example/data/{filename}"),
            format!("https://mirror2.example/data/{filename}"),
        ]
    );
    assert_eq!(plan.expected_sha256.as_deref(), Some(pinned));
    assert_eq!(
        plan.cache_key,
        format!("data/{PACK_VERSION}-{part_name}-{}", &pinned[..16])
    );
}

#[test]
fn download_plan_opt_out_disables_sha256_and_isolates_cache_key() {
    let pinned = PARTS[0].1;
    let part_name = PARTS[0].0;

    let verified =
        resolve_download_plan(Some("https://custom.example/data"), None, part_name, pinned);
    let unverified = resolve_download_plan(
        Some("https://custom.example/data"),
        Some("1"),
        part_name,
        pinned,
    );
    assert_eq!(unverified.expected_sha256, None);
    assert_ne!(unverified.cache_key, verified.cache_key);
    assert!(
        unverified.cache_key.contains("-unverified-"),
        "key={}",
        unverified.cache_key
    );
}

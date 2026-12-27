use super::*;

#[test]
fn darwin_settings_fill_only_missing_fields() {
    let settings = darwin_sdk_settings(br#"{"Version":"27.1.2"}"#).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&settings).unwrap(),
        serde_json::json!({"Version":"27.1.2", "MaximumDeploymentTarget":"27.1.99", "CanonicalName":"macosx"})
    );
    let upstream = br#"{"Version":"27.1","MaximumDeploymentTarget":"27.9","CanonicalName":"macosx27.1","Other":true}"#;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&darwin_sdk_settings(upstream).unwrap())
            .unwrap(),
        serde_json::from_slice::<serde_json::Value>(upstream).unwrap()
    );
}

#[test]
fn drops_unknown_tbd_targets_only_from_target_lists() {
    let tbd = "targets:         [ x86_64-macos, arm64e-macos,\n    arm64e.x1-macos, arm64e.x1-maccatalyst ]\nsymbols: [ _a, _b ]\n  - targets: [ arm64e.x1-macos, arm64-macos ]\n";
    assert_eq!(
        drop_tbd_targets(tbd, "arm64e.x1-"),
        "targets:         [ x86_64-macos, arm64e-macos ]\nsymbols: [ _a, _b ]\n  - targets: [ arm64-macos ]\n"
    );
    let full = drop_tbd_targets(std::str::from_utf8(LIBSYSTEM_TBD).unwrap(), "arm64e.x1-");
    assert!(!full.contains("arm64e.x1"));
    assert!(full.contains("_pthread_mutex_trylock"));
}

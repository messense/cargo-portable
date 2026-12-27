use std::io::Read;

use super::cab::write_lib;
use super::catalog::version_key;
use super::*;

#[test]
fn switching_sdk_preserves_in_progress_reads() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let current = dir.path().join("current");
    set_current(dir.path(), "old_sdk")?;
    let mut reader = fs::File::open(&current)?;
    set_current(dir.path(), "new_sdk")?;
    let mut previous = String::new();
    reader.read_to_string(&mut previous)?;
    assert_eq!(previous, "old_sdk");
    assert_eq!(fs::read_to_string(current)?, "new_sdk");
    Ok(())
}

#[test]
#[cfg(windows)]
fn locked_sdk_selection_only_accepts_the_same_version() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir()?;
    set_current(dir.path(), "selected")?;
    let _reader = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(dir.path().join("current"))?;
    set_current(dir.path(), "selected")?;
    assert!(set_current(dir.path(), "other").is_err());
    Ok(())
}

#[test]
fn verifies_the_channel_digest_before_parsing_the_package_manifest() {
    let manifest = br#"{"packages":[{"id":"Example"}]}"#;
    let channel = serde_json::json!({"channelItems": [{
        "type": "Manifest",
        "payloads": [{"fileName": "vsman", "url": "https://example.org/vsman",
                      "sha256": crate::data::hex_sha256(manifest).to_uppercase()}]
    }]});
    let load = |bytes: &[u8]| {
        Packages::load_with(|url| match url {
            CHANNEL_URL => Ok(channel.to_string().into_bytes()),
            "https://example.org/vsman" => Ok(bytes.to_vec()),
            _ => panic!("unexpected request: {url}"),
        })
    };
    for changed in [br#"{"packages":[]}"#.as_slice(), b"invalid JSON"] {
        let err = load(changed).err().unwrap();
        assert!(
            err.to_string()
                .contains("https://example.org/vsman has sha256")
        );
    }
    assert_eq!(
        load(manifest).unwrap().get("example").unwrap().id,
        "Example"
    );
}

fn p(s: &str) -> Vec<String> {
    s.split('/').map(String::from).collect()
}

#[test]
fn sdk_files_map_to_xwin_layout_for_the_target_arch_only() {
    let kits = "SourceDir/Program Files/Windows Kits/10";
    assert_eq!(
        sdk_dest(
            &p(&format!("{kits}/Include/10.0.26100.0/um/Windows.h")),
            "x86_64"
        ),
        Some(PathBuf::from("sdk/include/um/Windows.h"))
    );
    assert_eq!(
        sdk_dest(
            &p(&format!("{kits}/Include/10.0.26100.0/winrt/wrl/client.h")),
            "x86_64"
        ),
        Some(PathBuf::from("sdk/include/winrt/wrl/client.h"))
    );
    assert_eq!(
        sdk_dest(
            &p(&format!(
                "{kits}/Include/10.0.26100.0/cppwinrt/winrt/base.h"
            )),
            "x86_64"
        ),
        None
    );
    assert_eq!(
        sdk_dest(
            &p(&format!("{kits}/Lib/10.0.26100.0/um/arm64/kernel32.Lib")),
            "aarch64"
        ),
        Some(PathBuf::from("sdk/lib/um/aarch64/kernel32.Lib"))
    );
    assert_eq!(
        sdk_dest(
            &p(&format!("{kits}/Lib/10.0.26100.0/um/x64/kernel32.Lib")),
            "aarch64"
        ),
        None
    );
    assert_eq!(
        sdk_dest(
            &p(&format!("{kits}/Lib/10.0.26100.0/ucrt/x86/ucrt.lib")),
            "x86"
        ),
        Some(PathBuf::from("sdk/lib/ucrt/x86/ucrt.lib"))
    );
    assert_eq!(
        sdk_dest(
            &p(&format!("{kits}/Lib/10.0.26100.0/um/x86/uuid.lib")),
            "x86"
        ),
        Some(PathBuf::from("sdk/lib/um/x86/uuid.lib"))
    );
    assert_eq!(
        sdk_dest(
            &p(&format!("{kits}/Lib/10.0.26100.0/ucrt/x86/libucrtd.lib")),
            "x86"
        ),
        None
    );
    assert_eq!(
        sdk_dest(&p(&format!("{kits}/Source/10.0.26100.0/ucrt/a.c")), "x86"),
        None
    );
}

#[test]
fn keeps_release_runtime_libraries_only() {
    for keep in [
        "msvcrt.lib",
        "oldnames.lib",
        "libcpmt1.lib",
        "LIBCMT.lib",
        "chkstk.obj",
        "delayimp.lib",
    ] {
        assert!(is_release_lib(keep), "{keep}");
    }
    for skip in [
        "msvcrtd.lib",
        "libcpmtd0.lib",
        "vcruntimed.lib",
        "libcmt.amd64.pdb",
        "store/msvcrt.lib",
    ] {
        assert!(!is_release_lib(skip), "{skip}");
    }
}

#[test]
fn library_spellings_resolve_to_one_file() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("lib");
    write_lib(&dir, "WS2_32.Lib", b"x").unwrap();
    for n in ["ws2_32.lib", "Ws2_32.lib", "WS2_32.lib", "WS2_32.Lib"] {
        assert_eq!(fs::read(dir.join(n)).unwrap(), b"x", "{n}");
    }
}

#[test]
fn picks_newest_matching_version() {
    let v: Vec<String> = ["14.53", "14.52", "14.44.17.14", "14.4"]
        .map(String::from)
        .into();
    assert_eq!(pick(&v, "14.44", "x").unwrap(), "14.44.17.14");
    assert_eq!(pick(&v, "14.4", "x").unwrap(), "14.4");
    assert!(pick(&v, "14.5", "x").is_err());
    let mut sorted = ["14.50.18.0", "14.9", "14.53"].map(String::from).to_vec();
    sorted.sort_by_key(|s| std::cmp::Reverse(version_key(s)));
    assert_eq!(sorted, ["14.53", "14.50.18.0", "14.9"]);
}

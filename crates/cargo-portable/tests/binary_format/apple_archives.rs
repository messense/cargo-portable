use super::*;
use object::LittleEndian;
use object::read::archive::ArchiveFile;
use object::read::macho::{LoadCommandVariant, MachOFile64};

#[test]
fn apple_staticlib_platforms_and_deployment_versions() {
    let dir = apple_sdk::staticlib_fixture();
    let mut tvos = Vec::new();
    for (triple, id, floor, env) in [
        (
            "aarch64-apple-ios-macabi",
            6,
            "14.0",
            "IPHONEOS_DEPLOYMENT_TARGET",
        ),
        (
            "x86_64-apple-ios-macabi",
            6,
            "13.1",
            "IPHONEOS_DEPLOYMENT_TARGET",
        ),
        ("aarch64-apple-tvos", 3, "10.0", "TVOS_DEPLOYMENT_TARGET"),
        (
            "aarch64-apple-tvos-sim",
            8,
            "14.0",
            "TVOS_DEPLOYMENT_TARGET",
        ),
        (
            "aarch64-apple-watchos",
            4,
            "26.0",
            "WATCHOS_DEPLOYMENT_TARGET",
        ),
        (
            "aarch64-apple-watchos-sim",
            9,
            "7.0",
            "WATCHOS_DEPLOYMENT_TARGET",
        ),
        (
            "aarch64-apple-visionos",
            11,
            "1.0",
            "XROS_DEPLOYMENT_TARGET",
        ),
        (
            "aarch64-apple-visionos-sim",
            12,
            "1.0",
            "XROS_DEPLOYMENT_TARGET",
        ),
    ] {
        let invalid = Command::new(cargo_portable_bin())
            .args(["build", "--target", triple])
            .env(env, "0.9")
            .output()
            .unwrap();
        assert!(
            !invalid.status.success()
                && String::from_utf8_lossy(&invalid.stderr).contains(&format!("{floor} or later")),
            "{invalid:?}"
        );
        if !target_installed(triple) {
            continue;
        }
        let path = dir.path().join(format!("out/{triple}/debug/libprobe.a"));
        for (suffix, version) in [(format!(".{floor}"), floor), (String::new(), "26.3.1")] {
            let out = Command::new(cargo_portable_bin())
                .current_dir(dir.path())
                .args([
                    "build",
                    "--lib",
                    "--audit",
                    "--target-dir",
                    "out",
                    "--target",
                    &format!("{triple}{suffix}"),
                ])
                .env_remove("SDKROOT")
                .env(env, "26.3.1")
                .output()
                .unwrap();
            assert!(out.status.success(), "{triple}: {out:?}");
            let report = Command::new(cargo_portable_bin())
                .args(["audit", "--json", "--target", triple])
                .env(env, "26.3.1")
                .arg(&path)
                .output()
                .unwrap();
            assert!(report.status.success(), "{report:?}");
            let reports: serde_json::Value = serde_json::from_slice(&report.stdout).unwrap();
            let r = &reports[0];
            assert_eq!(r["format"], "apple-archive");
            assert_eq!(r["platform"], triple);
            assert_eq!(r["arch"], triple.split('-').next().unwrap());
            assert_eq!(r["min_version"], version);
            assert_eq!(r["target"], format!("{triple}.26.3.1"));
            assert!(r.get("min_ios").is_none());
        }
        let bytes = fs::read(&path).unwrap();
        assert!(cargo_portable::ios::Archive::parse(&bytes).is_err());
        let archive = ArchiveFile::parse(&*bytes).unwrap();
        let mut latest = 0;
        for member in archive.members() {
            let data = member.unwrap().data(&bytes[..]).unwrap();
            let file = MachOFile64::<LittleEndian>::parse(data).unwrap();
            let mut commands = file.macho_load_commands().unwrap();
            while let Some(cmd) = commands.next().unwrap() {
                if let LoadCommandVariant::BuildVersion(v) = cmd.variant().unwrap() {
                    assert_eq!(v.platform.get(LittleEndian), id);
                    latest = latest.max(v.minos.get(LittleEndian));
                }
            }
        }
        assert_eq!(latest, 0x1a0301);
        let (ok, _, err) = audit(&format!("{triple}.26.3.0"), &path);
        assert!(!ok && err.contains("26.3.1"), "{err}");
        let (ok, _, err) = audit("aarch64-apple-ios.26.3.1", &path);
        assert!(!ok && err.contains("archive is for"), "{err}");
        if matches!(id, 3 | 8) {
            let member = archive.members().next().unwrap().unwrap();
            tvos.push((
                format!("{triple}.o"),
                member.data(&bytes[..]).unwrap().to_vec(),
            ));
        }
    }
    if tvos.len() == 2 {
        let mixed = dir.path().join("mixed.a");
        cross_sysroot::ar::write(&mixed, &tvos, cross_sysroot::ar::Kind::Darwin).unwrap();
        let (ok, _, err) = audit("aarch64-apple-tvos.26.3.1", &mixed);
        assert!(!ok && err.contains("mixed Apple objects"), "{err}");
    }
}

use std::env;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, ensure};
use cross_sysroot::download;
use semver::Version;
use serde_json::Value;
use tempfile::NamedTempFile;
use ureq::ResponseExt;

const RELEASES: &str = "https://github.com/messense/cargo-portable/releases";
#[cfg(unix)]
const ARTIFACT: &str = concat!("cargo-portable-", env!("RELEASE_TARGET"));
#[cfg(unix)]
const ARCHIVE: &str = concat!("cargo-portable-", env!("RELEASE_TARGET"), ".tar.xz");
#[cfg(windows)]
const ARCHIVE: &str = concat!("cargo-portable-", env!("RELEASE_TARGET"), ".zip");

fn receipt_path() -> Result<PathBuf> {
    // cargo-dist uses ~/.config even on macOS, not Application Support.
    let config = env::var_os("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            if cfg!(windows) {
                dirs::data_local_dir()
            } else {
                dirs::home_dir().map(|dir| dir.join(".config"))
            }
        })
        .context("cannot locate the install receipt directory")?;
    Ok(config.join("cargo-portable/cargo-portable-receipt.json"))
}

fn check_receipt(receipt: &Value, exe: &Path) -> Result<()> {
    let source = &receipt["source"];
    ensure!(
        source["release_type"] == "github"
            && source["owner"] == "messense"
            && source["name"] == "cargo-portable"
            && source["app_name"] == "cargo-portable"
            && receipt["provider"]["source"] == "cargo-dist",
        "install receipt is not from messense/cargo-portable on GitHub"
    );
    let prefix = Path::new(
        receipt["install_prefix"]
            .as_str()
            .context("missing install prefix")?,
    );
    let name = format!("cargo-portable{}", env::consts::EXE_SUFFIX);
    let bin = prefix.join("bin");
    ensure!(
        prefix.is_absolute()
            && bin.canonicalize().is_ok_and(|dir| dir.join(&name) == exe)
            && receipt["binaries"]
                .as_array()
                .is_some_and(|bins| bins.iter().any(|b| b == &name)),
        "install receipt is for {}, not {}; use your package manager to update this copy",
        bin.join(name).display(),
        exe.display()
    );
    ensure!(
        receipt["version"] == env!("CARGO_PKG_VERSION"),
        "install receipt version does not match this executable; use your package manager or rerun the official installer"
    );
    Ok(())
}

pub fn run(version: Option<String>, dry_run: bool, skip_attestation: bool) -> Result<()> {
    let agent = download::http_agent()?;
    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let requested = version
        .as_deref()
        .map(|v| Version::parse(v.strip_prefix('v').unwrap_or(v)))
        .transpose()
        .context("expected a release version in MAJOR.MINOR.PATCH form")?;
    let path = receipt_path()?;
    let file = File::open(&path).context(
        "self-update requires the GitHub release shell or PowerShell installer; otherwise use your package manager",
    )?;
    file.try_lock()
        .context("cannot lock the install receipt for update")?;
    let mut receipt: Value = serde_json::from_reader(&file).context("invalid install receipt")?;
    let exe = env::current_exe()?.canonicalize()?;
    check_receipt(&receipt, &exe)?;

    let target = if let Some(v) = requested {
        v
    } else {
        let response = agent.head(format!("{RELEASES}/latest")).call()?;
        let tag = response
            .get_uri()
            .path()
            .strip_prefix("/messense/cargo-portable/releases/tag/v")
            .context("latest release is not a cargo-portable version tag")?;
        let v = Version::parse(tag)?;
        ensure!(v.pre.is_empty(), "latest release is not stable");
        v
    };
    if target == current || (version.is_none() && target < current) {
        println!("cargo-portable {current} is already up to date");
        return Ok(());
    }
    if target < current && target <= Version::new(0, 6, 0) {
        eprintln!(
            "warning: {target} has no self update command; rerun the official installer to upgrade again"
        );
    }
    let url = format!("{RELEASES}/download/v{target}/{ARCHIVE}");
    if dry_run {
        check_release(&agent, &url)?;
        println!(
            "Would update cargo-portable from {current} to {target} (attestation not checked)"
        );
        return Ok(());
    }

    let bytes = download::fetch_checked(&url)?;
    install(
        &exe,
        &path,
        &mut receipt,
        &target,
        &bytes,
        (!skip_attestation).then(|| Command::new("gh")),
    )?;
    println!("Updated cargo-portable from {current} to {target}");
    Ok(())
}

fn check_release(agent: &ureq::Agent, url: &str) -> Result<()> {
    // GitHub's signed release downloads can reject HEAD requests.
    agent
        .get(format!("{url}.sha256"))
        .call()
        .context("release checksum not available")?;
    Ok(())
}

fn verify_attestation(target: &Version, bytes: &[u8], mut gh: Command) -> Result<()> {
    // gh needs a file. Extract only from the original in-memory bytes.
    let dir = tempfile::tempdir()?;
    let archive = dir.path().join(ARCHIVE);
    fs::write(&archive, bytes)?;
    let output = gh
        .args(["attestation", "verify"])
        .arg(archive)
        .args([
            "--format", "json",
            "--hostname", "github.com",
            "--repo", "messense/cargo-portable",
            "--signer-workflow", "messense/cargo-portable/.github/workflows/release.yml",
            "--source-ref", &format!("refs/tags/v{target}"),
            "--deny-self-hosted-runners",
        ])
        .stderr(Stdio::inherit())
        .output()
        .context("self update requires GitHub CLI (gh) for attestation verification; install gh and run `gh auth login`")?;
    ensure!(
        output.status.success(),
        "could not verify the GitHub build attestation for v{target}; check `gh auth status` and use a recent GitHub CLI. Older releases may lack attestations"
    );
    // gh checks the digest, but a single statement covers multiple targets.
    let results: Vec<Value> = serde_json::from_slice(&output.stdout)
        .context("invalid GitHub attestation verification result")?;
    let digest = cross_sysroot::data::hex_sha256(bytes);
    let mut subjects = results
        .iter()
        .filter_map(|result| result["verificationResult"]["statement"]["subject"].as_array())
        .flatten();
    ensure!(
        subjects.any(|subject| subject["name"] == ARCHIVE && subject["digest"]["sha256"] == digest),
        "no verified attestation for {ARCHIVE} with SHA-256 {digest}"
    );
    Ok(())
}

fn install(
    exe: &Path,
    path: &Path,
    receipt: &mut Value,
    target: &Version,
    bytes: &[u8],
    gh: Option<Command>,
) -> Result<()> {
    if let Some(gh) = gh {
        verify_attestation(target, bytes, gh)?;
    } else {
        eprintln!(
            "warning: --skip-attestation skips GitHub build verification for v{target}; the SHA-256 checksum alone cannot prove who built the binary"
        );
    }
    // Stage on the destination filesystem so a failed download, extraction or
    // version check never moves the running executable, even on Windows.
    let stage = tempfile::tempdir_in(exe.parent().unwrap())?;
    let candidate = stage.path().join(exe.file_name().unwrap());
    extract(bytes, &candidate)?;
    let output = Command::new(&candidate).arg("--version").output()?;
    ensure!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).trim() == format!("cargo-portable {target}"),
        "downloaded executable did not report cargo-portable {target}"
    );

    receipt["version"] = target.to_string().into();
    let next = NamedTempFile::new_in(path.parent().unwrap())?;
    serde_json::to_writer(&next, receipt)?;
    next.as_file().sync_all()?;
    File::options().write(true).open(&candidate)?.sync_all()?;
    publish(exe, &candidate, stage, path, next)
}

fn publish(
    exe: &Path,
    candidate: &Path,
    stage: tempfile::TempDir,
    path: &Path,
    next: NamedTempFile,
) -> Result<()> {
    #[cfg(unix)]
    let backup = stage.path().join("previous.exe");
    #[cfg(unix)]
    fs::hard_link(exe, &backup)?;
    #[cfg(windows)]
    let backup = {
        // Windows must move the running image first. Keep it discoverable
        // even if the updater is killed before it can install the new one.
        let backup = exe.with_extension("previous.exe");
        ensure!(
            !backup.try_exists()?,
            "previous update backup at {}; move it aside before retrying",
            backup.display()
        );
        fs::rename(exe, &backup)?;
        backup
    };
    let install = || -> Result<()> {
        fs::rename(candidate, exe)?;
        next.persist(path)?;
        Ok(())
    };
    if let Err(error) = install() {
        if let Err(restore) = fs::rename(&backup, exe) {
            #[cfg(unix)]
            let _ = stage.keep();
            return Err(error.context(format!(
                "restore failed ({restore}); backup at {}",
                backup.display()
            )));
        }
        return Err(error);
    }
    #[cfg(windows)]
    if let Err(err) = self_replace::self_delete_at(&backup) {
        eprintln!(
            "warning: update installed, but cleanup of {} failed: {err}",
            backup.display()
        );
    }
    drop(stage);
    Ok(())
}

#[cfg(unix)]
fn extract(bytes: &[u8], dest: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut tar = tar::Archive::new(lzma_rust2::XzReader::new(bytes, false));
    let expected = Path::new(ARTIFACT).join("cargo-portable");
    for entry in tar.entries()? {
        let mut entry = entry?;
        if entry.path()? == expected && entry.header().entry_type().is_file() {
            let mut out = File::create_new(dest)?;
            std::io::copy(&mut entry, &mut out)?;
            out.set_permissions(fs::Permissions::from_mode(0o755))?;
            return Ok(());
        }
    }
    anyhow::bail!("release archive is missing {}", expected.display())
}

#[cfg(windows)]
fn extract(bytes: &[u8], dest: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    std::io::copy(
        &mut archive.by_name("cargo-portable.exe")?,
        &mut File::create_new(dest)?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_run_gets_only_the_checksum() -> Result<()> {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/archive.zip", listener.local_addr()?);
        let server = std::thread::spawn(move || -> std::io::Result<String> {
            let (mut stream, _) = listener.accept()?;
            let mut lines = BufReader::new(&stream).lines();
            let request = lines.next().unwrap()?;
            for line in lines {
                if line?.is_empty() {
                    break;
                }
            }
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")?;
            Ok(request)
        });
        let agent = ureq::Agent::config_builder().proxy(None).build().into();
        check_release(&agent, &url)?;
        assert_eq!(server.join().unwrap()?, "GET /archive.zip.sha256 HTTP/1.1");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn install_requires_attestation_unless_explicitly_skipped() -> Result<()> {
        use serde_json::json;

        let root = tempfile::tempdir()?;
        let exe = root.path().join("cargo-portable");
        let path = root.path().join("receipt");
        let marker = root.path().join("ran");
        let mut receipt = json!({"version": "1.0.0"});
        fs::write(&exe, "original")?;
        fs::write(&path, receipt.to_string())?;
        let dir = root.path().join(ARTIFACT);
        fs::create_dir(&dir)?;
        let script = r#"#!/bin/sh
echo "$1" > "${0%/*}/../ran"
echo cargo-portable 2.0.0
"#;
        fs::write(dir.join("cargo-portable"), script)?;
        let tar = Command::new("tar")
            .current_dir(root.path())
            .args(["-cJf", "-", ARTIFACT])
            .output()?;
        assert!(tar.status.success());
        let bytes = tar.stdout;
        let target = Version::new(2, 0, 0);
        let digest = cross_sysroot::data::hex_sha256(&bytes);
        let verified = |subjects: Value| {
            json!([{"verificationResult": {"statement": {"subject": subjects}}}]).to_string()
        };
        let valid = verified(json!([{"name": ARCHIVE, "digest": {"sha256": digest}}]));
        let swapped = verified(json!([
            {"name": ARCHIVE, "digest": {"sha256": "wrong"}},
            {"name": "other.zip", "digest": {"sha256": digest}}
        ]));
        let gh = |output: &str, status: &str| {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", r#"echo "$0"; exit "$1""#, output, status]);
            cmd
        };
        for verifier in [
            Command::new(root.path().join("missing")),
            gh(&valid, "1"),
            gh("invalid", "0"),
            gh(&swapped, "0"),
        ] {
            assert!(install(&exe, &path, &mut receipt, &target, &bytes, Some(verifier)).is_err());
            assert!(!marker.exists());
            assert_eq!(fs::read_to_string(&exe)?, "original");
            assert_eq!(fs::read_to_string(&path)?, r#"{"version":"1.0.0"}"#);
        }
        let wrong_version = Version::new(3, 0, 0);
        let err = install(&exe, &path, &mut receipt, &wrong_version, &bytes, None).unwrap_err();
        assert!(
            err.to_string()
                .contains("did not report cargo-portable 3.0.0")
        );
        assert_eq!(fs::read_to_string(&exe)?, "original");
        assert_eq!(fs::read_to_string(&path)?, r#"{"version":"1.0.0"}"#);

        for verifier in [Some(gh(&valid, "0")), None] {
            fs::remove_file(&marker)?;
            fs::write(&exe, "original")?;
            receipt = json!({"version": "1.0.0"});
            fs::write(&path, receipt.to_string())?;
            install(&exe, &path, &mut receipt, &target, &bytes, verifier)?;
            assert_eq!(fs::read_to_string(&marker)?, "--version\n");
            assert_eq!(fs::read_to_string(&exe)?, script);
            assert_eq!(fs::read_to_string(&path)?, r#"{"version":"2.0.0"}"#);
        }
        Ok(())
    }

    #[test]
    fn failed_update_preserves_previous_executable() -> Result<()> {
        let root = tempfile::tempdir()?;
        let exe = root.path().join("cargo-portable.exe");
        let path = root.path().join("receipt");
        fs::write(&exe, "original")?;
        assert!(extract(&[], &root.path().join("candidate")).is_err());
        assert_eq!(fs::read_to_string(&exe)?, "original");

        // Force receipt publication to fail after the binary has been swapped.
        fs::create_dir(&path)?;
        let stage = tempfile::tempdir_in(root.path())?;
        let candidate = stage.path().join("new.exe");
        fs::write(&candidate, "replacement")?;
        let next = NamedTempFile::new_in(root.path())?;
        assert!(publish(&exe, &candidate, stage, &path, next).is_err());
        assert_eq!(fs::read_to_string(&exe)?, "original");
        assert!(!exe.with_extension("previous.exe").exists());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn preserves_interrupted_update_backup() -> Result<()> {
        let root = tempfile::tempdir()?;
        let exe = root.path().join("cargo-portable.exe");
        let backup = root.path().join("cargo-portable.previous.exe");
        fs::write(&exe, "current")?;
        fs::write(&backup, "previous")?;
        let stage = tempfile::tempdir_in(root.path())?;
        let candidate = stage.path().join("new.exe");
        fs::write(&candidate, "replacement")?;
        let next = NamedTempFile::new_in(root.path())?;
        let path = root.path().join("receipt");
        assert!(publish(&exe, &candidate, stage, &path, next).is_err());
        assert_eq!(fs::read_to_string(exe)?, "current");
        assert_eq!(fs::read_to_string(backup)?, "previous");
        assert!(!path.exists());
        Ok(())
    }
}

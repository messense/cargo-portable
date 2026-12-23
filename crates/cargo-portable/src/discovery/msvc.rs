use anyhow::{Context, Result, ensure};
use cross_sysroot::{Target, ar, msvc_sdk, toolchain};
use object::{Architecture, SubArchitecture, read::coff::ImportFile};

use super::{Level, Report};

pub(super) fn check(target: &Target, report: &mut Report) -> Result<()> {
    if toolchain::which("mt.exe").is_none() && toolchain::which_versioned("llvm-mt").is_none() {
        report.add(
            Level::Optional,
            "mt",
            "Linking application manifests with /manifestinput requires mt.exe or llvm-mt on PATH",
        );
    }
    let root = msvc_sdk::locate(target)?;
    for dir in msvc_sdk::lib_dirs(&root, target)? {
        ensure!(
            dir.is_dir(),
            "missing {}; fix CARGO_PORTABLE_MSVC_SDK or run `cargo portable fetch-msvc-sdk --arch {}`",
            dir.display(),
            target.arch()
        );
    }
    report.add(Level::Ok, "sdk", format!("MSVC SDK: {}", root.display()));
    if target.arch() == "arm64ec" {
        let ucrt = root
            .join("sdk/lib/ucrt")
            .join(msvc_sdk::arch_dir(target)?)
            .join("ucrt.lib");
        let members =
            ar::read(&ucrt).with_context(|| format!("cannot inspect {}", ucrt.display()))?;
        let mut native = false;
        for (_, data) in members {
            let Ok(import) = ImportFile::parse(data.as_slice()) else {
                continue;
            };
            if import.sub_architecture() == Some(SubArchitecture::Arm64EC)
                || import.architecture() == Architecture::X86_64
            {
                return Ok(());
            }
            native |= import.architecture() == Architecture::Aarch64;
        }
        if native {
            report.add(Level::Warning, "ucrt", format!("{} has ARM64 imports but no ARM64EC or x64 imports; use a Windows 11 SDK with a hybrid UCRT for ARM64EC links", ucrt.display()));
        }
    }
    Ok(())
}

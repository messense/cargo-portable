//! Record which stub entries resolve on this Mac. See the crate README.
#[cfg(not(target_os = "macos"))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("requires macOS")
}

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use flate2::{Compression, read::GzDecoder, write::GzEncoder};
    use serde_json::json;
    use std::collections::HashMap;
    use std::ffi::CString;
    use std::fs::File;
    use std::process::Command;

    fn sw_vers(flag: &str) -> anyhow::Result<String> {
        let out = Command::new("/usr/bin/sw_vers")
            .env_remove("SYSTEM_VERSION_COMPAT")
            .arg(flag)
            .output()?;
        ensure!(out.status.success(), "sw_vers {flag} failed");
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    }

    fn translated() -> std::io::Result<bool> {
        let mut value: libc::c_int = 0;
        let mut len = size_of_val(&value);
        // Query this process, not a potentially native child process.
        let rc = unsafe {
            libc::sysctlbyname(
                c"sysctl.proc_translated".as_ptr(),
                (&raw mut value).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ENOENT) {
                return Err(error);
            }
        }
        Ok(value == 1)
    }

    let args: Vec<_> = std::env::args_os().collect();
    ensure!(
        args.len() == 3,
        "usage: observe-macos-runtime plan.json.gz output.json.gz"
    );
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    };
    let plan: HashMap<String, Vec<(String, Vec<String>)>> =
        serde_json::from_reader(GzDecoder::new(File::open(&args[1])?))?;
    let groups = plan.get(arch).context("missing probe architecture")?;
    let mut pairs = Vec::new();
    let mut states = String::new();
    for (path, entries) in groups {
        ensure!(
            ["/System/Library/Frameworks/", "/usr/lib/"]
                .iter()
                .any(|root| path.starts_with(root))
                && !path.split('/').any(|s| s == ".."),
            "unexpected system library path: {path}"
        );
        let name = CString::new(path.as_str())?;
        // Keep system libraries loaded until exit. RTLD_FIRST excludes unrelated dependencies.
        let handle = unsafe {
            libc::dlopen(
                name.as_ptr(),
                libc::RTLD_LOCAL | libc::RTLD_NOW | libc::RTLD_FIRST,
            )
        };
        if handle.is_null() {
            eprintln!("could not load {path}");
        }
        let resolves = |symbol: &str| -> anyhow::Result<bool> {
            let symbol = CString::new(symbol)?;
            // Only called with a live handle and a NUL-terminated name. Never invoke the address.
            Ok(!unsafe { libc::dlsym(handle, symbol.as_ptr()) }.is_null())
        };
        for entry in entries {
            pairs.push((path, entry));
            if handle.is_null() {
                states.push('?');
                continue;
            }
            let present = if let Some(class) = entry.strip_prefix('@') {
                resolves(&format!("OBJC_CLASS_$_{class}"))?
                    && resolves(&format!("OBJC_METACLASS_$_{class}"))?
            } else {
                resolves(
                    entry
                        .strip_prefix('_')
                        .context("missing Mach-O symbol prefix")?,
                )?
            };
            states.push(if present { '+' } else { '-' });
        }
    }
    ensure!(!pairs.is_empty(), "empty probe plan");
    let profile = json!({
        "schema": 1,
        "version": sw_vers("-productVersion")?,
        "build": sw_vers("-buildVersion")?,
        "arch": arch,
        "translated": translated()?,
        "candidates": cross_sysroot::data::hex_sha256(&serde_json::to_vec(&pairs)?),
        "states": states,
    });
    let mut out = GzEncoder::new(File::create(&args[2])?, Compression::best());
    serde_json::to_writer(&mut out, &profile)?;
    out.finish()?;
    eprintln!(
        "{arch}: {} resolved, {} missing, {} unknown",
        states.matches('+').count(),
        states.matches('-').count(),
        states.matches('?').count()
    );
    Ok(())
}

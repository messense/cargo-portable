//! Use a target G++ installation for C++ headers and the static runtime only.
//! Clang still compiles against the pinned glibc headers and rust-lld links.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use cross_sysroot::{Libc, Target, cache, toolchain};

#[derive(Clone, Debug)]
pub struct Libstdcxx {
    pub includes: Vec<PathBuf>,
    pub archive: PathBuf,
}

impl Libstdcxx {
    pub fn from_env(target: &Target) -> Result<Option<Self>> {
        std::env::var_os(crate::env_vars::CARGO_PORTABLE_GXX)
            .map(|gxx| Self::discover(target, &gxx))
            .transpose()
    }

    /// Unlike CARGO_PORTABLE_GXX, a per-command -stdlib flag isn't known
    /// during setup. Share the probes across wrappers using the same GCC.
    pub(crate) fn automatic(target: &Target) -> Result<Self> {
        let probe = || Self::discover(target, OsStr::new("g++"));
        let Some(gxx) = toolchain::which("g++") else {
            return probe();
        };
        // PATH lookup can skip non-executable files, unlike `which`.
        #[cfg(unix)]
        {
            use rustix::fs::{Access, access};
            if gxx.file_name() != Some(OsStr::new("g++")) || access(&gxx, Access::EXEC_OK).is_err()
            {
                return probe();
            }
        }
        // GCC search overrides can include relative paths or empty entries.
        if [
            "GCC_EXEC_PREFIX",
            "COMPILER_PATH",
            "LIBRARY_PATH",
            "C_INCLUDE_PATH",
            "GCC_SPECS",
        ]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
        {
            return probe();
        }
        let Some(id) = cache::compiler_id(&gxx, "g++") else {
            return probe();
        };
        let key = format!("libstdcxx/v2-{}-{id}", target.triple);
        if let Some((archive, includes)) = cache::read_metadata::<(PathBuf, Vec<PathBuf>)>(&key)
            && archive.is_file()
            && Self::has_headers(&includes)
        {
            return Ok(Self { archive, includes });
        }
        let lib = Self::discover(target, gxx.as_os_str())?;
        cache::store_metadata(&key, &(&lib.archive, &lib.includes));
        Ok(lib)
    }

    fn has_headers(includes: &[PathBuf]) -> bool {
        includes.iter().any(|p| p.join("vector").is_file())
            && includes
                .iter()
                .any(|p| p.join("bits/c++config.h").is_file())
    }

    fn discover(target: &Target, gxx: &OsStr) -> Result<Self> {
        ensure!(
            matches!(target.libc, Libc::Glibc(_)) && !target.is_hurd(),
            "libstdc++ requires a GNU/Linux target, got {target}"
        );
        let query = |args: &[&str]| {
            let out = Command::new(gxx)
                .args(args)
                .env("LC_ALL", "C")
                .env_remove(crate::env_vars::CPATH)
                .env_remove(crate::env_vars::CPLUS_INCLUDE_PATH)
                .output()
                .with_context(|| format!("cannot run {gxx:?} to locate libstdc++ for {target}"))?;
            ensure!(
                out.status.success(),
                "{gxx:?} {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr)
            );
            Ok::<_, anyhow::Error>(out)
        };
        let machine = String::from_utf8(query(&["-dumpmachine"])?.stdout)?;
        let machine = machine.trim();
        // Ignore the optional vendor in triples such as x86_64-pc-linux-gnu.
        fn abi(s: &str) -> Option<(&str, &str)> {
            let (arch, abi) = s.split_once("-linux-")?;
            Some((arch.split('-').next()?, abi))
        }
        ensure!(
            abi(machine) == abi(&target.clang_triple()),
            "{gxx:?} targets {machine}, expected {target}; set CARGO_PORTABLE_GXX to the target's g++"
        );

        let path = String::from_utf8(query(&["-print-file-name=libstdc++.a"])?.stdout)?;
        let archive = PathBuf::from(path.trim());
        ensure!(
            archive.is_absolute() && archive.is_file(),
            "{gxx:?} did not locate libstdc++.a for {target}"
        );

        // GCC reports both generic and multiarch directories in search order.
        // Never import its C headers or host /usr/include into the sysroot.
        let search = String::from_utf8(query(&["-E", "-x", "c++", "-v", "-"])?.stderr)?;
        let includes: Vec<_> = search
            .lines()
            .skip_while(|line| !line.starts_with("#include <...>"))
            .skip(1)
            .take_while(|line| line.starts_with(' '))
            .map(|line| PathBuf::from(line.trim()))
            .filter(|p| p.iter().any(|part| part == "c++"))
            .collect();
        ensure!(
            Self::has_headers(&includes),
            "{gxx:?} did not locate libstdc++ headers for {target}"
        );
        Ok(Self { includes, archive })
    }
}

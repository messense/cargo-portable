//! Use a target G++ installation for C++ headers and the static runtime only.
//! Clang still compiles against the pinned glibc headers and rust-lld links.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use cross_sysroot::{Libc, Target};

#[derive(Clone, Debug)]
pub struct Libstdcxx {
    pub includes: Vec<PathBuf>,
    pub archive: PathBuf,
}

impl Libstdcxx {
    pub fn from_env(target: &Target) -> Result<Option<Self>> {
        std::env::var_os("CARGO_PORTABLE_GXX")
            .map(|gxx| Self::discover(target, &gxx))
            .transpose()
    }

    pub(crate) fn discover(target: &Target, gxx: &OsStr) -> Result<Self> {
        ensure!(
            matches!(target.libc, Libc::Glibc(_)),
            "libstdc++ requires a GNU/Linux target, got {target}"
        );
        let query = |args: &[&str]| {
            let out = Command::new(gxx)
                .args(args)
                .env("LC_ALL", "C")
                .env_remove("CPATH")
                .env_remove("CPLUS_INCLUDE_PATH")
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
            includes.iter().any(|p| p.join("vector").is_file())
                && includes
                    .iter()
                    .any(|p| p.join("bits/c++config.h").is_file()),
            "{gxx:?} did not locate libstdc++ headers for {target}"
        );
        Ok(Self { includes, archive })
    }
}

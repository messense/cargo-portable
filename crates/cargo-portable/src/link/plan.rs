//! Linker startup options must be visible before response-file expansion.

use std::ffi::OsString;
use std::io::Write;
use std::process::Command;

use anyhow::{Context, Result};
use cross_sysroot::Libc;

use super::{LinkEnv, Linker, android, darwin, elf, mingw, msvc, response_file, wasi};

#[derive(Debug)]
pub(crate) struct LinkPlan {
    pub prefix: Vec<&'static str>,
    pub body: Vec<String>,
    quoting: Quoting,
}

#[derive(Debug)]
enum Quoting {
    Gnu,
    Windows,
    // ELF and wasm lld accept an explicit tokenizer even on Windows hosts.
    ExplicitPosix,
}

impl Linker<'_> {
    pub(crate) fn flavor(&self, name: &'static str) -> Vec<&'static str> {
        if matches!(self, Self::RustLld) {
            vec!["-flavor", name]
        } else {
            vec![]
        }
    }

    pub(crate) fn plan(&self, env: &LinkEnv, args: &[String]) -> Result<LinkPlan> {
        use Quoting::*;
        let elf = || elf::Link::new(env, args);
        let (prefix, quoting, body) = match env.target.libc {
            Libc::Glibc(_) => return Ok(self.elf_plan(elf().glibc(self)?)),
            Libc::Musl => return Ok(self.elf_plan(elf().musl()?)),
            Libc::Ohos => return Ok(self.elf_plan(elf().ohos()?)),
            Libc::Bsd(os, ..) => return Ok(self.elf_plan(elf().bsd(os, self))),
            Libc::Haiku => return Ok(self.elf_plan(elf().haiku()?)),
            Libc::Solarish(_) => return Ok(self.elf_plan(elf().solarish())),
            Libc::Android(api) => (
                vec!["-flavor", "gnu"],
                ExplicitPosix,
                android::args(env, args, api)?,
            ),
            Libc::Mingw => (
                vec!["-flavor", "gnu", "-m", mingw::emulation(env.target)?],
                if cfg!(windows) { Windows } else { Gnu },
                mingw::args(env, args)?,
            ),
            Libc::Darwin => (self.flavor("darwin"), Gnu, darwin::args(env, args)?),
            Libc::Wasi => (
                vec!["-flavor", "wasm"],
                ExplicitPosix,
                wasi::args(env, args)?,
            ),
            Libc::Msvc => (self.flavor("link"), Windows, msvc::args(env, args, self)?),
        };
        Ok(LinkPlan {
            prefix,
            body,
            quoting,
        })
    }

    fn elf_plan(&self, body: Vec<String>) -> LinkPlan {
        use Quoting::*;
        let (prefix, quoting) = match self {
            Self::RustLld => (vec!["-flavor", "gnu"], ExplicitPosix),
            Self::Mold(_) => (vec![], Gnu),
            Self::Wild(_, emulation) => (vec!["-m", *emulation], Gnu),
            Self::Bfd(_, emulation) => (vec!["-m", *emulation, "-nostdlib"], Gnu),
        };
        LinkPlan {
            prefix,
            body,
            quoting,
        }
    }
}

impl LinkPlan {
    pub fn args(&self) -> impl Iterator<Item = &str> {
        self.prefix
            .iter()
            .copied()
            .chain(self.body.iter().map(String::as_str))
    }

    /// Append the body after the prefix and any driver-injected options.
    /// Keep the returned file alive until the linker exits.
    pub fn append_body(&self, cmd: &mut Command) -> Result<Option<tempfile::NamedTempFile>> {
        if self.args().map(|a| a.len() + 1).sum::<usize>() < 4096 {
            cmd.args(&self.body);
            return Ok(None);
        }
        if matches!(self.quoting, Quoting::ExplicitPosix) {
            cmd.arg("--rsp-quoting=posix");
        }
        let mut rsp = tempfile::Builder::new().suffix(".rsp").tempfile()?;
        let contents = response_file(&self.body, matches!(self.quoting, Quoting::Windows));
        rsp.write_all(contents.as_bytes())
            .with_context(|| format!("failed to write {}", rsp.path().display()))?;
        let mut arg = OsString::from("@");
        arg.push(rsp.path());
        cmd.arg(arg);
        Ok(Some(rsp))
    }
}

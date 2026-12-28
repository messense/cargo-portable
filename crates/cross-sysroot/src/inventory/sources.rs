//! Attribution follows the producers, not the ABI that a file implements.
use super::{Basis, Inventory, Role, Source, Target, compiler_rt, hex_sha256, musl};
use crate::runtime::{
    ARM_EH, ARM_SYNC, ATOMIC, CLEAR_CACHE, CPU_MODEL, LONG_DOUBLE, PERSONALITY, STACK_CHK,
};

const LLVM_19: (&str, &str) = ("19.1.7", "cd708029e0b2869e80abe31ddb175f7c35361f90");
const LLVM_20: (&str, &str) = ("20.1.8", "87f0227cb60147a26a1eeb4fb06e3b505e9c7261");
const LLVM_22: (&str, &str) = ("22.1.0", "4434dabb69916856b824f68a64b029c67175e532");

impl Source {
    fn builtin(
        basis: Basis,
        path: String,
        (version, rev): (&str, &'static str),
        file: &str,
    ) -> Self {
        let mut source = Self::new("compiler-rt", basis);
        source.path = Some(path);
        source.version = Some(version.into());
        source.upstream_revision = Some(rev);
        source.upstream_url = Some(format!(
            "https://github.com/llvm/llvm-project/blob/{rev}/compiler-rt/lib/builtins/{file}.c"
        ));
        source
    }

    pub(super) fn new(component: &'static str, basis: Basis) -> Self {
        Self {
            component,
            basis,
            path: None,
            version: None,
            upstream_revision: None,
            upstream_url: None,
            archive_sha256: None,
            declared_license: None,
            notice_sha256: None,
        }
    }
}

impl Inventory {
    pub(super) fn notice(&mut self, text: &str) -> String {
        let digest = hex_sha256(text.as_bytes());
        self.notices
            .entry(digest.clone())
            .or_insert_with(|| text.to_owned());
        digest
    }

    pub(super) fn toolchain_source(&mut self, role: Role, key: &str) -> Option<Source> {
        let component = match role {
            Role::Libc | Role::Startup => "musl",
            Role::CrtBeginEnd => "compiler-rt",
            Role::Unwinder => "libunwind",
            _ => {
                self.input_gap(key, None, "unidentified self-contained files".into());
                return None;
            }
        };
        let mut source = Source::new(component, Basis::ToolchainLayout);
        if let Some(dist) = &self.rust_std {
            source.basis = Basis::ToolchainManifest;
            if component == "musl" {
                source.version.clone_from(&self.musl_version);
                source.declared_license = Some("MIT");
                source.upstream_url = Some(format!(
                    "https://github.com/rust-lang/rust/blob/{}/{}",
                    dist.rust_commit, dist.musl_recipe
                ));
            } else {
                source.declared_license = Some("Apache-2.0 WITH LLVM-exception");
                source.upstream_url = Some(format!(
                    "https://github.com/rust-lang/llvm-project/tree/{}/{component}",
                    dist.llvm_revision
                ));
            }
        } else {
            self.input_gap(
                key,
                None,
                format!("Rust {component}: unverified source revision and notice"),
            );
            if role == Role::Libc {
                source.version.clone_from(&self.musl_version);
            }
        }
        Some(source)
    }

    fn local(&mut self, path: &str) -> Source {
        let mut source = Source::new("cross-sysroot", Basis::Generated);
        source.path = Some(path.into());
        source.version = Some(env!("CARGO_PKG_VERSION").into());
        source.declared_license = Some("MIT");
        source.notice_sha256 = Some(self.notice(include_str!("../rt/LICENSE-MIT")));
        source
    }

    pub(super) fn generated_source(
        &mut self,
        role: Role,
        key: &str,
        copyright: Option<&str>,
    ) -> Option<Source> {
        Some(match role {
            Role::Startup | Role::Libc if copyright.is_some() => {
                let mut source = Source::new("musl", Basis::PinnedSource);
                source.version = Some("1.2.5".into());
                source.archive_sha256 = Some(musl::SHA256);
                source.declared_license = Some("MIT");
                source.notice_sha256 = copyright.map(str::to_owned);
                source
            }
            Role::Startup if self.glibc_floor.is_some() => self.local("glibc/linux_entry.rs"),
            Role::Startup if self.target.contains("-freebsd") => self.local("bsd/crt.rs"),
            Role::DsoFini => self.local("glibc/dso_fini.rs"),
            Role::CrtBeginEnd => match key {
                "sysroot/crtbeginS.o" => self.local("elf.rs"),
                "sysroot/lld/crtbeginS.o" => self.local("glibc/lld_begin.rs"),
                "sysroot/lld/crtendS.o" => self.local("glibc/lld_end.rs"),
                _ => return None,
            },
            Role::LinkStub => Source::new("cross-sysroot", Basis::Generated),
            Role::Unwinder => {
                let mut source = Source::new("libunwind", Basis::Generated);
                source.path = Some("rust-src/src/llvm-project/libunwind".into());
                if let Some(dist) = &self.rust_src {
                    source.basis = Basis::ToolchainManifest;
                    source.upstream_url = Some(format!(
                        "https://github.com/rust-lang/llvm-project/tree/{}/libunwind",
                        dist.llvm_revision
                    ));
                    source.declared_license = Some("Apache-2.0 WITH LLVM-exception");
                } else {
                    self.input_gap(
                        key,
                        None,
                        "rust-src libunwind: unverified source revision".into(),
                    );
                }
                source
            }
            _ => return None,
        })
    }

    pub(super) fn member_source(
        &mut self,
        target: &Target,
        role: Role,
        name: &str,
    ) -> Option<Source> {
        let stem = name.strip_suffix(".o")?;
        let mut source = match role {
            Role::Personality if stem == PERSONALITY.name => {
                return Some(self.local(PERSONALITY.path));
            }
            Role::CompilerRt => {
                let name = compiler_rt::sources(target)?
                    .split_whitespace()
                    .find(|n| n.rsplit('/').next() == Some(stem))?;
                if name == "freebsd_clear_cache" {
                    return Some(self.local("rt/builtins/freebsd_clear_cache.c"));
                }
                // truncxfhf2 rounds directly from extended precision in our copy.
                let basis = if name == "truncxfhf2" {
                    Basis::DeclaredPort
                } else {
                    Basis::Vendored
                };
                let release = if name == "clear_cache" {
                    LLVM_22
                } else {
                    LLVM_20
                };
                Source::builtin(basis, format!("rt/builtins/{name}.c"), release, name)
            }
            Role::Nonshared => {
                let gnu = self.glibc_floor.is_some();
                let name = if gnu { stem.strip_prefix("ns_")? } else { stem };
                if let Some(helper) = [ARM_SYNC, LONG_DOUBLE, ARM_EH]
                    .into_iter()
                    .find(|h| h.name == name)
                {
                    return Some(self.local(helper.path));
                }
                match name {
                    _ if !gnu && name == STACK_CHK.name => {
                        return Some(self.local(STACK_CHK.path));
                    }
                    "__aeabi_read_tp" if gnu || target.bsd() == Some(crate::Bsd::FreeBsd) => {
                        return Some(self.local("gnu_arch.rs"));
                    }
                    "atexit"
                    | "at_quick_exit"
                    | "pthread_atfork"
                    | "__stack_chk_fail_local"
                    | "stat"
                    | "lstat"
                    | "fstat"
                    | "fstatat"
                    | "stat64"
                    | "lstat64"
                    | "fstat64"
                    | "fstatat64"
                    | "mknod"
                    | "mknodat"
                        if gnu =>
                    {
                        return Some(self.local("glibc/nonshared.rs"));
                    }
                    _ => {
                        let (helper, release, file) = [
                            (ATOMIC, LLVM_20, ATOMIC.name),
                            (CPU_MODEL, LLVM_19, "cpu_model/x86"),
                            (CLEAR_CACHE, LLVM_19, CLEAR_CACHE.name),
                        ]
                        .into_iter()
                        .find(|(h, ..)| h.name == name)?;
                        Source::builtin(Basis::DeclaredPort, helper.path.into(), release, file)
                    }
                }
            }
            _ => return None,
        };
        source.declared_license = Some("Apache-2.0 WITH LLVM-exception");
        source.notice_sha256 = Some(self.notice(include_str!("../rt/LICENSE.TXT")));
        Some(source)
    }
}

//! Attribution follows the producers, not the ABI that a file implements.
use super::{Basis, Inventory, Role, Source, Target, compiler_rt, hex_sha256, musl};

impl Source {
    fn new(component: &'static str, basis: Basis) -> Self {
        Self {
            component,
            basis,
            path: None,
            version: None,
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

    pub(super) fn toolchain_source(&mut self, role: Role) -> Option<Source> {
        let component = match role {
            Role::Libc | Role::Startup => "musl",
            Role::CrtBeginEnd => "compiler-rt",
            Role::Unwinder => "libunwind",
            _ => {
                self.gaps.insert("unidentified self-contained files".into());
                return None;
            }
        };
        self.gaps.insert(format!(
            "Rust {component}: unverified source revision and notice"
        ));
        let mut source = Source::new(component, Basis::ToolchainLayout);
        if role == Role::Libc {
            source.version.clone_from(&self.musl_version);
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

    fn unresolved_crt(&mut self, path: &str) -> Source {
        self.gaps.insert(format!(
            "{path}: GNU CRT upstream attribution and terms unresolved"
        ));
        let mut source = Source::new("cross-sysroot", Basis::Generated);
        source.path = Some(path.into());
        source
    }

    pub(super) fn generated_source(
        &mut self,
        target: &Target,
        role: Role,
        prefix: &str,
        copyright: Option<&str>,
    ) -> Option<Source> {
        Some(match role {
            Role::Startup | Role::Libc if copyright.is_some() => {
                let mut source = Source::new("musl", Basis::PinnedSource);
                source.version = Some("1.2.5".into());
                source.archive_sha256 = Some(musl::SHA256);
                source.notice_sha256 = copyright.map(str::to_owned);
                source
            }
            Role::Startup if self.glibc_floor.is_some() => {
                if crate::glibc::uses_linux_entry(target.gnu_arch().ok()?) {
                    self.local("glibc/linux_entry.rs")
                } else {
                    self.unresolved_crt("gnu_arch.rs + glibc.rs")
                }
            }
            Role::DsoFini => self.local("glibc/dso_fini.rs"),
            Role::CrtBeginEnd if prefix == "lld/" => self.unresolved_crt("glibc.rs"),
            Role::CrtBeginEnd => self.local("elf.rs"),
            Role::LinkStub => Source::new("cross-sysroot", Basis::Generated),
            Role::Unwinder => {
                self.gaps
                    .insert("rust-src libunwind: unknown revision and notice".into());
                let mut source = Source::new("libunwind", Basis::Generated);
                source.path = Some("rust-src/src/llvm-project/libunwind".into());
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
            Role::Personality if stem == "personality" => {
                return Some(self.local("rt/personality.rs"));
            }
            Role::CompilerRt => {
                let name = compiler_rt::sources(target)?
                    .split_whitespace()
                    .find(|n| n.rsplit('/').next() == Some(stem))?;
                let mut source = Source::new("compiler-rt", Basis::Vendored);
                source.path = Some(format!("rt/builtins/{name}.c"));
                source.version = Some(
                    if name == "clear_cache" {
                        "22.1.0"
                    } else {
                        "20.1.8"
                    }
                    .into(),
                );
                source
            }
            Role::Nonshared => {
                let gnu = self.glibc_floor.is_some();
                let name = if gnu { stem.strip_prefix("ns_")? } else { stem };
                match name {
                    "atomic" | "cpu_model" | "clear_cache" => {
                        let mut source = Source::new("compiler-rt", Basis::DeclaredPort);
                        source.path = Some(format!("rt/{name}.rs"));
                        if name != "atomic" {
                            source.version = Some("19".into());
                        }
                        self.gaps
                            .insert(format!("rt/{name}.rs: unknown exact compiler-rt revision"));
                        source
                    }
                    "arm_sync" | "long_double" => {
                        return Some(self.local(&format!("rt/{name}.rs")));
                    }
                    "eh_personality" => return Some(self.local("glibc.rs")),
                    "stack_chk_fail_local" if !gnu => return Some(self.local("musl.rs")),
                    "__aeabi_read_tp" if gnu => return Some(self.local("gnu_arch.rs")),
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
                    _ => return None,
                }
            }
            _ => return None,
        };
        source.declared_license = Some("Apache-2.0 WITH LLVM-exception");
        source.notice_sha256 = Some(self.notice(include_str!("../rt/LICENSE.TXT")));
        Some(source)
    }
}

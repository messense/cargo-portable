//! Deployment policy applied to an already parsed ELF image.
use super::{
    Audit, GlibcRequirement, GlibcVersion, GotAddend, Libc, Target, freebsd_release,
    supports_target,
};
use anyhow::{Result, bail};
use cross_sysroot::Bsd;

impl Audit {
    fn incompatible_addend(&self, target: &Target) -> Option<GotAddend> {
        let addend = self.got_addend?;
        let pin = target.glibc()?;
        // Keep the detailed version and symbol report when it already rules out the pin.
        if target.is_hurd()
            || pin >= GlibcVersion::new(2, 36, 0)
            || self.min_glibc().is_some_and(|r| r.glibc > pin)
        {
            return None;
        }
        Some(addend)
    }

    /// Deployment risks that depend on runtime or application configuration.
    pub fn warnings(&self, target: &Target) -> Vec<String> {
        self.warnings_for(target, false)
    }

    /// Deployment warnings, including unversioned release-pin notices when `explicit_version` is true.
    pub fn warnings_for(&self, target: &Target, explicit_version: bool) -> Vec<String> {
        if self.check_arch(target).is_err() {
            return Vec::new();
        }
        let mut warnings = match target.libc {
            Libc::Android(pin) => {
                let mut warnings = self.android.warnings(pin);
                if self.matches_interpreter(cross_sysroot::android::linker(target)) {
                    self.android_loader_warnings(&mut warnings);
                }
                warnings
            }
            Libc::Glibc(pin) => self.glibc.iter().filter(|r| r.optional && r.glibc > pin).map(|r| {
                format!("optional {} from {} exceeds glibc {pin} ({}); missing symbols may resolve to NULL, fallback safety is unknown", r.name, r.library, r.symbols.join(", "))
            }).chain(cross_sysroot::glibc::sanitizer_warning(target)).collect(),
            Libc::Bsd(Bsd::FreeBsd, major, minor) => self
                .runtime
                .iter()
                .filter_map(|r| {
                    let release = freebsd_release(&r.name).filter(|&release| release > major)?;
                    Some(format!(
                        "{} from {} ({}) first appeared in FreeBSD {release}.0; {major}.{minor} has it only if backported",
                        r.name,
                        r.library,
                        r.symbols.join(", ")
                    ))
                })
                .collect(),
            _ => Vec::new(),
        };
        if let Some(GotAddend::LazyJumpSlot) = self.incompatible_addend(target) {
            warnings.push("nonzero R_X86_64_JUMP_SLOT addend: unpatched glibc before 2.36 can bind the wrong address with LD_BIND_NOW or RTLD_NOW".into());
        }
        if explicit_version
            && matches!(target.bsd(), Some(Bsd::NetBsd | Bsd::OpenBsd))
            && self.check(target).is_ok()
        {
            warnings.push(format!(
                "cannot verify the release pin for {target}: C library symbols are unversioned"
            ));
        }
        warnings
    }

    fn matches_interpreter(&self, expected: &str) -> bool {
        match self.interpreter.as_deref() {
            Some(path) => path == expected,
            None => !self.requires_interpreter,
        }
    }

    // Shared objects usually lack PT_INTERP. Only reject positive evidence
    // of a foreign runtime: bare libc.so alone is ambiguous (e.g. musl vs Android).
    fn check_libc(&self, target: &Target) -> Result<()> {
        if !matches!(target.libc, Libc::Glibc(_)) && !self.glibc.is_empty() {
            bail!("ELF requires glibc symbol versions, incompatible with `{target}`");
        }
        if !matches!(target.libc, Libc::Android(_)) && self.is_android() {
            bail!("ELF targets Android, incompatible with `{target}`");
        }
        for lib in &self.needed {
            let foreign = match lib.as_str() {
                "libc.so.6" if target.is_hurd() || target.glibc().is_none() => "glibc",
                "libc.so.0.3" | "libpthread.so.0.3" | "libmachuser.so.1" | "libhurduser.so.0.3"
                    if !target.is_hurd() =>
                {
                    "GNU/Hurd"
                }
                "libc.so.7" if !matches!(target.libc, Libc::Bsd(Bsd::FreeBsd, ..)) => "FreeBSD",
                "libc.so.12" if !matches!(target.libc, Libc::Bsd(Bsd::NetBsd, ..)) => "NetBSD",
                "libc.so.8" if !matches!(target.libc, Libc::Bsd(Bsd::DragonFly, ..)) => "DragonFly",
                "libc.so.1" if !matches!(target.libc, Libc::Solarish(_)) => "illumos/Solaris",
                "libroot.so" if target.libc != Libc::Haiku => "Haiku",
                name if name.starts_with("libc.musl-")
                    && name.ends_with(".so.1")
                    && target.libc != Libc::Musl =>
                {
                    "musl"
                }
                _ => continue,
            };
            bail!("ELF depends on {foreign} ({lib}), incompatible with `{target}`");
        }
        Ok(())
    }

    /// Check the platform and loader, returning mandatory glibc requirements above the pin.
    pub fn check(&self, target: &Target) -> Result<Vec<&GlibcRequirement>> {
        if !supports_target(target) {
            bail!(
                "ELF audit requires a Linux, GNU/Hurd, Android, OpenHarmony, BSD, Haiku, illumos or Solaris target, not `{target}`"
            );
        }
        self.check_arch(target)?;
        if target.libc == Libc::Haiku {
            if let Some(path) = &self.interpreter {
                bail!("ELF interpreter is {path}, expected no PT_INTERP for `{target}`");
            }
        } else if self.requires_interpreter || self.interpreter.is_some() {
            let expected = match target.libc {
                Libc::Glibc(_) => cross_sysroot::glibc::ldso(target)?.to_owned(),
                Libc::Android(_) => cross_sysroot::android::linker(target).to_owned(),
                Libc::Bsd(os, ..) => cross_sysroot::bsd::ldso(os).to_owned(),
                Libc::Solarish(_) => cross_sysroot::solarish::ldso(target).to_owned(),
                _ => cross_sysroot::musl::ldso(target)?,
            };
            if !self.matches_interpreter(&expected) {
                bail!(
                    "ELF interpreter is {}, expected {expected} for `{target}`",
                    self.interpreter.as_deref().unwrap_or("missing")
                );
            }
        }
        self.check_libc(target)?;
        if let Some(GotAddend::Eager(kind)) = self.incompatible_addend(target) {
            bail!(
                "nonzero {kind} addend: unpatched glibc before 2.36 can bind the wrong address during eager binding on `{target}`"
            );
        }
        match target.libc {
            Libc::Android(pin) => {
                self.android.check(pin)?;
                self.check_android_loader(pin)?;
                Ok(Vec::new())
            }
            Libc::Glibc(pin) => Ok(self
                .glibc
                .iter()
                .filter(|r| !r.optional && r.glibc > pin)
                .collect()),
            _ => Ok(Vec::new()),
        }
    }
}

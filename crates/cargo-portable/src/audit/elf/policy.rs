//! Deployment policy applied to an already parsed ELF image.
use super::{Audit, GlibcRequirement, Libc, Target, freebsd_release, supports_target};
use anyhow::{Result, bail};
use cross_sysroot::Bsd;

impl Audit {
    /// Deployment risks that depend on runtime or application configuration.
    pub fn warnings(&self, target: &Target) -> Vec<String> {
        if self.check_arch(target).is_err() {
            return Vec::new();
        }
        match target.libc {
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
        }
    }

    fn matches_interpreter(&self, expected: &str) -> bool {
        match self.interpreter.as_deref() {
            Some(path) => path == expected,
            None => !self.requires_interpreter,
        }
    }

    /// Check the platform and loader, returning mandatory glibc requirements above the pin.
    pub fn check(&self, target: &Target) -> Result<Vec<&GlibcRequirement>> {
        if !supports_target(target) {
            bail!(
                "ELF audit requires a Linux, Android, BSD, illumos or Solaris target, not `{target}`"
            );
        }
        self.check_arch(target)?;
        if self.requires_interpreter || self.interpreter.is_some() {
            let expected = match target.libc {
                Libc::Glibc(_) => cross_sysroot::glibc::ldso(target)?.to_owned(),
                Libc::Android(_) => cross_sysroot::android::linker(target).to_owned(),
                Libc::Bsd(os, ..) => cross_sysroot::bsd::ldso(os).to_owned(),
                Libc::Solarish(_) => cross_sysroot::solarish::LDSO.to_owned(),
                _ => cross_sysroot::musl::ldso(target)?,
            };
            if !self.matches_interpreter(&expected) {
                bail!(
                    "ELF interpreter is {}, expected {expected} for `{target}`",
                    self.interpreter.as_deref().unwrap_or("missing")
                );
            }
        }
        match target.libc {
            Libc::Android(pin) => {
                if !self.glibc.is_empty() || self.needed.iter().any(|lib| lib == "libc.so.6") {
                    bail!("ELF depends on glibc, incompatible with Android `{target}`");
                }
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

//! The target model: a Rust target triple, an optional version suffix,
//! and the per-architecture facts the sysroot generator needs.

use std::fmt;
use std::str::FromStr;

use anyhow::{Context, Result, bail};

pub(crate) use crate::gnu_arch::{GCC_S, GNU_ARCHES, GnuArch, gnu_arch};

pub(crate) fn arm_or_thumb(arch: &str) -> bool {
    arch.starts_with("arm") || arch.starts_with("thumb")
}

/// A glibc version such as `2.17` or `2.2.5`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct GlibcVersion {
    pub major: u8,
    pub minor: u8,
    pub patch: u8,
}

impl GlibcVersion {
    pub const fn new(major: u8, minor: u8, patch: u8) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }
}

impl fmt::Display for GlibcVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.patch == 0 {
            write!(f, "{}.{}", self.major, self.minor)
        } else {
            write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
        }
    }
}

impl FromStr for GlibcVersion {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        let parts = s
            .split('.')
            .map(|p| p.parse::<u8>())
            .collect::<Result<Vec<_>, _>>()
            .with_context(|| format!("invalid glibc version `{s}`"))?;
        match parts[..] {
            [major, minor] => Ok(Self::new(major, minor, 0)),
            [major, minor, patch] => Ok(Self::new(major, minor, patch)),
            _ => bail!("invalid glibc version `{s}`, expected something like 2.17"),
        }
    }
}

/// Which C library (and object format) a target uses.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Libc {
    Glibc(GlibcVersion),
    /// Bionic at an explicit minimum Android API level.
    Android(u32),
    /// OpenHarmony's dynamic musl ABI, with a static LLVM unwinder.
    Ohos,
    Musl,
    Darwin,
    Mingw,
    /// `*-pc-windows-msvc`: Microsoft's Visual C++ runtime and Windows SDK,
    /// fetched from Microsoft or supplied by the user (see
    /// [`crate::msvc_sdk`]).
    Msvc,
    /// `wasm32-wasip*`: wasi-libc from rustup's self-contained files.
    Wasi,
    /// A BSD at a release (`major`, `minor`): the oldest one its binaries
    /// run on.
    Bsd(Bsd, u8, u8),
    /// Haiku R1/beta6, modern GCC ABI.
    Haiku,
    /// illumos, or Solaris 11.4, which links against illumos' libraries.
    Solarish(Solarish),
}

/// The operating systems descended from OpenSolaris.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Solarish {
    Illumos,
    Solaris,
}

/// BSD operating systems with generated ELF sysroots.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bsd {
    FreeBsd,
    NetBsd,
    OpenBsd,
    DragonFly,
}

impl Bsd {
    fn from_triple(triple: &str) -> Option<Self> {
        if triple.ends_with("-unknown-freebsd") {
            Some(Self::FreeBsd)
        } else if triple.ends_with("-unknown-netbsd") || triple.ends_with("-unknown-netbsd-eabihf")
        {
            Some(Self::NetBsd)
        } else if triple.ends_with("-unknown-openbsd") {
            Some(Self::OpenBsd)
        } else if triple == "x86_64-unknown-dragonfly" {
            Some(Self::DragonFly)
        } else {
            None
        }
    }

    /// The default baseline for a target without a version suffix.
    fn default_version(self, arch: &str) -> (u8, u8) {
        self.first_release(arch).unwrap_or(match self {
            Self::FreeBsd => (14, 0),
            Self::NetBsd => (10, 1),
            Self::OpenBsd => (8, 0),
            Self::DragonFly => (6, 4),
        })
    }

    /// The first supported release when a port starts later than its peers.
    fn first_release(self, arch: &str) -> Option<(u8, u8)> {
        (self == Self::NetBsd && arch == "riscv64gc").then_some((11, 0))
    }
}

/// Architecture spelling for Apple tool arguments, distinct from Rust triples.
pub fn apple_arch(cpu: &str) -> &str {
    if cpu == "aarch64" { "arm64" } else { cpu }
}

/// A macOS deployment version, with the same field widths as Mach-O.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MacosVersion(pub u16, pub u8, pub u8);

impl MacosVersion {
    pub(crate) fn floor(arch: &str) -> Self {
        match arch {
            "aarch64" | "universal2" => Self(11, 0, 0),
            _ => Self(10, 12, 0),
        }
    }
}

impl fmt::Display for MacosVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.0, self.1)?;
        if self.2 != 0 {
            write!(f, ".{}", self.2)?;
        }
        Ok(())
    }
}

impl FromStr for MacosVersion {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        let bad = || format!("invalid macOS version `{s}`, expected major.minor[.patch]");
        let mut parts = s.split('.');
        let (Some(major), Some(minor)) = (parts.next(), parts.next()) else {
            bail!(bad());
        };
        let patch = parts.next().unwrap_or("0");
        if parts.next().is_some() || !s.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
            bail!(bad());
        }
        Ok(Self(
            major.parse().with_context(bad)?,
            minor.parse().with_context(bad)?,
            patch.parse().with_context(bad)?,
        ))
    }
}

/// Linker used for sysroot stubs and final links without a user override.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultLinker {
    RustLld,
    Mold,
    /// GNU ld with the given BFD emulation.
    Bfd(&'static str),
}

/// A target as given to `--target`: a Rust triple with an optional version.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Target {
    /// The Rust target triple, without the version suffix.
    pub triple: String,
    pub libc: Libc,
    /// Explicit deployment pin only. Unsuffixed builds inherit the environment.
    pub macos_version: Option<MacosVersion>,
}

impl Target {
    /// Concrete mappings, independent of the installed Rust toolchain. The
    /// parser also accepts experimental triples by family suffix.
    pub fn supported_triples() -> impl Iterator<Item = &'static str> {
        GNU_ARCHES
            .iter()
            .flat_map(|a| a.rust.iter().copied())
            .chain(crate::gnu_arch::VENDOR_TARGETS.iter().map(|t| t.0))
            .chain(crate::android::TRIPLES)
            .chain(crate::ohos::TRIPLES)
            .chain([
                "x86_64-unknown-linux-musl",
                "aarch64-unknown-linux-musl",
                "aarch64_be-unknown-linux-musl",
                "arm-unknown-linux-musleabi",
                "armv5te-unknown-linux-musleabi",
                "armv7-unknown-linux-musleabi",
                "i586-unknown-linux-musl",
                "mips-unknown-linux-musl",
                "mipsel-unknown-linux-musl",
                "mips64-openwrt-linux-musl",
                "mips64-unknown-linux-muslabi64",
                "mips64el-unknown-linux-muslabi64",
                "riscv32gc-unknown-linux-musl",
                "s390x-unknown-linux-musl",
                "i686-unknown-linux-musl",
                "powerpc-unknown-linux-musl",
                "powerpc-unknown-linux-muslspe",
                "powerpc64le-unknown-linux-musl",
                "powerpc64-unknown-linux-musl",
                "riscv64gc-unknown-linux-musl",
                "loongarch64-unknown-linux-musl",
                "arm-unknown-linux-musleabihf",
                "armv7-unknown-linux-musleabihf",
                "thumbv7neon-unknown-linux-musleabihf",
                "aarch64-apple-darwin",
                "x86_64-apple-darwin",
                "x86_64-pc-windows-gnu",
                "i686-pc-windows-gnu",
                "x86_64-pc-windows-gnullvm",
                "i686-pc-windows-gnullvm",
                "aarch64-pc-windows-gnullvm",
                "x86_64-pc-windows-msvc",
                "aarch64-pc-windows-msvc",
                "arm64ec-pc-windows-msvc",
                "i686-pc-windows-msvc",
                "x86_64-unknown-freebsd",
                "aarch64-unknown-freebsd",
                "armv6-unknown-freebsd",
                "armv7-unknown-freebsd",
                "powerpc-unknown-freebsd",
                "i686-unknown-freebsd",
                "riscv64gc-unknown-freebsd",
                "powerpc64-unknown-freebsd",
                "powerpc64le-unknown-freebsd",
                "x86_64-unknown-netbsd",
                "aarch64-unknown-netbsd",
                "aarch64_be-unknown-netbsd",
                "armv6-unknown-netbsd-eabihf",
                "armv7-unknown-netbsd-eabihf",
                "mipsel-unknown-netbsd",
                "powerpc-unknown-netbsd",
                "i586-unknown-netbsd",
                "i686-unknown-netbsd",
                "riscv64gc-unknown-netbsd",
                "sparc64-unknown-netbsd",
                "x86_64-unknown-openbsd",
                "i686-unknown-openbsd",
                "aarch64-unknown-openbsd",
                "powerpc-unknown-openbsd",
                "powerpc64-unknown-openbsd",
                "riscv64gc-unknown-openbsd",
                "sparc64-unknown-openbsd",
                "x86_64-unknown-dragonfly",
                "x86_64-unknown-haiku",
                "i686-unknown-haiku",
                "x86_64-unknown-illumos",
                "aarch64-unknown-illumos",
                "x86_64-pc-solaris",
                "sparcv9-sun-solaris",
                "wasm32-wasip1",
                "wasm32-wasip2",
                "wasm32-wasip3",
                "wasm32-wasip1-threads",
            ])
    }

    /// Parse `<triple>[.<version>]`. Sanitizer runtimes need a newer glibc
    /// than the architecture's usual Rust minimum.
    pub fn parse(spec: &str) -> Result<Self> {
        // The architecture itself can contain a dot, as in thumbv8m.main.
        let arch = spec.split('-').next().unwrap();
        let (triple, version) = match spec[arch.len()..].find('.') {
            Some(i) => (&spec[..arch.len() + i], Some(&spec[arch.len() + i + 1..])),
            None => (spec, None),
        };
        let mut macos_version = None;
        let libc = if let Some(os) = Bsd::from_triple(triple) {
            if os == Bsd::DragonFly && version.is_some_and(|v| v.matches('.').count() > 1) {
                bail!("`{spec}`: use `{triple}.6.4` for the DragonFly 6.4.2 source baseline");
            }
            let (major, minor) = match version {
                Some(v) => {
                    let (a, b) = v.split_once('.').unwrap_or((v, "0"));
                    let bad = || format!("invalid OS version in `{spec}`");
                    (a.parse().with_context(bad)?, b.parse().with_context(bad)?)
                }
                None => os.default_version(arch),
            };
            if os == Bsd::DragonFly && (major, minor) != os.default_version(arch) {
                bail!("`{spec}`: only DragonFly 6.4 is supported");
            }
            if let Some((a, b)) = os.first_release(arch)
                && (major, minor) < (a, b)
            {
                bail!("`{spec}`: {triple} requires release {a}.{b} or newer");
            }
            Libc::Bsd(os, major, minor)
        } else if triple.contains("-linux-gnu") || triple.ends_with("-hurd-gnu") {
            let arch = gnu_arch(triple)?;
            let v = match version {
                Some(v) => v.parse()?,
                None if crate::glibc::is_sanitizer(triple) => crate::glibc::SANITIZER_GLIBC,
                None => arch.floor(triple),
            };
            Libc::Glibc(v)
        } else if triple.ends_with("-apple-darwin") {
            macos_version = version.map(str::parse).transpose()?;
            let floor = MacosVersion::floor(arch);
            if macos_version.is_some_and(|v| v < floor) {
                bail!("`{spec}`: {triple} requires macOS {floor} or newer");
            }
            Libc::Darwin
        } else if crate::android::TRIPLES.contains(&triple) {
            let floor = crate::android::minimum_api(arch);
            let api = version
                .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse().ok())
                .filter(|&api| api >= floor)
                .with_context(|| format!("`{spec}` requires an explicit Android minSdk of at least {floor}, e.g. `{triple}.{floor}`"))?;
            Libc::Android(api)
        } else if version.is_some() {
            bail!(
                "`{spec}`: only glibc, *-apple-darwin, Android and BSD targets take a version suffix"
            );
        } else if crate::ohos::TRIPLES.contains(&triple) {
            Libc::Ohos
        } else if triple.contains("-linux-musl") {
            Libc::Musl
        } else if triple.ends_with("-pc-windows-gnu") || triple.ends_with("-pc-windows-gnullvm") {
            if triple == "aarch64-pc-windows-gnu" {
                bail!(
                    "`{triple}` is not a Rust target; use `aarch64-pc-windows-gnullvm` or `aarch64-pc-windows-msvc`"
                );
            }
            Libc::Mingw
        } else if triple.ends_with("-pc-windows-msvc") {
            Libc::Msvc
        } else if triple.starts_with("wasm32-wasip") {
            Libc::Wasi
        } else if matches!(triple, "x86_64-unknown-haiku" | "i686-unknown-haiku") {
            Libc::Haiku
        } else if matches!(triple, "x86_64-unknown-illumos" | "aarch64-unknown-illumos") {
            Libc::Solarish(Solarish::Illumos)
        } else if matches!(triple, "x86_64-pc-solaris" | "sparcv9-sun-solaris") {
            Libc::Solarish(Solarish::Solaris)
        } else {
            bail!("unsupported target `{spec}`; see `cargo portable targets`");
        };
        Ok(Self {
            triple: triple.to_string(),
            libc,
            macos_version,
        })
    }

    pub fn arch(&self) -> &str {
        self.triple.split('-').next().unwrap()
    }

    /// The architecture without its revision or byte order, such as `arm` for
    /// `armv7` and `armeb`, or `riscv64` for `riscv64gc`.
    pub fn arch_family(&self) -> &str {
        match self.arch() {
            "i586" | "i686" => "x86",
            "sparcv9" => "sparc64",
            "arm64ec" | "aarch64_be" => "aarch64",
            a if arm_or_thumb(a) => "arm",
            "powerpc64le" => "powerpc64",
            "mipsel" | "mipsisa32r6" | "mipsisa32r6el" => "mips",
            "mips64el" | "mipsisa64r6" | "mipsisa64r6el" => "mips64",
            "riscv32gc" => "riscv32",
            "riscv64gc" | "riscv64a23" => "riscv64",
            a => a,
        }
    }

    /// Whether pointers are 64 bits wide. They are not on x32, despite its
    /// `x86_64` architecture.
    pub fn is_64_bit(&self) -> bool {
        !self.triple.ends_with("gnux32")
            && !matches!(
                self.arch_family(),
                "arm" | "x86" | "riscv32" | "mips" | "powerpc" | "sparc" | "wasm32" | "hexagon"
            )
    }

    /// GNU/Hurd uses glibc but has different headers, RPC libraries and loaders.
    pub fn is_hurd(&self) -> bool {
        self.triple.ends_with("-hurd-gnu")
    }

    pub fn glibc(&self) -> Option<GlibcVersion> {
        match self.libc {
            Libc::Glibc(v) => Some(v),
            _ => None,
        }
    }

    pub(crate) fn gnu_arch(&self) -> Result<&'static GnuArch> {
        gnu_arch(&self.triple)
    }

    /// Rust's sanitizer variants share the ordinary x86-64 GNU native ABI.
    pub(crate) fn native_triple(&self) -> &str {
        if crate::glibc::is_sanitizer(&self.triple) {
            crate::gnu_arch::X86_64.rust[0]
        } else {
            &self.triple
        }
    }

    /// The triple clang should compile for.
    pub fn clang_triple(&self) -> String {
        match self.libc {
            Libc::Android(api) => format!("{}{api}", crate::android::ndk_triple(self)),
            Libc::Darwin => {
                let arch = apple_arch(self.arch());
                format!("{arch}-apple-macosx{}", self.macos_deployment_target())
            }
            Libc::Mingw => format!("{}-w64-windows-gnu", self.arch()),
            // musl configure and Clang need the base triple plus ISA flags.
            Libc::Musl if self.arch() == "thumbv7neon" => "armv7-unknown-linux-musleabihf".into(),
            Libc::Musl if self.triple.ends_with("muslspe") => "powerpc-unknown-linux-musl".into(),
            // The OS release sets __FreeBSD__ and the like.
            Libc::Bsd(Bsd::FreeBsd, major, minor) if matches!(self.arch(), "armv6" | "armv7") => {
                format!("{}-unknown-freebsd{major}.{minor}-gnueabihf", self.arch())
            }
            Libc::Bsd(Bsd::NetBsd, major, minor) if self.triple.ends_with("-eabihf") => {
                format!("{}-unknown-netbsd{major}.{minor}-eabihf", self.arch())
            }
            Libc::Bsd(_, major, minor) => format!(
                "{}{major}.{minor}",
                self.triple.replacen("riscv64gc-", "riscv64-", 1)
            ),
            // LLVM knows illumos as Solaris; Solaris 11 is SunOS 5.11.
            Libc::Solarish(_) if self.arch() == "aarch64" => "aarch64-unknown-solaris2.11".into(),
            Libc::Solarish(_) if self.arch() == "sparcv9" => "sparcv9-sun-solaris2.11".into(),
            Libc::Solarish(_) => format!("{}-pc-solaris2.11", self.arch()),
            // Clang selects the RISC-V profile with -march.
            _ if self.arch() == "riscv32gc" => self.triple.replacen("riscv32gc-", "riscv32-", 1),
            _ if self.arch().starts_with("mipsisa") => {
                self.triple.replace("isa32r6", "").replace("isa64r6", "64")
            }
            _ if self.arch() == "riscv64a23" => self.triple.replacen(self.arch(), "riscv64", 1),
            _ if self.triple == "powerpc64-unknown-linux-gnuelfv2" => {
                "powerpc64-unknown-linux-gnu".into()
            }
            _ => crate::gnu_arch::linux_abi(self.native_triple()).replacen(
                "riscv64gc-",
                "riscv64-",
                1,
            ),
        }
    }

    /// The explicit pin, `MACOSX_DEPLOYMENT_TARGET`, or rustc's arch default.
    pub fn macos_deployment_target(&self) -> String {
        if let Some(v) = self.macos_version {
            return v.to_string();
        }
        std::env::var(crate::env_vars::MACOSX_DEPLOYMENT_TARGET)
            .unwrap_or_else(|_| MacosVersion::floor(self.arch()).to_string())
    }

    /// Parse the effective deployment target. Only the environment accepts a bare major.
    pub fn macos_deployment_version(&self) -> Result<MacosVersion> {
        let mut version = self.macos_deployment_target();
        if !version.contains('.') {
            version.push_str(".0");
        }
        version.parse()
    }

    /// The spec string without defaults filled in, used for directory names.
    pub fn spec(&self) -> String {
        if let Some(v) = self.macos_version {
            return format!("{}.{v}", self.triple);
        }
        match self.libc {
            Libc::Android(api) => format!("{}.{api}", self.triple),
            Libc::Glibc(v) => format!("{}.{v}", self.triple),
            Libc::Bsd(_, major, 0) => format!("{}.{major}", self.triple),
            Libc::Bsd(_, major, minor) => format!("{}.{major}.{minor}", self.triple),
            _ => self.triple.clone(),
        }
    }

    /// The BSD the target runs on.
    pub fn bsd(&self) -> Option<Bsd> {
        match self.libc {
            Libc::Bsd(os, ..) => Some(os),
            _ => None,
        }
    }

    /// The oldest release of the target's BSD its binaries run on.
    pub fn bsd_version(&self) -> Option<(u8, u8)> {
        match self.libc {
            Libc::Bsd(_, major, minor) => Some((major, minor)),
            _ => None,
        }
    }

    /// Whether the target is a `*-windows-gnullvm` one, which links the UCRT
    /// and libunwind as llvm-mingw does, rather than msvcrt and libgcc.
    pub fn is_gnullvm(&self) -> bool {
        self.triple.ends_with("-windows-gnullvm")
    }

    /// Whether the target is `wasm32-wasip1-threads`, which enables WASI
    /// threads, WebAssembly atomics, and shared memory.
    pub fn is_wasi_threads(&self) -> bool {
        self.triple == "wasm32-wasip1-threads"
    }

    /// Typed header-pack part when the target's C headers come from the data pack.
    pub(crate) fn header_pack_part(&self) -> Option<crate::data::PackPart> {
        use crate::data::PackPart;
        Some(match self.libc {
            Libc::Android(_) | Libc::Msvc => return None,
            Libc::Ohos => PackPart::Ohos,
            Libc::Glibc(_) if self.is_hurd() => PackPart::Hurd,
            Libc::Glibc(_) | Libc::Musl => PackPart::Linux,
            Libc::Darwin => PackPart::Darwin,
            Libc::Mingw => PackPart::Windows,
            Libc::Wasi => PackPart::Wasi,
            Libc::Bsd(Bsd::FreeBsd, ..) => PackPart::FreeBsd,
            Libc::Bsd(Bsd::NetBsd, ..) => PackPart::NetBsd,
            Libc::Bsd(Bsd::OpenBsd, ..) => PackPart::OpenBsd,
            Libc::Bsd(Bsd::DragonFly, ..) => PackPart::DragonFly,
            Libc::Solarish(_) if self.arch() == "aarch64" => PackPart::IllumosArm64,
            Libc::Haiku => PackPart::Haiku,
            Libc::Solarish(_) => PackPart::Illumos,
        })
    }

    /// The part of the header pack with the target's C headers. MSVC
    /// targets have none: their headers come with the MSVC SDK.
    pub fn pack_part(&self) -> &'static str {
        if let Some(part) = self.header_pack_part() {
            return part.as_str();
        }
        match self.libc {
            Libc::Android(_) => "android",
            Libc::Msvc => "msvc",
            _ => unreachable!(),
        }
    }

    /// Whether the target architecture uses big-endian byte ordering.
    pub fn is_big_endian(&self) -> bool {
        matches!(
            self.arch(),
            "s390x"
                | "sparc"
                | "sparc64"
                | "sparcv9"
                | "powerpc"
                | "powerpc64"
                | "aarch64_be"
                | "armeb"
                | "mips"
                | "mips64"
                | "mipsisa32r6"
                | "mipsisa64r6"
        )
    }

    /// Verify that C++ compilation is supported for this target.
    pub fn check_cxx_supported(&self) -> Result<()> {
        if self.bsd() == Some(Bsd::DragonFly) {
            bail!("C++ is not supported for {self}");
        }
        if self.is_hurd() {
            bail!("GNU/Hurd support is limited to Rust and C");
        }
        if self.libc == Libc::Haiku {
            bail!("C++ is not supported for {self}");
        }
        if matches!(self.libc, Libc::Solarish(_)) {
            bail!("C++ is not supported for {self}: libc++ supports neither illumos nor Solaris");
        }
        Ok(())
    }

    /// Whether C++ compilation is supported for this target.
    pub fn supports_cxx(&self) -> bool {
        self.check_cxx_supported().is_ok()
    }

    /// Whether `Toolchain::build_std` can compile `std` from `rust-src` when
    /// `rustup` ships no prebuilt `rust-std` component for this target.
    pub fn supports_build_std(&self) -> bool {
        Self::triple_supports_build_std(&self.triple)
    }

    pub(crate) fn triple_supports_build_std(triple: &str) -> bool {
        if !Self::supported_triples().any(|t| t == triple) {
            return false;
        }
        // Rust component names omit Android's required API suffix, so check
        // individual triples before parsing targets supported by libc family.
        matches!(
            triple,
            "riscv64-linux-android" | "aarch64-unknown-illumos" | "loongarch64-unknown-linux-ohos"
        ) || Self::parse(triple).is_ok_and(|t| {
            matches!(
                t.libc,
                Libc::Glibc(_) | Libc::Musl | Libc::Bsd(..) | Libc::Haiku
            )
        })
    }

    /// Whether `cargo portable build --sbom` can record linked ELF runtime sections.
    pub fn supports_artifact_sbom(&self) -> bool {
        !self.is_hurd()
            && matches!(self.libc, Libc::Glibc(_) | Libc::Musl)
            && self.triple != crate::musl::HEXAGON
    }

    /// COFF `/machine:` linker identifier for Windows targets.
    pub fn coff_machine(&self) -> Option<&'static str> {
        match self.arch() {
            "x86_64" => Some("x64"),
            "i686" | "i586" => Some("x86"),
            "aarch64" => Some("arm64"),
            "arm64ec" => Some("arm64ec"),
            _ => None,
        }
    }

    /// Windows targets use PE images and COFF objects with either toolchain.
    pub fn is_windows(&self) -> bool {
        matches!(self.libc, Libc::Mingw | Libc::Msvc)
    }

    /// Whether the target is an ELF platform linked with `rust-lld -flavor gnu`.
    pub fn is_elf(&self) -> bool {
        matches!(
            self.libc,
            Libc::Glibc(_)
                | Libc::Musl
                | Libc::Ohos
                | Libc::Bsd(..)
                | Libc::Haiku
                | Libc::Solarish(_)
        )
    }

    /// The target's default linker, independent of tools installed on the host.
    /// `rust-lld` rejects PowerPC64 ELFv1 objects, SPARC64 TLS relocations,
    /// and SPARC64 `R_SPARC_64` relocations in PIC/PIE objects. Neither
    /// `rust-lld` nor `mold` supports 32-bit SPARC.
    pub fn default_linker(&self) -> DefaultLinker {
        match crate::gnu_arch::linux_abi(&self.triple) {
            "powerpc64-unknown-linux-gnu"
            | "sparc64-unknown-linux-gnu"
            | "sparc64-unknown-netbsd"
            | "sparc64-unknown-openbsd"
            | "sparcv9-sun-solaris" => DefaultLinker::Mold,
            "sparc-unknown-linux-gnu" => DefaultLinker::Bfd("elf32_sparc"),
            _ => DefaultLinker::RustLld,
        }
    }

    /// Whether `rust-lld` cannot link this target and `mold` is required.
    pub fn requires_mold(&self) -> bool {
        self.default_linker() == DefaultLinker::Mold
    }

    /// GNU ld emulation when neither `rust-lld` nor `mold` supports the target.
    pub fn bfd_emulation(&self) -> Option<&'static str> {
        match self.default_linker() {
            DefaultLinker::Bfd(emulation) => Some(emulation),
            _ => None,
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.spec())
    }
}

#[cfg(test)]
mod tests;

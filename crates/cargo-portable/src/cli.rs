//! CLI argument model, usage text, and parser.

mod audit;
mod cargo;
mod options;
pub(crate) mod parse;
pub(crate) mod target;
pub(crate) mod usage;

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use anyhow::{Result, bail};
use cargo_portable::{Target, apple};

use crate::{discovery, runner};

pub(crate) use parse::parse_cli;
pub(crate) use usage::USAGE;

pub(crate) const FORTANIX_SGX: &str = "x86_64-fortanix-unknown-sgx";

pub(crate) const CARGO_COMMANDS: &[&str] = &[
    "build", "b", "check", "c", "clippy", "test", "t", "run", "r", "rustc", "doc", "install",
    "bench",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Shell {
    Sh,
    Fish,
    Powershell,
}

impl Shell {
    pub(crate) fn parse(s: &str) -> Result<Self> {
        match s {
            "sh" => Ok(Self::Sh),
            "fish" => Ok(Self::Fish),
            "powershell" | "pwsh" => Ok(Self::Powershell),
            other => bail!("unsupported shell `{other}` (expected sh, fish, or powershell)"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EnvFormat {
    Shell(Shell),
    Json,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct EnvExtras {
    pub cmake: bool,
    pub meson: bool,
    pub bindgen: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CcTarget {
    Native(Target),
    Ios(apple::Target),
    FreestandingWasm,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AuditTarget {
    Image {
        target: Target,
        explicit_version: bool,
    },
    Apple(apple::Target),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CacheCommand {
    Dir,
    List,
    Verify,
    Prune { dry_run: bool },
    Clean,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CliAction {
    UsageError,
    Help(&'static str),
    Licenses,
    Version,
    Prepare {
        targets: Vec<Target>,
        rust_only: Vec<String>,
        compiler_rt: bool,
        cxx: bool,
    },
    Cache(CacheCommand),
    #[cfg(feature = "self-update")]
    SelfUpdate {
        version: Option<String>,
        dry_run: bool,
        skip_attestation: bool,
    },
    #[cfg(feature = "embedded-clang")]
    Clang(Vec<OsString>),
    Archive(String, Vec<OsString>),
    Nm(Vec<OsString>),
    Ld(Vec<OsString>),
    Objcopy {
        strip: bool,
        args: Vec<OsString>,
    },
    Targets {
        json: bool,
    },
    Doctor {
        spec: String,
        json: bool,
        project: Option<discovery::Project>,
    },
    Sysroot {
        targets: Vec<Target>,
    },
    RuntimeSbom {
        target: Target,
        strict: bool,
    },
    ArtifactSbom {
        path: PathBuf,
        strict: bool,
    },
    Audit {
        target: Option<AuditTarget>,
        sysroot: Option<PathBuf>,
        json: bool,
        deny_absolute_rpath: bool,
        files: Vec<PathBuf>,
    },
    AuditDiff {
        previous: PathBuf,
        current: PathBuf,
        json: bool,
    },
    FetchMacosSdk {
        version: Option<String>,
        catalog_url: Option<String>,
        list: bool,
    },
    FetchMsvcSdk {
        arches: Vec<String>,
        crt_version: Option<String>,
        sdk_version: Option<String>,
        accept_license: bool,
        list: bool,
    },
    Env {
        targets: Vec<Target>,
        native_prefix: Option<PathBuf>,
        format: EnvFormat,
        extras: EnvExtras,
        manifest_path: Option<PathBuf>,
    },
    Cc {
        target: CcTarget,
        driver: cargo_portable::DriverArgs,
        cxx: bool,
    },
    CargoPassthrough {
        help: bool,
        subcommand: String,
        args: Vec<OsString>,
    },
    SgxBuild {
        rest: Vec<OsString>,
    },
    FreestandingWasm {
        subcommand: String,
        targets: Vec<String>,
        build: BuildOptions,
        manifest_path: Option<PathBuf>,
        rest: Vec<OsString>,
    },
    AppleBuild {
        target: apple::Target,
        build: BuildOptions,
        manifest_path: Option<PathBuf>,
        rest: Vec<OsString>,
        user_message_format: Option<String>,
    },
    Cargo(CargoArgs),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct BuildOptions {
    pub(crate) audit: bool,
    pub(crate) sbom: bool,
    pub(crate) isolated: bool,
    pub(crate) target_dir: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NativePrefix {
    Directory(PathBuf),
    Pixi {
        subdir: &'static str,
        name: Option<String>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CargoArgs {
    pub(crate) build: BuildOptions,
    pub(crate) subcommand: String,
    pub(crate) targets: Vec<Target>,
    pub(crate) native_prefix: Option<NativePrefix>,
    pub(crate) rest: Vec<OsString>,
    pub(crate) universal: bool,
    pub(crate) manifest_path: Option<PathBuf>,
    pub(crate) user_message_format: Option<String>,
    pub(crate) runner: Option<runner::Runner>,
}

pub(crate) fn strip_os_prefix<'a>(arg: &'a OsStr, prefix: &str) -> Option<&'a OsStr> {
    let rest = arg.as_encoded_bytes().strip_prefix(prefix.as_bytes())?;
    // SAFETY: `prefix` is valid UTF-8, so splitting immediately after it
    // preserves the OsStr encoding invariant guaranteed by `as_encoded_bytes`.
    Some(unsafe { OsStr::from_encoded_bytes_unchecked(rest) })
}

pub(crate) fn os_to_utf8(val: &OsStr, flag: &str) -> Result<String> {
    val.to_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("non-UTF-8 value for {flag}: {val:?}"))
}

pub(crate) fn cargo_configs(args: &[OsString]) -> impl Iterator<Item = &OsStr> {
    let mut it = args.iter().take_while(|a| *a != "--");
    std::iter::from_fn(move || {
        while let Some(arg) = it.next() {
            if arg == "--config" {
                return it.next().map(OsString::as_os_str);
            }
            if let Some(value) = strip_os_prefix(arg, "--config=") {
                return Some(value);
            }
        }
        None
    })
}

/// The value of a cargo flag such as `--target-dir`, in either form, before
/// any `--`.
pub(crate) fn cargo_flag_value<'a>(args: &'a [OsString], flag: &str) -> Option<&'a OsStr> {
    let mut it = args.iter().take_while(|a| *a != "--");
    let eq = format!("{flag}=");
    while let Some(a) = it.next() {
        if a == flag {
            return it.next().map(OsString::as_os_str);
        }
        if let Some(v) = strip_os_prefix(a, &eq) {
            return Some(v);
        }
    }
    None
}

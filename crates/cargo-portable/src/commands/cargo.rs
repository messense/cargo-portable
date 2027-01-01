//! Cargo subcommand execution and wrapper directory selection.

mod libclang;

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context, Result, bail};
use cargo_portable::{Setup, Target, Toolchain, UNIVERSAL2, cross_sysroot, env_vars};
use cross_sysroot::clang::Clang;
use cross_sysroot::target::DefaultLinker;

use super::rustflags::linker_in_rustflags;
use crate::build;
use crate::cargo_config::CargoConfig;
use crate::cli::{CARGO_COMMANDS, CargoArgs, NativePrefix, cargo_configs, cargo_flag_value};

pub(crate) fn cargo() -> OsString {
    // A frontend may set CARGO to this very binary.
    std::env::var_os(env_vars::CARGO)
        .filter(|exe| Path::new(exe).file_stem() != Some(OsStr::new("cargo-portable")))
        .unwrap_or_else(|| "cargo".into())
}

const CACHEDIR_TAG: &str = "\
Signature: 8a477f597d28d172789f06886806bc55
# This file is a cache directory tag created by cargo-portable.
# For information about cache directory tags see https://bford.info/cachedir/
";

/// Ensure the cargo target directory exists, writing `CACHEDIR.TAG` when we
/// create it before cargo does (cargo skips tagging an existing directory).
pub(crate) fn ensure_target_dir(dir: &Path) -> Result<()> {
    if dir.exists() {
        return Ok(());
    }
    if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    match std::fs::create_dir(dir) {
        Ok(()) => {
            let tag = dir.join("CACHEDIR.TAG");
            std::fs::write(&tag, CACHEDIR_TAG)
                .with_context(|| format!("failed to write {}", tag.display()))?;
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e).with_context(|| format!("failed to create {}", dir.display())),
    }
}

fn wrapper_root(target: &Path) -> Result<PathBuf> {
    ensure_target_dir(target)?;
    Ok(target.join("cargo-portable"))
}

/// Wrappers for builds outside any project: `cargo install` builds in a
/// temporary directory, and `env` may run from a plain shell. The wrapper
/// config records the toolchain, `SDKROOT` and the clang it runs, so each
/// combination gets its own directory: a later run with another SDK or
/// compiler would otherwise rewrite the config an earlier shell still uses.
fn cache_wrapper_root(tc: &Toolchain, clang: Option<&Clang>) -> Result<PathBuf> {
    let sdkroot = std::env::var_os(env_vars::SDKROOT);
    let key = wrapper_cache_key(&tc.sysroot, sdkroot.as_deref(), clang);
    cross_sysroot::cache::entry(&format!("wrappers/{key}"), |_| Ok(()))
}

/// A hash of everything a cached wrapper's config depends on: the Rust
/// sysroot, cargo-portable's version, `SDKROOT` (set or not) and the
/// clang executable, its version and, for zig, its builtin headers.
fn wrapper_cache_key(
    rust_sysroot: &Path,
    sdkroot: Option<&OsStr>,
    clang: Option<&Clang>,
) -> String {
    let mut id = Vec::new();
    let mut part = |tag: &str, value: Option<&[u8]>| {
        id.extend_from_slice(tag.as_bytes());
        // Distinguish an unset value from an empty one.
        if let Some(v) = value {
            id.push(b'=');
            id.extend_from_slice(v);
        }
        id.push(0);
    };
    part(
        "rust_sysroot",
        Some(rust_sysroot.as_os_str().as_encoded_bytes()),
    );
    part("version", Some(env!("CARGO_PKG_VERSION").as_bytes()));
    part("sdkroot", sdkroot.map(OsStr::as_encoded_bytes));
    part("clang", clang.map(|c| c.exe.as_os_str().as_encoded_bytes()));
    let version = clang.map(|c| c.version().unwrap_or_default());
    part("clang_version", version.as_deref().map(str::as_bytes));
    part(
        "clang_zig_builtins",
        clang
            .and_then(|c| c.zig_builtins.as_deref())
            .map(|p| p.as_os_str().as_encoded_bytes()),
    );
    cross_sysroot::cache::hash(&id)
}

/// True when `dir` or a parent holds a `Cargo.toml`, as `cargo metadata`
/// needs.
fn in_cargo_project(dir: &Path) -> bool {
    dir.ancestors().any(|d| d.join("Cargo.toml").is_file())
}

/// The wrapper directory for a `cargo install`. Cargo builds the installed
/// crate in `--target-dir`, `CARGO_TARGET_DIR`, the `--path` crate's
/// workspace or a temporary directory, never in the current project, so
/// its target directory is no place for the wrappers.
fn install_wrapper_root(
    tc: &Toolchain,
    clang: Option<&Clang>,
    rest: &[OsString],
) -> Result<PathBuf> {
    let dir = cargo_flag_value(rest, "--target-dir")
        .map(OsStr::to_os_string)
        .or_else(|| std::env::var_os(env_vars::CARGO_TARGET_DIR));
    match dir {
        Some(d) => wrapper_root(&std::path::absolute(d)?),
        None => cache_wrapper_root(tc, clang),
    }
}

pub(crate) struct CargoDirs {
    pub wrappers: PathBuf,
    /// Unset outside a project.
    pub workspace: Option<PathBuf>,
    /// Cargo's target and build directories, empty outside a project.
    pub outputs: Vec<PathBuf>,
}

impl CargoDirs {
    fn standalone(wrappers: PathBuf) -> Self {
        Self {
            wrappers,
            workspace: None,
            outputs: Vec::new(),
        }
    }
}

/// The wrapper directory and the directories `cargo metadata` reports for
/// the project in the current directory or at `manifest`.
/// A workspace may set its own target directory, so ask Cargo for it. A
/// nested workspace may have no lockfile yet, or a member may have a stale
/// one of its own. `env` also runs outside a project, with
/// `CARGO_TARGET_DIR` or else the wrappers in the cache directory.
pub(crate) fn cargo_dirs(
    tc: &Toolchain,
    clang: Option<&Clang>,
    manifest: Option<&Path>,
    standalone: bool,
    target_dir: Option<&Path>,
    args: &[OsString],
) -> Result<CargoDirs> {
    if standalone {
        if let Some(d) = std::env::var_os(env_vars::CARGO_TARGET_DIR) {
            return Ok(CargoDirs::standalone(wrapper_root(&std::path::absolute(
                d,
            )?)?));
        }
        if manifest.is_none() && !in_cargo_project(&std::env::current_dir()?) {
            return Ok(CargoDirs::standalone(cache_wrapper_root(tc, clang)?));
        }
    }
    let mut cmd = Command::new(cargo());
    cmd.args(["metadata", "--no-deps", "--format-version", "1"]);
    for value in cargo_configs(args) {
        cmd.arg("--config").arg(value);
    }
    if let Some(m) = manifest {
        cmd.arg("--manifest-path").arg(m);
    }
    // metadata has no --target-dir, but the variable has the same precedence
    // over configuration and also moves a build directory that follows it.
    let target_dir = target_dir.or_else(|| cargo_flag_value(args, "--target-dir").map(Path::new));
    if let Some(path) = target_dir {
        cmd.env(env_vars::CARGO_TARGET_DIR, path);
    }
    let out = cmd.output().context("failed to run `cargo metadata`")?;
    if !out.status.success() {
        bail!(
            "`cargo metadata` failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let metadata: serde_json::Value =
        serde_json::from_slice(&out.stdout).context("invalid `cargo metadata` JSON")?;
    let dir = |key| {
        metadata
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(PathBuf::from)
            .with_context(|| format!("`cargo metadata` printed no {key}"))
    };
    let target = dir("target_directory")?;
    // Cargo without a separate build directory does not report one.
    let build = dir("build_directory").unwrap_or_else(|_| target.clone());
    Ok(CargoDirs {
        wrappers: wrapper_root(&target)?,
        workspace: Some(dir("workspace_root")?),
        outputs: vec![target, build],
    })
}

#[derive(Debug, PartialEq, Eq)]
enum BindgenSetup {
    Skip,
    LibraryOnly,
    Bindgen,
}

fn bindgen_setup(
    workspace: Option<&Path>,
    args: &[OsString],
    needs_pack: bool,
) -> Result<BindgenSetup> {
    // Cargo can enable a dependency's optional build dependencies without
    // ever adding them to the workspace lockfile. Keep the no-download fast
    // path for plain Rust builds that don't select extra features.
    let features = args.iter().take_while(|a| *a != "--").any(|a| {
        let a = a.as_encoded_bytes();
        a == b"--all-features"
            || a == b"--features"
            || a.starts_with(b"--features=")
            || a.starts_with(b"-F")
    });
    // Native builds without pack headers should only extract the compiler
    // when the lockfile actually names a consumer of libclang.
    let unknown = if needs_pack {
        BindgenSetup::Bindgen
    } else {
        BindgenSetup::Skip
    };
    let Some(workspace) = workspace else {
        return Ok(unknown);
    };
    let lock = workspace.join("Cargo.lock");
    if !lock.try_exists()? {
        return Ok(unknown);
    }
    let text = std::fs::read_to_string(&lock)
        .with_context(|| format!("failed to read {}", lock.display()))?;
    let mut setup = if features {
        unknown
    } else {
        BindgenSetup::Skip
    };
    for line in text.lines() {
        match line.trim() {
            "name = \"bindgen\"" => return Ok(BindgenSetup::Bindgen),
            "name = \"clang-sys\"" => setup = BindgenSetup::LibraryOnly,
            _ => {}
        }
    }
    Ok(setup)
}

// rustc supplies the enclave runtime and invokes rust-lld directly.
pub(crate) fn build_sgx(rest: &[OsString], config: &CargoConfig) -> Result<ExitCode> {
    let triple = crate::cli::FORTANIX_SGX;
    let tc = config.toolchain()?;
    tc.prepare_std(triple)?;
    let status = Command::new(cargo())
        .args(["build", "--target", triple])
        .args(rest)
        .status()
        .context("failed to run cargo")?;
    if !status.success() {
        eprintln!(
            "cargo-portable: note: Fortanix SGX supports Rust only; cargo-portable provides no C sysroot or libc for enclave dependencies"
        );
    }
    Ok(cargo_portable::child_exit_code(status.code()))
}

// A warm sysroot cache skips the stub linker, but the final link still needs
// mold or GNU ld. Check before compiling dependencies unless the user supplies a path.
pub(super) fn preflight_linkers(
    tc: &Toolchain,
    targets: &[Target],
    config: &CargoConfig,
) -> Result<()> {
    for target in targets {
        let linker = match target.default_linker() {
            DefaultLinker::Mold => crate::discovery::mold_path(target),
            DefaultLinker::Bfd(emulation) => crate::discovery::bfd_path(target, emulation),
            DefaultLinker::RustLld => continue,
        };
        let Err(missing) = linker else {
            continue;
        };
        let triple = &target.triple;
        let cfgs = config.matching_cfgs(&tc.rustc, triple, &["rustflags"])?;
        let user = config.user_flags(
            triple,
            &cfgs,
            &env_vars::cargo_target_prefix(triple),
            "rustflags",
        );
        if !user.effective.flags.iter().any(|flag| {
            let flag = flag.strip_prefix("-C").unwrap_or(flag);
            flag.starts_with("linker=")
                || (flag.contains(std::path::is_separator)
                    && (flag.contains("--ld-path=") || flag.contains("-fuse-ld=")))
        }) {
            return Err(missing);
        }
    }
    Ok(())
}

pub(crate) fn run(args: CargoArgs, config: &CargoConfig) -> Result<ExitCode> {
    let CargoArgs {
        build,
        subcommand,
        targets,
        native_prefix,
        mut rest,
        universal,
        manifest_path,
        user_message_format,
        runner,
    } = args;
    let cmd = subcommand.as_str();
    if cmd == "install" {
        build::install_profile(&mut rest, &targets);
    }
    // Auditing and universal2 share Cargo's artifact stream. Echo only
    // explicitly requested JSON, leaving the default diagnostics on stderr.
    let merge = universal && matches!(cmd, "build" | "b");
    let mut c = Command::new(cargo());
    c.arg(cmd);
    // The per-slice linker wrappers need the original target for retry hints.
    if universal {
        c.env(env_vars::CARGO_PORTABLE_UNIVERSAL2, "1");
    } else {
        c.env_remove(env_vars::CARGO_PORTABLE_UNIVERSAL2);
    }
    let evidence = build.sbom.then(tempfile::tempdir).transpose()?;
    c.env_remove(env_vars::CARGO_PORTABLE_LINK_EVIDENCE);
    if let Some(dir) = &evidence {
        c.env(
            env_vars::CARGO_PORTABLE_LINK_EVIDENCE,
            dir.path().canonicalize()?,
        );
    }
    if merge || build.audit || build.sbom {
        let option = if build.sbom {
            "--sbom"
        } else if build.audit {
            "--audit"
        } else {
            UNIVERSAL2
        };
        capture_artifacts(&mut c, user_message_format.as_deref(), option)?;
    }
    let (tc, clang) = Setup::detect_with_warning(
        &targets,
        config.probe_toolchain()?,
        cargo_portable::warn_clang_fallback,
    )?;
    if matches!(
        cmd,
        "build" | "b" | "test" | "t" | "run" | "r" | "bench" | "install"
    ) {
        preflight_linkers(&tc, &targets, config)?;
    }
    let (native_prefix, pixi_subdir) = match native_prefix {
        Some(NativePrefix::Directory(path)) => (Some(path), None),
        Some(NativePrefix::Pixi { subdir, name }) => {
            let prefix = crate::pixi::install(subdir, manifest_path.as_deref(), name.as_deref())?;
            (Some(prefix), Some(subdir))
        }
        None => (None, None),
    };
    // Keep the private QEMU root alive for all of Cargo's test processes.
    let _runner_root = if let Some(runner) = runner
        && !config.has_target_setting(&tc.rustc, &targets[0].triple, "runner")?
    {
        runner.apply(&mut c, &targets[0], native_prefix.as_deref(), pixi_subdir)?
    } else {
        None
    };
    let CargoDirs {
        wrappers: root,
        workspace,
        mut outputs,
    } = if cmd == "install" {
        CargoDirs::standalone(install_wrapper_root(&tc, clang.as_ref(), &rest)?)
    } else {
        cargo_dirs(
            &tc,
            clang.as_ref(),
            manifest_path.as_deref(),
            false,
            build.target_dir.as_deref(),
            &rest,
        )?
    };
    let mut s = Setup::prepare_resolved(&tc, &targets, &root, native_prefix.as_deref(), clang)?;
    for warning in s.warnings() {
        eprintln!("cargo-portable: {warning}");
    }
    // Even on the host triple, Linux C code uses the pack's libc headers.
    let use_pack = |t: &Target| {
        t.triple != tc.host
            || matches!(
                t.libc,
                cross_sysroot::Libc::Glibc(_) | cross_sysroot::Libc::Musl
            )
    };
    match std::env::var_os(env_vars::CARGO_PORTABLE_BINDGEN) {
        Some(v) => {
            if env_vars::parse_flag(Some(&v)) {
                s.env.extend(s.bindgen_env_with(|key| config.has_env(key))?);
            }
        }
        None => {
            let needs_pack = targets.iter().any(use_pack);
            let setup = bindgen_setup(workspace.as_deref(), &rest, needs_pack)?;
            if setup != BindgenSetup::Skip {
                // Direct clang-sys users don't receive bindgen's -isysroot.
                // Let them find Xcode's SDK-aware driver on native macOS.
                let keep_driver =
                    cfg!(target_os = "macos") && !needs_pack && setup == BindgenSetup::LibraryOnly;
                let library = s
                    .libclang_env(
                        |key| config.has_env(key) || (keep_driver && key == env_vars::CLANG_PATH),
                        || workspace.is_some() && libclang::uses_runtime(cmd, &targets, &rest),
                    )
                    .unwrap_or_else(|e| {
                        eprintln!("cargo-portable: warning: skipping bundled libclang: {e:#}");
                        Vec::new()
                    });
                if setup == BindgenSetup::Bindgen {
                    for flags in s.bindgen_flags(use_pack, !library.is_empty()) {
                        match flags {
                            Ok((key, value)) => {
                                c.env(key, value);
                            }
                            Err(e) => eprintln!(
                                "cargo-portable: warning: skipping bindgen header flags: {e:#}"
                            ),
                        }
                    }
                }
                c.envs(library);
            }
        }
    }
    for target in &targets {
        if !build.audit
            && let Some(warning) = cross_sysroot::glibc::sanitizer_warning(target)
        {
            eprintln!("cargo-portable: warning: {warning}");
        }
        if config.has_target_setting(&tc.rustc, &target.triple, "linker")? {
            eprintln!(
                "cargo-portable: warning: overriding the configured linker for {} with the cargo-portable wrapper to link against the target sysroot",
                target.triple
            );
        }
    }
    let overrides = linker_in_rustflags(&tc, &s.rust_targets, config, cmd, &rest, &mut s.env)?;
    let end = rest.iter().position(|s| s == "--").unwrap_or(rest.len());
    rest.splice(end..end, overrides);

    let isolated = build
        .isolated
        .then(|| build::isolated_dir(&root, &targets))
        .transpose()?;
    if let Some(dir) = &isolated {
        outputs = vec![dir.clone()];
    }
    target_args(
        &mut c,
        cmd,
        targets.iter().map(|t| t.triple.as_str()),
        &rest,
        isolated.as_deref(),
    )?;
    s.apply(&mut c);
    let mut artifacts = build::Artifacts::new(&outputs, targets.iter().map(|t| t.triple.as_str()));
    let status = run_with_artifacts(c, user_message_format.is_some(), &mut artifacts)?;
    // Configure scripts can bury the wrapper's stderr in config.log. Check
    // headers only on failure so pure Rust builds still work with a cold cache.
    if !status.success()
        && env_vars::is_offline()
        && targets.iter().any(use_pack)
        && let Some(Err(err)) = s.bindgen_flags(use_pack, false).find(Result::is_err)
    {
        eprintln!("cargo-portable: note: if this build needs native headers: {err:#}");
    }
    if status.success() && merge {
        artifacts.merge_universal2()?;
    }
    if status.success()
        && let Some(dir) = evidence
    {
        super::sbom::artifact::write(&tc, &targets, &artifacts, dir.path())?;
    }
    if status.success() && build.audit {
        artifacts.audit(&targets, merge)?;
    }
    Ok(cargo_portable::child_exit_code(status.code()))
}

pub(crate) fn target_args<'a>(
    c: &mut Command,
    cmd: &str,
    targets: impl Iterator<Item = &'a str>,
    rest: &[OsString],
    isolated: Option<&Path>,
) -> Result<()> {
    // A subcommand cargo installs, such as `nextest run`, takes `--target`
    // only after its own subcommand words.
    let at = if CARGO_COMMANDS.contains(&cmd) {
        0
    } else {
        external_words(rest)
    };
    c.args(&rest[..at]);
    for triple in targets {
        c.args(["--target", triple]);
    }
    if let Some(dir) = isolated {
        c.arg("--target-dir").arg(dir);
        build_dir_args(c, dir, &rest[at..])?;
    } else {
        c.args(&rest[at..]);
    }
    Ok(())
}

// A command-line build.build-dir overrides the environment. Keep OUT_DIR and
// fingerprints under the deployment pin even when a config file sets it.
pub(crate) fn build_dir_args(cmd: &mut Command, dir: &Path, args: &[OsString]) -> Result<()> {
    cmd.env(env_vars::CARGO_BUILD_BUILD_DIR, dir);
    let end = args.iter().position(|s| s == "--").unwrap_or(args.len());
    cmd.args(&args[..end]);
    if cargo_configs(args).next().is_some() {
        cmd.arg("--config")
            .arg(format!("build.build-dir={}", serde_json::to_string(dir)?));
    }
    cmd.args(&args[end..]);
    Ok(())
}

pub(crate) fn capture_artifacts(c: &mut Command, format: Option<&str>, option: &str) -> Result<()> {
    if format.is_some_and(|f| !f.split(',').all(|v| v == "json" || v.starts_with("json-"))) {
        bail!("{option} needs a JSON --message-format, or none");
    }
    if format.is_none() {
        c.arg("--message-format=json-render-diagnostics");
    }
    c.stdout(Stdio::piped());
    Ok(())
}

pub(crate) fn run_with_artifacts(
    mut c: Command,
    echo: bool,
    artifacts: &mut build::Artifacts,
) -> Result<std::process::ExitStatus> {
    let mut child = c.spawn().context("failed to run cargo")?;
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines() {
            let line = line?;
            if echo {
                println!("{line}");
            }
            artifacts.record(&line);
        }
    }
    child.wait().context("failed to run cargo")
}

/// The leading words of an installed subcommand's arguments, such as `run`
/// in `nextest run --release`, which name its own subcommand.
pub(crate) fn external_words(rest: &[OsString]) -> usize {
    rest.iter()
        .take_while(|a| !a.as_encoded_bytes().starts_with(b"-"))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn ensure_target_dir_writes_cachedir_tag_only_when_creating() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();

        // Fresh target dir (with missing parents) gets CACHEDIR.TAG.
        let fresh = base.join("nested/target");
        ensure_target_dir(&fresh).unwrap();
        assert_eq!(
            std::fs::read_to_string(fresh.join("CACHEDIR.TAG")).unwrap(),
            CACHEDIR_TAG
        );

        // Pre-existing dir without CACHEDIR.TAG is left untouched, matching cargo.
        let existing = base.join("existing");
        std::fs::create_dir_all(&existing).unwrap();
        ensure_target_dir(&existing).unwrap();
        assert!(!existing.join("CACHEDIR.TAG").exists());

        // Existing CACHEDIR.TAG is not overwritten.
        let custom = "Signature: 8a477f597d28d172789f06886806bc55\n# custom\n";
        std::fs::write(existing.join("CACHEDIR.TAG"), custom).unwrap();
        ensure_target_dir(&existing).unwrap();
        assert_eq!(
            std::fs::read_to_string(existing.join("CACHEDIR.TAG")).unwrap(),
            custom
        );
    }

    #[test]
    fn wrapper_cache_key_separates_sdks_and_compilers() {
        let rust = Path::new("/rust");
        let clang = |exe: &str, version: &str| {
            Some(Clang::from_parts(exe.into(), None, Some(version.into())))
        };
        let key = |sdk: Option<&str>, c: Option<Clang>| {
            wrapper_cache_key(rust, sdk.map(OsStr::new), c.as_ref())
        };
        let base = key(
            Some("/sdk/A"),
            clang("/usr/bin/clang", "clang version 20.1.0"),
        );
        assert_eq!(
            base,
            key(
                Some("/sdk/A"),
                clang("/usr/bin/clang", "clang version 20.1.0")
            )
        );
        let others = [
            key(
                Some("/sdk/B"),
                clang("/usr/bin/clang", "clang version 20.1.0"),
            ),
            key(None, clang("/usr/bin/clang", "clang version 20.1.0")),
            key(Some(""), clang("/usr/bin/clang", "clang version 20.1.0")),
            key(
                Some("/sdk/A"),
                clang("/opt/clang/bin/clang", "clang version 20.1.0"),
            ),
            key(
                Some("/sdk/A"),
                clang("/usr/bin/clang", "clang version 21.1.0"),
            ),
            key(Some("/sdk/A"), None),
            wrapper_cache_key(
                Path::new("/other-rust"),
                Some(OsStr::new("/sdk/A")),
                clang("/usr/bin/clang", "clang version 20.1.0").as_ref(),
            ),
        ];
        for (i, other) in others.iter().enumerate() {
            assert_ne!(&base, other, "case {i}");
        }
        assert_ne!(others[1], others[2], "unset and empty SDKROOT");
        let zig = |headers: &str| {
            wrapper_cache_key(
                rust,
                None,
                Some(&Clang::from_parts(
                    "zig".into(),
                    Some(headers.into()),
                    Some("20".into()),
                )),
            )
        };
        assert_ne!(zig("headers"), zig("other"));
        // Cached wrapper paths depend on the original tagged byte order.
        let legacy = concat!(
            "rust_sysroot=/rust\0version=",
            env!("CARGO_PKG_VERSION"),
            "\0sdkroot\0clang=zig\0clang_version=20\0clang_zig_builtins=headers\0"
        );
        assert_eq!(
            zig("headers"),
            cross_sysroot::cache::hash(legacy.as_bytes())
        );
    }

    #[test]
    fn features_can_enable_bindgen_outside_the_lockfile() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        use BindgenSetup::*;
        let check = |args: &[&str]| bindgen_setup(Some(dir), &os(args), true).unwrap();
        let native = |args: &[&str]| bindgen_setup(Some(dir), &os(args), false).unwrap();
        assert_eq!(check(&[]), Bindgen);
        assert_eq!(native(&[]), Skip);
        std::fs::write(dir.join("Cargo.lock"), "version = 4\n").unwrap();
        assert_eq!(native(&["--all-features"]), Skip);
        assert_eq!(native(&["-Ffoo"]), Skip);
        assert_eq!(check(&[]), Skip);
        assert_eq!(check(&["--", "--features", "foo"]), Skip);
        assert_eq!(check(&["--features", "aws-lc-rs/bindgen"]), Bindgen);
        assert_eq!(check(&["--features=foo"]), Bindgen);
        assert_eq!(check(&["-F", "foo"]), Bindgen);
        assert_eq!(check(&["-Ffoo"]), Bindgen);
        assert_eq!(check(&["--all-features"]), Bindgen);
        std::fs::write(dir.join("Cargo.lock"), "name = \"clang-sys\"\n").unwrap();
        assert_eq!(check(&[]), LibraryOnly);
        assert_eq!(check(&["--all-features"]), LibraryOnly);
        assert_eq!(native(&["--features=foo"]), LibraryOnly);
        std::fs::write(
            dir.join("Cargo.lock"),
            "name = \"clang-sys\"\nname = \"bindgen\"\n",
        )
        .unwrap();
        assert_eq!(check(&[]), Bindgen);
        assert_eq!(native(&[]), Bindgen);
    }

    #[test]
    fn finds_cargo_projects_in_parent_directories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let nested = root.join("crate/src");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(root.join("crate/Cargo.toml"), "").unwrap();
        assert!(in_cargo_project(&nested));
        assert!(in_cargo_project(&root.join("crate")));
    }

    #[test]
    fn env_flag_parses_truthy_and_falsy_values() {
        for truthy in ["1", "true", "TRUE", "True", "yes", "YES", " Yes "] {
            assert!(env_vars::parse_flag(Some(OsStr::new(truthy))), "{truthy:?}");
        }
        assert!(!env_vars::parse_flag(None));
        for falsy in ["", " ", "0", "false", "FALSE", "no", "NO", "2", "on"] {
            assert!(!env_vars::parse_flag(Some(OsStr::new(falsy))), "{falsy:?}");
        }
    }
}

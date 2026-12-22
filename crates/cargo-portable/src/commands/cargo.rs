//! Cargo subcommand execution, wrapper directory selection, and rustflags orchestration.

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context, Result, bail};
use cargo_portable::{Setup, Target, Toolchain, UNIVERSAL2, cross_sysroot, env_vars};
use cross_sysroot::clang::Clang;

use crate::build;
use crate::cargo_config::{self, CargoConfig};
use crate::cli::{CARGO_COMMANDS, CargoArgs, cargo_configs, cargo_flag_value};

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
    let clang = clang.map(|c| {
        (
            c.exe.as_path(),
            c.zig_builtins.as_deref(),
            c.version().unwrap_or_default(),
        )
    });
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
    clang: Option<(&Path, Option<&Path>, String)>,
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
    let (exe, zig, version) = match &clang {
        Some((exe, zig, version)) => (Some(*exe), *zig, Some(version.as_str())),
        None => (None, None, None),
    };
    part("clang", exe.map(|p| p.as_os_str().as_encoded_bytes()));
    part("clang_version", version.map(str::as_bytes));
    part(
        "clang_zig_builtins",
        zig.map(|p| p.as_os_str().as_encoded_bytes()),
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

/// The wrapper directory and the workspace root, which `cargo metadata`
/// reports for the project in the current directory or at `manifest`.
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
) -> Result<(PathBuf, Option<PathBuf>)> {
    if standalone {
        if let Some(d) = std::env::var_os(env_vars::CARGO_TARGET_DIR) {
            return Ok((wrapper_root(&std::path::absolute(d)?)?, None));
        }
        if manifest.is_none() && !in_cargo_project(&std::env::current_dir()?) {
            return Ok((cache_wrapper_root(tc, clang)?, None));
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
    let target_dir = target_dir.or_else(|| cargo_flag_value(args, "--target-dir").map(Path::new));
    let base = match target_dir {
        Some(path) => std::path::absolute(path)?,
        None => dir("target_directory")?,
    };
    Ok((wrapper_root(&base)?, Some(dir("workspace_root")?)))
}

fn may_use_bindgen(workspace: Option<&Path>, args: &[OsString]) -> Result<bool> {
    // Cargo can enable a dependency's optional build dependencies without
    // ever adding them to the workspace lockfile. Keep the no-download fast
    // path for plain Rust builds that don't select extra features.
    if args.iter().take_while(|a| *a != "--").any(|a| {
        let a = a.as_encoded_bytes();
        a == b"--all-features"
            || a == b"--features"
            || a.starts_with(b"--features=")
            || a.starts_with(b"-F")
    }) {
        return Ok(true);
    }
    let Some(workspace) = workspace else {
        return Ok(true);
    };
    let lock = workspace.join("Cargo.lock");
    if !lock.try_exists()? {
        return Ok(true);
    }
    let text = std::fs::read_to_string(&lock)
        .with_context(|| format!("failed to read {}", lock.display()))?;
    Ok(text.lines().any(|l| l.trim() == "name = \"bindgen\""))
}

// rustc supplies the enclave runtime and invokes rust-lld directly.
pub(crate) fn build_sgx(rest: &[OsString], config: &CargoConfig) -> Result<ExitCode> {
    let triple = crate::cli::FORTANIX_SGX;
    let tc = Toolchain::probe_compiler(config.rustc()?)?.into_toolchain();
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
        let missing = if target.requires_mold() {
            crate::discovery::mold_path(target).err()
        } else if let Some(emulation) = target.bfd_emulation() {
            crate::discovery::bfd_path(target, emulation).err()
        } else {
            None
        };
        let Some(missing) = missing else {
            continue;
        };
        let triple = &target.triple;
        let cfgs = config.matching_cfgs(&tc.rustc, triple, &["rustflags"])?;
        let user = config.user_flags(triple, &cfgs, &target_prefix(triple), "rustflags");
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
    if merge || build.audit {
        let option = if build.audit { "--audit" } else { UNIVERSAL2 };
        capture_artifacts(&mut c, user_message_format.as_deref(), option)?;
    }
    let (tc, clang) =
        Setup::detect_with_probe(&targets, Toolchain::probe_compiler(config.rustc()?)?)?;
    if matches!(
        cmd,
        "build" | "b" | "test" | "t" | "run" | "r" | "bench" | "install"
    ) {
        preflight_linkers(&tc, &targets, config)?;
    }
    if let Some(runner) = runner
        && !config.has_target_setting(&tc.rustc, &targets[0].triple, "runner")?
    {
        runner.apply(&mut c, &targets[0])?;
    }
    let (root, workspace) = if cmd == "install" {
        (install_wrapper_root(&tc, clang.as_ref(), &rest)?, None)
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
                s.env.extend(s.bindgen_env()?);
            }
        }
        None if targets.iter().any(use_pack) && may_use_bindgen(workspace.as_deref(), &rest)? => {
            let skip = targets
                .iter()
                .find(|t| !use_pack(t))
                .map(|t| format!("BINDGEN_EXTRA_CLANG_ARGS_{}", t.triple.replace('-', "_")));
            match s.bindgen_env() {
                Ok(vars) => s
                    .env
                    .extend(vars.into_iter().filter(|(k, _)| Some(k) != skip.as_ref())),
                Err(e) => {
                    eprintln!("cargo-portable: warning: skipping bindgen header flags: {e:#}")
                }
            }
        }
        None => {}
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
    let overrides = linker_in_rustflags(&tc, &targets, config, cmd, &rest, &mut s.env)?;
    let end = rest.iter().position(|s| s == "--").unwrap_or(rest.len());
    rest.splice(end..end, overrides);

    let isolated = build
        .isolated
        .then(|| build::isolated_dir(&root, &targets))
        .transpose()?;
    target_args(
        &mut c,
        cmd,
        targets.iter().map(|t| t.triple.as_str()),
        &rest,
        isolated.as_deref(),
    )?;
    s.apply(&mut c);
    let (status, mut artifacts) = run_with_artifacts(c, user_message_format.is_some())?;
    // Configure scripts can bury the wrapper's stderr in config.log. Check
    // headers only on failure so pure Rust builds still work with a cold cache.
    if !status.success()
        && env_vars::parse_flag(std::env::var_os(env_vars::CARGO_NET_OFFLINE).as_deref())
        && targets.iter().any(use_pack)
        && let Err(err) = s.bindgen_env()
    {
        eprintln!("cargo-portable: note: if this build needs native headers: {err:#}");
    }
    if status.success() && merge {
        artifacts.merge_universal2()?;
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
    cmd.env("CARGO_BUILD_BUILD_DIR", dir);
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
) -> Result<(std::process::ExitStatus, build::Artifacts)> {
    let mut child = c.spawn().context("failed to run cargo")?;
    let mut artifacts = build::Artifacts::default();
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines() {
            let line = line?;
            if echo {
                println!("{line}");
            }
            artifacts.record(&line);
        }
    }
    let status = child.wait().context("failed to run cargo")?;
    Ok((status, artifacts))
}

/// The leading words of an installed subcommand's arguments, such as `run`
/// in `nextest run --release`, which name its own subcommand.
pub(crate) fn external_words(rest: &[OsString]) -> usize {
    rest.iter()
        .take_while(|a| !a.as_encoded_bytes().starts_with(b"-"))
        .count()
}

pub(crate) fn target_prefix(triple: &str) -> String {
    format!(
        "CARGO_TARGET_{}",
        triple.to_uppercase().replace(['-', '.'], "_")
    )
}

// Global flags mask target flags. Keep their precedence and argument boundaries
// by giving rustc one sysroot with a rustlib directory for each requested ABI.
pub(super) fn multi_target_sysroot(
    tc: &Toolchain,
    targets: &[Target],
    env: &[(String, String)],
) -> Result<Option<PathBuf>> {
    use cross_sysroot::cache;
    if !env.iter().any(|(k, _)| k.ends_with("_RUSTFLAGS")) {
        return Ok(None);
    }
    let mut dirs = Vec::new();
    for t in targets {
        let key = format!("{}_RUSTFLAGS", target_prefix(&t.triple));
        let root = env
            .iter()
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| v.strip_prefix("--sysroot="))
            .map(Path::new)
            .unwrap_or(&tc.sysroot);
        dirs.push(root.join("lib/rustlib").join(&t.triple));
    }
    dirs.sort();
    dirs.dedup();
    let key = cache::hash(format!("{dirs:?}").as_bytes());
    let root = cache::entry(&format!("rust-std/multi-{key}"), |out| {
        let lib = out.join("lib/rustlib");
        std::fs::create_dir_all(&lib)?;
        for dir in &dirs {
            let dest = lib.join(dir.file_name().unwrap());
            #[cfg(unix)]
            std::os::unix::fs::symlink(dir, dest)?;
            #[cfg(windows)]
            std::os::windows::fs::symlink_dir(dir, dest)?;
        }
        Ok(())
    })?;
    Ok(Some(root))
}

/// `-Lall=` for the profile runtime when `flags` instrument a target whose
/// standard library lacks one and don't already search it, as after
/// `cargo portable env`. `sysroot` is the target's `--sysroot=` flag, if any.
pub(crate) fn profiler_flag(
    tc: &Toolchain,
    t: &Target,
    sysroot: Option<&str>,
    forwarded: &[OsString],
    flags: &[String],
) -> Result<Option<String>> {
    // Cargo passes `rustc -- ...` before configured rustflags on the final crate.
    let args = forwarded
        .iter()
        .filter_map(|a| a.to_str())
        .chain(flags.iter().map(String::as_str));
    if !cross_sysroot::profiler::requested(args) {
        return Ok(None);
    }
    let root = sysroot
        .and_then(|s| s.strip_prefix("--sysroot="))
        .map_or(tc.sysroot.as_path(), Path::new);
    Ok(cross_sysroot::profiler::prepare(tc, root, t)?
        // rustc looks the runtime up as a direct dependency of each
        // instrumented crate and, through every instrumented dependency it
        // loads, as a transitive one; `crate=` covers only the first.
        .map(|dir| format!("-Lall={}", dir.display()))
        .filter(|flag| !flags.contains(flag)))
}

pub(crate) fn has_sysroot(flags: &cargo_config2::Flags) -> bool {
    flags
        .flags
        .iter()
        .any(|f| f == "--sysroot" || f.starts_with("--sysroot="))
}

/// Cargo applies `target.<host triple>.linker` to build scripts and proc
/// macros as well (`target-applies-to-host` is unstable), so building for
/// the host triple and then for another target rebuilds every host artifact
/// and reruns every build script. With `--target`, rustflags reach only
/// target artifacts and key their build script OUT_DIRs. This also keeps
/// CMake from reconfiguring a previous compiler's build tree and losing
/// its cross settings. Global flags mask per-target flags in multi builds.
fn linker_in_rustflags(
    tc: &Toolchain,
    targets: &[Target],
    config: &CargoConfig,
    cmd: &str,
    rest: &[OsString],
    env: &mut Vec<(String, String)>,
) -> Result<Vec<OsString>> {
    let mut overrides = Vec::new();
    let test = matches!(cmd, "test" | "t");
    let multi = targets.len() > 1;
    let docs = test || cmd == "doc";
    let forwarded = if cmd == "rustc" {
        rest.splitn(2, |a| a == "--").nth(1).unwrap_or_default()
    } else {
        &[]
    };
    let mut global_rust = cargo_config::global_flags("RUSTFLAGS").filter(|_| multi);
    let mut global_doc = cargo_config::global_flags("RUSTDOCFLAGS").filter(|_| multi && docs);
    if global_rust.is_some() || global_doc.is_some() {
        let root = multi_target_sysroot(tc, targets, env)?;
        let mut runtimes = Vec::new();
        if let Some(flags) = &global_rust {
            for t in targets {
                let key = format!("{}_RUSTFLAGS", target_prefix(&t.triple));
                let sysroot = env.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str());
                runtimes.extend(profiler_flag(tc, t, sysroot, forwarded, &flags.flags)?);
            }
        }
        for (key, flags) in [
            ("RUSTFLAGS", &mut global_rust),
            ("RUSTDOCFLAGS", &mut global_doc),
        ] {
            let Some(flags) = flags else { continue };
            let sysroot = root.as_ref().filter(|_| !has_sysroot(flags));
            let runtimes = if key == "RUSTFLAGS" {
                &runtimes[..]
            } else {
                &[]
            };
            if sysroot.is_none() && runtimes.is_empty() {
                continue;
            }
            flags
                .flags
                .extend(sysroot.map(|root| format!("--sysroot={}", root.display())));
            flags.flags.extend_from_slice(runtimes);
            env.push((format!("CARGO_ENCODED_{key}"), flags.encode()?));
        }
        if global_rust.is_some() && (root.is_none() || global_doc.is_some() || !docs) {
            return Ok(overrides);
        }
    }
    for t in targets {
        let prefix = target_prefix(&t.triple);
        let key = format!("{prefix}_LINKER");
        let target_key = format!("{prefix}_RUSTFLAGS");
        let sysroot = env
            .iter()
            .find(|(k, _)| *k == target_key)
            .map(|(_, v)| v.clone());
        let cfgs = config.matching_cfgs(&tc.rustc, &t.triple, &["rustflags", "rustdocflags"])?;
        let mut user = config.user_flags(&t.triple, &cfgs, &prefix, "rustflags");
        let mut runtime =
            profiler_flag(tc, t, sysroot.as_deref(), forwarded, &user.effective.flags)?;
        // Cargo splits target environment variables on spaces without quoting.
        // Scope generated paths to this triple even when the linker must
        // stay in CARGO_TARGET_*_LINKER or the user supplies a linker.
        let sysroot =
            if multi && (runtime.is_some() || sysroot.as_ref().is_some_and(|s| s.contains(' '))) {
                env.retain(|(k, _)| *k != target_key);
                let mut add = |kind: &str, flags: &[String]| -> Result<()> {
                    overrides.push("--config".into());
                    overrides.push(
                        format!(
                            "target.\"{}\".{kind}={}",
                            t.triple,
                            serde_json::to_string(flags)?
                        )
                        .into(),
                    );
                    Ok(())
                };
                if global_rust.is_none() {
                    let mut generated = Vec::new();
                    if !has_sysroot(&user.effective) {
                        generated.extend(sysroot.clone());
                    }
                    generated.extend(runtime.take());
                    if !generated.is_empty() {
                        generated.extend(user.take_build_flags());
                        add("rustflags", &generated)?;
                    }
                }
                if docs
                    && let Some(root) = &sysroot
                    && global_doc.is_none()
                {
                    let mut doc = config.user_flags(&t.triple, &cfgs, &prefix, "rustdocflags");
                    if !has_sysroot(&doc.effective) {
                        let mut generated = vec![root.clone()];
                        generated.extend(doc.take_build_flags());
                        add("rustdocflags", &generated)?;
                    }
                }
                None
            } else {
                sysroot
            };
        let Some((name, linker)) = env.iter_mut().find(|(k, _)| *k == key) else {
            continue;
        };
        let Some(user) = user.for_linker(multi) else {
            continue;
        };
        let mut flags = cargo_config2::Flags::from(vec![format!("-Clinker={linker}")]);
        // Rustdoc doesn't read RUSTFLAGS. Doctests need the linker too.
        let doc = if global_doc.is_none() && (test || (cmd == "doc" && sysroot.is_some())) {
            let Some(user) = config
                .user_flags(&t.triple, &cfgs, &prefix, "rustdocflags")
                .for_linker(multi)
            else {
                continue;
            };
            let mut doc = if test {
                flags.clone()
            } else {
                cargo_config2::Flags::default()
            };
            if !has_sysroot(&user) {
                doc.flags.extend(sysroot.clone());
            }
            doc.flags.extend(user.flags);
            Some(doc)
        } else {
            None
        };
        // An environment from `cargo portable env` already has the sysroot,
        // and rustc rejects a second one.
        if !has_sysroot(&user) {
            flags.flags.extend(sysroot);
        }
        flags.flags.extend(runtime);
        flags.flags.extend(user.flags);
        if multi {
            // Unlike encoded flags, target variables cannot quote paths with spaces.
            let Ok(doc) = doc.map(|d| d.encode_space_separated()).transpose() else {
                continue;
            };
            if global_rust.is_none() {
                let Ok(value) = flags.encode_space_separated() else {
                    continue;
                };
                *name = target_key.clone();
                *linker = value;
                env.retain(|(k, v)| *k != target_key || !v.starts_with("--sysroot="));
            }
            if let Some(doc) = doc {
                env.push((format!("{prefix}_RUSTDOCFLAGS"), doc));
            }
        } else {
            *name = env_vars::CARGO_ENCODED_RUSTFLAGS.into();
            *linker = flags.encode()?;
            if let Some(doc) = doc {
                env.push(("CARGO_ENCODED_RUSTDOCFLAGS".into(), doc.encode()?));
            }
        }
    }
    Ok(overrides)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    fn json_string_field(json: &str, key: &str) -> Option<String> {
        serde_json::from_str::<serde_json::Value>(json)
            .ok()?
            .get(key)?
            .as_str()
            .map(str::to_owned)
    }

    #[test]
    fn ensure_target_dir_writes_cachedir_tag_only_when_creating() {
        let base = std::env::temp_dir().join(format!("cp-cachedir-tag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);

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

        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn reads_cargo_metadata_target_dir() {
        let json = r#"{"packages":[],"target_directory":"C:\\work\\t \"x\"\u00e9","version":1}"#;
        assert_eq!(
            json_string_field(json, "target_directory").unwrap(),
            "C:\\work\\t \"x\"é"
        );
        // A package's metadata may use the key; only the top level counts.
        let json = r#"{"packages":[{"metadata":{"target_directory":"/wrong"}}],"target_directory":"/a\r\ud83d\ude00","version":1}"#;
        assert_eq!(
            json_string_field(json, "target_directory").unwrap(),
            "/a\r😀"
        );
    }

    #[test]
    fn wrapper_cache_key_separates_sdks_and_compilers() {
        let rust = Path::new("/rust");
        let clang = |exe: &'static str, version: &str| {
            Some((Path::new(exe), None::<&Path>, version.to_string()))
        };
        let key = |sdk: Option<&str>, c| wrapper_cache_key(rust, sdk.map(OsStr::new), c);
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
                clang("/usr/bin/clang", "clang version 20.1.0"),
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
                Some((Path::new("zig"), Some(Path::new(headers)), "20".into())),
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
        let dir = std::env::temp_dir().join(format!("cargo-portable-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Cargo.lock"), "version = 4\n").unwrap();
        let check = |args: &[&str]| may_use_bindgen(Some(&dir), &os(args)).unwrap();
        assert!(!check(&[]));
        assert!(!check(&["--", "--features", "foo"]));
        assert!(check(&["--features", "aws-lc-rs/bindgen"]));
        assert!(check(&["--features=foo"]));
        assert!(check(&["-F", "foo"]));
        assert!(check(&["-Ffoo"]));
        assert!(check(&["--all-features"]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn finds_cargo_projects_in_parent_directories() {
        let root =
            std::env::temp_dir().join(format!("cargo-portable-project-{}", std::process::id()));
        let nested = root.join("crate/src");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(root.join("crate/Cargo.toml"), "").unwrap();
        assert!(in_cargo_project(&nested));
        assert!(in_cargo_project(&root.join("crate")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn linker_in_rustflags_keys_host_and_cross_builds() {
        let host = "x86_64-unknown-linux-gnu";
        let tc = Toolchain {
            rustc: PathBuf::from("rustc"),
            sysroot: PathBuf::from("/rust"),
            target_root: None,
            host: host.into(),
            release: "1.100.0".into(),
            commit_date: None,
        };
        let target = Target::parse(host).unwrap();
        let mut env = vec![(
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER".into(),
            "/wrap/cc".into(),
        )];
        linker_in_rustflags(
            &tc,
            &[target],
            &CargoConfig::default(),
            "build",
            &[],
            &mut env,
        )
        .unwrap();
        assert!(
            !env.iter()
                .any(|(k, _)| k == "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER")
        );
        let rf = env
            .iter()
            .find_map(|(k, v)| (k == "CARGO_ENCODED_RUSTFLAGS").then_some(v.as_str()))
            .unwrap();
        let parts: Vec<&str> = rf.split('\x1f').collect();
        assert_eq!(parts[0], "-Clinker=/wrap/cc");
        // Cross builds also need the wrapper path in the OUT_DIR fingerprint.
        let cross = Target::parse("aarch64-unknown-linux-gnu").unwrap();
        let mut env = vec![(
            "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER".into(),
            "/cross/cc".into(),
        )];
        linker_in_rustflags(
            &tc,
            &[cross],
            &CargoConfig::default(),
            "test",
            &[],
            &mut env,
        )
        .unwrap();
        assert!(env.iter().any(
            |(k, v)| k == "CARGO_ENCODED_RUSTFLAGS" && v.starts_with("-Clinker=/cross/cc")
        ));
        assert!(
            env.iter()
                .any(|(k, v)| k == "CARGO_ENCODED_RUSTDOCFLAGS"
                    && v.starts_with("-Clinker=/cross/cc"))
        );
    }

    #[test]
    fn linker_in_rustflags_passes_source_std_sysroot_once() {
        if ["CARGO_ENCODED_RUSTFLAGS", "RUSTFLAGS"]
            .iter()
            .any(|k| std::env::var_os(k).is_some())
        {
            return;
        }
        let tc = Toolchain {
            rustc: PathBuf::from("rustc"),
            sysroot: PathBuf::from("/rust"),
            target_root: None,
            host: "x86_64-unknown-linux-gnu".into(),
            release: "1.100.0-nightly".into(),
            commit_date: None,
        };
        // What `eval "$(cargo portable env)"` leaves for the next build.
        let config = CargoConfig::load(
            "build",
            &[
                "--config".into(),
                r#"target.aarch64_be-unknown-linux-gnu.rustflags=["--sysroot=/std","-Copt-level=1"]"#
                    .into(),
            ],
        )
        .unwrap();
        let target = Target::parse("aarch64_be-unknown-linux-gnu").unwrap();
        let mut env = vec![
            (
                "CARGO_TARGET_AARCH64_BE_UNKNOWN_LINUX_GNU_LINKER".into(),
                "/wrap/cc".into(),
            ),
            (
                "CARGO_TARGET_AARCH64_BE_UNKNOWN_LINUX_GNU_RUSTFLAGS".into(),
                "--sysroot=/std".into(),
            ),
        ];
        linker_in_rustflags(&tc, &[target], &config, "build", &[], &mut env).unwrap();
        let rf = env
            .iter()
            .find_map(|(k, v)| (k == "CARGO_ENCODED_RUSTFLAGS").then_some(v.as_str()))
            .unwrap();
        let parts: Vec<&str> = rf.split('\x1f').collect();
        assert_eq!(
            parts,
            ["-Clinker=/wrap/cc", "--sysroot=/std", "-Copt-level=1"]
        );
    }

    #[test]
    fn multi_target_source_preserves_build_rustdocflags() {
        if cargo_config::global_flags("RUSTDOCFLAGS").is_some() {
            return;
        }
        let tc = Toolchain::detect_read_only().unwrap();
        let targets = ["aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"]
            .map(|triple| Target::parse(triple).unwrap());
        let config = CargoConfig::load(
            "doc",
            &os(&["--config", r#"build.rustdocflags=["--cfg","marker"]"#]),
        )
        .unwrap();
        let prefix = target_prefix(&targets[0].triple);
        let mut env = vec![
            (
                format!("{prefix}_RUSTFLAGS"),
                "--sysroot=/source std".into(),
            ),
            (format!("{prefix}_LINKER"), "/wrap/cc".into()),
        ];
        let overrides = linker_in_rustflags(&tc, &targets, &config, "doc", &[], &mut env).unwrap();
        assert!(overrides.contains(&OsString::from(r#"target."aarch64-unknown-linux-gnu".rustdocflags=["--sysroot=/source std","--cfg","marker"]"#)), "{overrides:?}");
    }

    #[test]
    fn multi_target_source_replaces_setup_flags() {
        if cargo_config::global_flags("RUSTFLAGS").is_some() {
            return;
        }
        let tc = Toolchain::detect_read_only().unwrap();
        let targets = ["aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"]
            .map(|triple| Target::parse(triple).unwrap());
        let prefix = target_prefix(&targets[0].triple);
        let key = format!("{prefix}_RUSTFLAGS");
        let mut env = vec![
            (key.clone(), "--sysroot=/source".into()),
            (format!("{prefix}_LINKER"), "/wrap/cc".into()),
        ];
        linker_in_rustflags(
            &tc,
            &targets,
            &CargoConfig::default(),
            "build",
            &[],
            &mut env,
        )
        .unwrap();
        assert_eq!(env, [(key, "-Clinker=/wrap/cc --sysroot=/source".into())]);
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

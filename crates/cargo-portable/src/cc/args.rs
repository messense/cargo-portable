//! Argument classification and rewriting for the `cc`/`c++` driver.

use std::path::Path;
use std::process::Command;

use cross_sysroot::{Libc, Target};

use crate::link::{
    link_operands, relocatable_flag, requested_libraries, selects_linker, suppresses_link_defaults,
    takes_target_value,
};

const SOURCE_EXTS: &[&str] = &[
    "c", "cc", "cp", "cpp", "CPP", "cxx", "c++", "C", "m", "mm", "s", "S", "sx", "asm", "i", "ii",
    "ccm", "cppm", "cxxm", "c++m", "mi", "mii",
];

/// Keep operands together even when they look like options or source files.
pub(super) fn groups(args: &[String]) -> impl Iterator<Item = (usize, &[String])> {
    let mut i = 0;
    std::iter::from_fn(move || {
        let start = i;
        i = (i + 1 + operands(args.get(i)?)).min(args.len());
        Some((start, &args[start..i]))
    })
}

pub(super) fn operands(a: &str) -> usize {
    classify(a).1
}

/// Check before appending driver flags that could become a missing operand.
pub(super) fn check_operands(group: &[String]) -> anyhow::Result<()> {
    let flag = &group[0];
    anyhow::ensure!(group.len() > operands(flag), "missing operand for {flag}");
    Ok(())
}

/// Rewrite individual flags without interpreting their operands as options.
pub(super) fn retain_flags(args: &mut Vec<String>, mut keep: impl FnMut(&mut String) -> bool) {
    let mut remaining = 0;
    args.retain_mut(|arg| {
        if remaining > 0 {
            remaining -= 1;
            return true;
        }
        remaining = operands(arg);
        keep(arg)
    });
}

/// After `--` even a leading dash denotes a filename. Escape those paths
/// before adding our own -c, -o and linker arguments.
pub(super) fn end_options(args: &mut Vec<String>) {
    let end = groups(args).find(|(_, g)| g[0] == "--").map(|(i, _)| i);
    if let Some(i) = end {
        args.remove(i);
        for path in &mut args[i..] {
            if path.starts_with('-') && path != "-" {
                path.insert_str(0, "./");
            }
        }
    }
}

/// Whether this invocation only compiles, preprocesses or queries, so clang
/// handles all of it.
pub(super) fn is_compile_only(args: &[String]) -> bool {
    // Let the compiler diagnose a missing input without preparing a linker.
    if args.is_empty() {
        return true;
    }
    // `-v` with inputs, as in CMake's ABI check, still links.
    let mut verbose = false;
    let mut inputs = false;
    for (_, group) in groups(args) {
        let a = group[0].as_str();
        if a == "-c" || no_object(a) {
            return true;
        }
        inputs |= a == "-" || !a.starts_with('-');
        verbose |= a == "-v";
    }
    verbose && !inputs
}

/// Whether the driver itself gets `-nostdlib`. Forwarded with `-Wl,` or
/// `-Xlinker`, it only limits the linker's library search.
pub(super) fn no_stdlib(args: &[String]) -> bool {
    groups(args).any(|(_, group)| group[0] == "-nostdlib")
}

pub(super) fn no_object(a: &str) -> bool {
    matches!(
        a,
        "-E" | "-S"
            | "-M"
            | "-MM"
            | "-fsyntax-only"
            | "--version"
            | "--help"
            | "-help"
            | "-###"
            | "-dumpmachine"
            | "-dumpversion"
    ) || a.starts_with("-print-")
        || a.starts_with("--print-")
}

enum Phase {
    Compile,
    Link,
    Both,
    Target,
}

/// Driver phase and number of following operands. Forwarded linker arguments
/// stay opaque here; the linker interprets them after the split.
fn classify(a: &str) -> (Phase, usize) {
    if !a.starts_with('-') {
        return (Phase::Both, 0);
    }
    if takes_target_value(a) {
        return (Phase::Target, 1);
    }
    if a.starts_with("--target=") {
        return (Phase::Target, 0);
    }
    let n = link_operands(a);
    if n != 0 {
        return match a {
            "-F" | "-arch" => (Phase::Both, n),
            _ => (Phase::Link, n),
        };
    }
    // Exact options must win over shorter joined prefixes such as -include.
    match a {
        // Leave joined spellings to link policy: e.g. Hexagon must reject
        // -Bshareable and -Bdynamic before filtering driver search paths.
        "-B" | "-I" | "-D" | "-U" => return (Phase::Compile, 1),
        "-Xclang"
        | "-mllvm"
        | "-Xpreprocessor"
        | "-Xassembler"
        | "--sysroot"
        | "-resource-dir"
        | "-include-pch"
        | "-isystem-after"
        | "-iframeworkwithsysroot"
        | "-iwithprefixbefore" => return (Phase::Compile, 1),
        "-MD" | "-MMD" | "-MP" | "-nostdinc" | "-nostdinc++" | "-nobuiltininc" | "-nostdlibinc" => {
            return (Phase::Compile, 0);
        }
        _ => {}
    }
    for prefix in [
        "-x",
        "-MJ",
        "-MF",
        "-MQ",
        "-MT",
        "-ivfsoverlay",
        "-include",
        "-imacros",
        "-iprefix",
        "-iwithprefix",
        "-iwithsysroot",
        "-iquote",
        "-iframework",
        "-idirafter",
        "-isysroot",
        "-isystem",
    ] {
        if a.starts_with(prefix) {
            return (Phase::Compile, usize::from(a == prefix));
        }
    }
    if a.starts_with("--sysroot=") || a.starts_with("-resource-dir=") {
        (Phase::Compile, 0)
    } else if is_link_only(a) {
        (Phase::Link, 0)
    } else {
        (Phase::Both, 0)
    }
}

/// Zero-operand driver options that apply only to compilation or target selection.
pub(crate) fn is_compile_only_flag(a: &str) -> bool {
    matches!(classify(a), (Phase::Compile | Phase::Target, 0))
}

/// Tracks `-nostdinc`, `-nobuiltininc`, `-nostdlibinc`, and `-nostdinc++`
/// across standalone driver invocations (`cc/ios.rs` and `cc/wasm.rs`).
#[derive(Clone, Copy)]
pub(super) struct HeaderFlags {
    pub(super) builtin: bool,
    pub(super) libc: bool,
    pub(super) cxx: bool,
}

impl HeaderFlags {
    pub(super) fn new(cxx: bool) -> Self {
        Self {
            builtin: true,
            libc: true,
            cxx,
        }
    }

    pub(super) fn observe(&mut self, flag: &str) {
        self.builtin &= !matches!(flag, "-nostdinc" | "-nobuiltininc");
        self.libc &= !matches!(flag, "-nostdinc" | "-nostdlibinc");
        self.cxx &= !matches!(flag, "-nostdinc" | "-nostdinc++" | "-nostdlibinc");
    }
}

/// `args` without any `--target`: ours names the target, and cc-rs's can
/// differ (it passes `arm-unknown-linux-gnueabihf` for armv7).
pub(super) fn clang_args(args: &[String], linking: bool) -> Vec<&str> {
    let mut out = Vec::new();
    for (_, group) in groups(args) {
        let a = group[0].as_str();
        if !matches!(classify(a).0, Phase::Target) && (linking || !selects_linker(a)) {
            out.extend(group.iter().map(String::as_str));
        }
    }
    out
}

/// Whether an argument only matters when linking.
fn is_link_only(a: &str) -> bool {
    a.starts_with("-l")
        || a.starts_with("-L")
        || a.starts_with("-o")
        || a.starts_with("-Wl,")
        || relocatable_flag(a)
        || selects_linker(a)
        || suppresses_link_defaults(a)
        || a.starts_with("--plugin-opt=")
        || a.starts_with("-plugin-opt=")
        || a.starts_with("--thinlto-")
        || a.starts_with("--lto-")
        || matches!(
            a,
            "-shared"
                | "-static"
                | "-static-pie"
                | "-pie"
                | "-no-pie"
                | "-rdynamic"
                | "-dynamiclib"
                | "-bundle"
                | "-headerpad_max_install_names"
                | "-dead_strip"
                | "-all_load"
                | "-noall_load"
                | "-ObjC"
        )
}

#[derive(Default)]
pub(super) struct OneStep<'a> {
    // Argument index and the language in force at that position.
    pub(super) sources: Vec<(usize, Option<&'a str>)>,
    pub(super) compile: Vec<&'a str>,
    pub(super) deps: Dependencies<'a>,
}

#[derive(Default)]
pub(super) struct Dependencies<'a> {
    pub(super) enabled: bool,
    pub(super) explicit_file: bool,
    pub(super) explicit_target: bool,
    pub(super) output: Option<&'a str>,
}

impl Dependencies<'_> {
    // Clang normally derives both defaults from -o. Our -c command instead
    // names a temporary object, so restore the original driver's defaults.
    pub(super) fn add_defaults(&self, cmd: &mut Command, source: &str) {
        if !self.enabled {
            return;
        }
        let target = match self.output {
            Some(output) => Path::new(output).to_owned(),
            None => {
                Path::new(Path::new(source).file_name().unwrap_or_default()).with_extension("o")
            }
        };
        if !self.explicit_file {
            cmd.arg("-MF").arg(target.with_extension("d"));
        }
        if !self.explicit_target {
            cmd.arg("-MQ").arg(target);
        }
    }
}

/// Split `cc x.c ... -o x` into inputs and their common compile flags.
/// Unlike other flags, `-x` applies only to subsequent inputs until reset.
pub(super) fn one_step(args: &[String]) -> OneStep<'_> {
    let mut out = OneStep::default();
    let mut language = None;
    for (i, group) in groups(args) {
        let a = group[0].as_str();
        out.deps.enabled |= matches!(a, "-MD" | "-MMD");
        out.deps.explicit_file |= a.starts_with("-MF");
        out.deps.explicit_target |= a.starts_with("-MT") || a.starts_with("-MQ");
        if let Some(output) = a.strip_prefix("-o") {
            out.deps.output = if output.is_empty() {
                group.get(1).map(String::as_str)
            } else {
                Some(output)
            };
        } else if let Some(lang) = a.strip_prefix("-x") {
            language = if lang.is_empty() {
                group.get(1).map(String::as_str)
            } else {
                Some(lang)
            }
            .filter(|&v| v != "none");
        } else if a == "-"
            || (!a.starts_with('-')
                && (language.is_some()
                    || Path::new(a)
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| SOURCE_EXTS.contains(&e))))
        {
            out.sources.push((i, language));
        } else if a.starts_with('-') && matches!(classify(a).0, Phase::Compile | Phase::Both) {
            out.compile.extend(group.iter().map(String::as_str));
        }
    }
    out
}

/// CMake can add the host's /usr/include as a system directory. Search it
/// after the target headers so features.h cannot override the glibc pin.
pub(super) fn defer_host_headers(args: &mut [String]) {
    let mut it = args.iter_mut();
    while let Some(a) = it.next() {
        if a == "-isystem" {
            if it
                .next()
                .is_some_and(|p| Path::new(p) == Path::new("/usr/include"))
            {
                *a = "-idirafter".into();
            }
        } else if operands(a) > 0 {
            it.nth(operands(a) - 1);
        } else if a
            .strip_prefix("-isystem")
            .is_some_and(|p| Path::new(p) == Path::new("/usr/include"))
        {
            *a = "-idirafter/usr/include".into();
        }
    }
}

/// Classify the same inputs as drive_link: sources become objects and
/// compiler options (including operands such as `-MT -r`) disappear.
pub(super) fn runtime_free_link(target: &Target, args: &[String]) -> bool {
    let mut objects = args.to_vec();
    for (i, _) in one_step(args).sources {
        objects[i] = "source.o".into();
    }
    let inputs = link_args(objects);
    (crate::link::is_relocatable(&inputs)
        || (target.libc == Libc::Wasi && crate::link::defaults(&inputs) == (false, false)))
        && !crate::link::needs_library_search(&inputs)
}

/// CMake repeats CFLAGS even on commands that only link objects.
pub(super) fn link_args(args: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match classify(&a) {
            (Phase::Compile | Phase::Target, n) => {
                it.by_ref().take(n).for_each(drop);
            }
            (Phase::Link | Phase::Both, n) => {
                out.push(a);
                out.extend(it.by_ref().take(n));
            }
        }
    }
    out
}

// Clang would warn about an unused -stdlib with our explicit include paths.
pub(super) fn take_stdlib(args: &mut Vec<String>) -> Option<String> {
    let mut stdlib = None;
    retain_flags(args, |a| {
        if let Some(name) = a.strip_prefix("-stdlib=") {
            stdlib = Some(name.to_owned());
            return false;
        }
        true
    });
    stdlib
}

pub(super) fn raw_assembly(target: &Target, input: &str, language: Option<&str>) -> bool {
    // Darwin's driver preprocesses even lowercase .s by default.
    match language {
        Some(lang) => lang == "assembler",
        None => target.libc != Libc::Darwin && (input.ends_with(".s") || input.ends_with(".asm")),
    }
}

/// Whether a linker argument list references `libc++` or `libc++abi`. On
/// OpenBSD, `libc++abi` is the system unwinder that rustc links.
pub(super) fn requests_libcxx(args: &[String], target: &Target) -> bool {
    let abi = target.bsd() != Some(cross_sysroot::Bsd::OpenBsd);
    requested_libraries(args).any(|lib| {
        matches!(lib, "c++" | ":libc++.a") || (abi && matches!(lib, "c++abi" | ":libc++abi.a"))
    })
}

//! Read the gcc-style link line a driver receives.

use std::str::Split;

pub(crate) fn takes_target_value(a: &str) -> bool {
    matches!(a, "-target" | "--target")
}

/// Link options whose value is the next argument.
pub(crate) fn takes_link_value(a: &str) -> bool {
    matches!(
        a,
        "-o" | "-Xlinker"
            | "-F"
            | "-arch"
            | "-u"
            | "-L"
            | "-l"
            | "-framework"
            | "-weak_framework"
            | "-reexport_framework"
            | "-rpath"
            | "-dependency_info"
            | "-install_name"
            | "-undefined"
            | "-bundle_loader"
            | "-current_version"
            | "-compatibility_version"
            | "-headerpad"
            | "-pagezero_size"
            | "-force_load"
            | "-weak_library"
            | "-reexport_library"
            | "-filelist"
            | "-syslibroot"
            | "-macos_version_min"
            | "-macosx_version_min"
            | "-iphoneos_version_min"
            | "-ios_version_min"
            | "-ios_simulator_version_min"
            | "-ios-simulator_version_min"
            | "-e"
            | "-T"
            | "-z"
            | "-soname"
            | "-exported_symbols_list"
    )
}

pub(crate) fn link_operands(a: &str) -> usize {
    match a {
        "-platform_version" | "-sectcreate" | "-sectalign" | "-segprot" => 3,
        _ => usize::from(takes_link_value(a)),
    }
}

/// The compiler driver owns these flags, not their operands or options
/// explicitly forwarded to the linker via -Wl or -Xlinker.
pub(super) fn driver_flags(args: &[String]) -> impl Iterator<Item = &str> {
    flags(args, takes_target_value).map(|(flag, _)| flag)
}

/// Already translated arguments: consume linker operands literally, without
/// decoding another round of driver forwarding or stripping driver flags.
pub(crate) fn linker_flags(args: &[String]) -> impl Iterator<Item = &str> {
    linker_options(args).map(|(flag, _)| flag)
}

pub(super) fn linker_options(args: &[String]) -> impl Iterator<Item = (&str, Option<&str>)> {
    flags(args, takes_linker_value)
}

fn flags(
    args: &[String],
    extra_value: fn(&str) -> bool,
) -> impl Iterator<Item = (&str, Option<&str>)> {
    let mut it = args.iter();
    std::iter::from_fn(move || {
        let flag = it.next()?;
        let count = link_operands(flag).max(usize::from(extra_value(flag)));
        let value = match count {
            0 => None,
            1 => it.next().map(String::as_str),
            _ => {
                it.nth(count - 1);
                None
            }
        };
        Some((flag.as_str(), value))
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum LinkArg<'a> {
    /// An option or input the driver interprets.
    Driver(&'a str),
    /// From `-Wl,` or `-Xlinker`, already in the linker's own spelling.
    Linker(&'a str),
}

impl<'a> LinkArg<'a> {
    pub(super) fn as_str(self) -> &'a str {
        match self {
            Self::Driver(a) | Self::Linker(a) => a,
        }
    }
}

/// A link line without its target selection, as the target is already known.
pub(super) struct LinkArgs<'a> {
    args: std::slice::Iter<'a, String>,
    forwarded: Option<Split<'a, char>>,
}

impl<'a> LinkArgs<'a> {
    pub(super) fn new(args: &'a [String]) -> Self {
        Self {
            args: args.iter(),
            forwarded: None,
        }
    }

    /// The value of the driver option just returned, when it is a separate argument.
    pub(super) fn value(&mut self) -> Option<&'a str> {
        self.args.next().map(String::as_str)
    }
}

impl<'a> Iterator for LinkArgs<'a> {
    type Item = LinkArg<'a>;

    fn next(&mut self) -> Option<LinkArg<'a>> {
        loop {
            if let Some(flag) = self
                .forwarded
                .as_mut()
                .and_then(|flags| flags.find(|f| !f.is_empty()))
            {
                return Some(LinkArg::Linker(flag));
            }
            self.forwarded = None;
            let arg = self.value()?;
            if let Some(flags) = arg.strip_prefix("-Wl,") {
                self.forwarded = Some(flags.split(','));
            } else if arg == "-Xlinker" {
                return self.value().map(LinkArg::Linker);
            } else if takes_target_value(arg) {
                self.value();
            } else {
                return Some(LinkArg::Driver(arg));
            }
        }
    }
}

/// Each value given to `short` or `long` in an unpacked command. Another
/// option's value can look the same, so use this to decide what to prepare,
/// never to edit the command.
pub(super) fn option_values<'a, S: AsRef<str>>(
    args: &'a [S],
    short: &'a str,
    long: &'a str,
) -> impl Iterator<Item = &'a str> {
    args.iter().enumerate().filter_map(move |(i, arg)| {
        let arg = arg.as_ref();
        if arg == short || arg == long {
            return args.get(i + 1).map(AsRef::as_ref);
        }
        arg.strip_prefix(long)
            .and_then(|value| value.strip_prefix('='))
            .or_else(|| arg.strip_prefix(short))
    })
}

/// Forwarded operands can span `-Wl`/`-Xlinker` groups. Keep them paired
/// with their options so they aren't mistaken for flags or linker inputs.
pub(crate) fn options(args: &[String]) -> impl Iterator<Item = (&str, Option<&str>)> {
    let mut it = LinkArgs::new(args);
    std::iter::from_fn(move || {
        let arg = it.next()?;
        let flag = arg.as_str();
        let library = matches!(flag, "-l" | "--library");
        if link_operands(flag) == 3 {
            for _ in 0..3 {
                if matches!(arg, LinkArg::Driver(_)) {
                    it.value();
                } else {
                    it.next();
                }
            }
            return Some((flag, None));
        }
        let value = if library || takes_link_value(flag) || takes_linker_value(flag) {
            if !library && matches!(arg, LinkArg::Driver(_)) {
                it.value()
            } else {
                // Driver-only flags never reach the linker as operands.
                it.find(|a| !matches!(a, LinkArg::Driver(s) if super::is_driver_only(s)))
                    .map(LinkArg::as_str)
            }
        } else {
            None
        };
        Some((flag, value))
    })
}

/// Library requests used to select runtimes, not to rewrite the link line.
pub(crate) fn requested_libraries(args: &[String]) -> impl Iterator<Item = &str> {
    options(args).filter_map(|(flag, value)| match flag {
        "-l" | "--library" => value,
        _ => flag
            .strip_prefix("-l")
            .or_else(|| flag.strip_prefix("--library=")),
    })
}

// Linker-only operands are not driver options for the compile/link split.
pub(super) fn takes_linker_value(flag: &str) -> bool {
    matches!(
        flag,
        "-m" | "-flavor"
            | "-plugin-opt"
            | "--plugin-opt"
            | "-mllvm"
            | "--mllvm"
            | "--library"
            | "-object_path_lto"
            | "-defsym"
            | "--defsym"
            | "-y"
            | "--trace-symbol"
            | "-trace-symbol"
            | "-wrap"
            | "--wrap"
            | "--export-dynamic-symbol"
            | "--export"
            | "--export-if-defined"
            | "-f"
            | "-filter"
            | "--filter"
            | "-auxiliary"
            | "--auxiliary"
            | "-exclude-libs"
            | "--exclude-libs"
            | "-dependency-file"
            | "--dependency-file"
            | "--output"
            | "--library-path"
            | "--entry"
            | "--undefined"
            | "--undefined-glob"
            | "--init"
            | "-init"
            | "--fini"
            | "-fini"
            | "--keep-unique"
            | "--why-live"
            | "-script"
            | "--script"
            | "-default-script"
            | "--default-script"
            | "--rpath"
            | "-rpath-link"
            | "--rpath-link"
            | "--soname"
            | "-h"
            | "-R"
            | "-I"
            | "--dynamic-linker"
            | "-dynamic-linker"
            | "-Map"
            | "--Map"
            | "--version-script"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_forwarded_options_in_order() {
        let args = [
            "a.o",
            "-Wl,-z,,now",
            "-Wl,",
            "--target",
            "x",
            "-Xlinker",
            "-target",
            "-o",
            "-Wl,out",
            "-Xlinker",
        ]
        .map(String::from);
        let mut it = LinkArgs::new(&args);
        let mut seen = Vec::new();
        while let Some(arg) = it.next() {
            seen.push(arg);
            if arg == LinkArg::Driver("-o") {
                assert_eq!(it.value(), Some("-Wl,out"));
            }
        }
        use LinkArg::{Driver, Linker};
        assert_eq!(
            seen,
            [
                Driver("a.o"),
                Linker("-z"),
                Linker("now"),
                Linker("-target"),
                Driver("-o"),
            ]
        );
    }

    #[test]
    fn library_requests_skip_operands_and_resume_after_them() {
        let args = [
            "-o",
            "-Wl,-lc++",
            "-L",
            "-lstdc++",
            "-Wl,--wrap,-lgcc_s,-lm",
            "-Wl,-trace-symbol",
            "-pthread",
            "-Wl,-lgcc_s,-lc",
            "-Xlinker",
            "--trace-symbol",
            "-Xlinker",
            "--library=unwind",
            "-Wl,-l",
            "-Xlinker",
            "gcc_s",
            "-Wl,--export-if-defined,-lc++abi",
            "--library",
            "c++",
            "-l",
            "-Wl,unwind",
            "-Wl,--library=stdc++",
            "-l",
        ]
        .map(String::from);
        assert!(requested_libraries(&args).eq(["m", "c", "gcc_s", "c++", "unwind", "stdc++"]));
    }

    #[test]
    fn library_requests_skip_symbol_operands() {
        for option in [
            "--trace-symbol",
            "--wrap",
            "--undefined",
            "--undefined-glob",
            "--init",
            "-init",
            "--fini",
            "-fini",
            "--keep-unique",
            "--why-live",
        ] {
            let args = [format!("-Wl,{option},-lgcc_s,-lm")];
            assert!(requested_libraries(&args).eq(["m"]), "{option}");
        }
    }

    #[test]
    fn reads_every_library_spelling() {
        let args = [
            "-lm",
            "-l",
            "m",
            "--library=m",
            "--library",
            "m",
            "-L/a",
            "x.o",
            "-l",
        ];
        assert_eq!(
            option_values(&args, "-l", "--library").collect::<Vec<_>>(),
            ["m"; 4]
        );
        assert!(option_values(&args, "-L", "--library-path").eq(["/a"]));
    }
}

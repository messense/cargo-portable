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
            | "-u"
            | "-L"
            | "-l"
            | "-framework"
            | "-weak_framework"
            | "-reexport_framework"
            | "-rpath"
            | "-dependency_info"
            | "-install_name"
            | "-e"
            | "-T"
            | "-z"
            | "-soname"
            | "-exported_symbols_list"
    )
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

/// Whether a driver or linker command may request a library `wanted` accepts.
pub(crate) fn requests_library(args: &[String], wanted: impl Fn(&str) -> bool) -> bool {
    let args: Vec<&str> = LinkArgs::new(args).map(LinkArg::as_str).collect();
    option_values(&args, "-l", "--library").any(wanted)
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

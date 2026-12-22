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

/// Linker options, beyond the driver's own, whose value is the next argument.
fn takes_linker_value(a: &str) -> bool {
    takes_link_value(a)
        || matches!(
            a,
            "--output"
                | "--library-path"
                | "--library"
                | "--entry"
                | "--undefined"
                | "-y"
                | "--trace-symbol"
                | "--export"
                | "--export-if-defined"
                | "--script"
                | "--rpath"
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

/// What an unpacked linker option asks for, however it is spelled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum LinkOption<'a> {
    Library(&'a str),
    SearchDir(&'a str),
    Other,
}

/// Each option or input of an unpacked link line, with the arguments that
/// spell it. An option's value can itself look like `-lfoo`, so it is never
/// read as an option.
pub(super) fn link_options<S: AsRef<str>>(
    mut args: &[S],
) -> impl Iterator<Item = (LinkOption<'_>, &[S])> {
    std::iter::from_fn(move || {
        let flag = args.first()?.as_ref();
        let len = if takes_linker_value(flag) { 2 } else { 1 };
        let (spelling, rest) = args.split_at(len.min(args.len()));
        args = rest;
        let value = spelling.get(1).map(AsRef::as_ref);
        let joined = |long, short| {
            flag.strip_prefix(long)
                .or_else(|| flag.strip_prefix(short))
                .filter(|v| !v.is_empty())
        };
        let option = match flag {
            "-l" | "--library" => value.map(LinkOption::Library),
            "-L" | "--library-path" => value.map(LinkOption::SearchDir),
            _ => joined("--library=", "-l")
                .map(LinkOption::Library)
                .or_else(|| joined("--library-path=", "-L").map(LinkOption::SearchDir)),
        };
        Some((option.unwrap_or(LinkOption::Other), spelling))
    })
}

pub(super) enum Edit {
    Keep,
    Drop,
    Replace(String),
}

/// Compact the argument list in place. Each edit consumes a whole option
/// and emits at most as many arguments, so it cannot overwrite unread input.
pub(super) fn edit_options(args: &mut Vec<String>, mut edit: impl FnMut(LinkOption) -> Edit) {
    let (mut read, mut write) = (0, 0);
    while read < args.len() {
        let (option, spelling) = link_options(&args[read..]).next().unwrap();
        let len = spelling.len();
        match edit(option) {
            Edit::Keep => {
                if read != write {
                    for i in 0..len {
                        args.swap(write + i, read + i);
                    }
                }
                write += len;
            }
            Edit::Drop => {}
            Edit::Replace(value) => {
                args[write] = value;
                write += 1;
            }
        }
        read += len;
    }
    args.truncate(write);
}

/// Whether a driver or linker command requests a library `wanted` accepts.
pub(crate) fn requests_library(args: &[String], wanted: impl Fn(&str) -> bool) -> bool {
    let args: Vec<&str> = LinkArgs::new(args).map(LinkArg::as_str).collect();
    link_options(&args).any(|(option, _)| matches!(option, LinkOption::Library(l) if wanted(l)))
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
    fn reads_every_library_spelling_but_not_option_values() {
        use LinkOption::{Library, Other, SearchDir};
        let args = [
            "-lm",
            "-l",
            "m",
            "--library=m",
            "--library",
            "m",
            "-L/a",
            "-L",
            "/a",
            "--library-path=/a",
            "--library-path",
            "/a",
            "-o",
            "-lm",
            "--output",
            "-l",
            "x.o",
            "-l",
        ];
        let options: Vec<_> = link_options(&args).collect();
        assert_eq!(
            options
                .iter()
                .map(|(option, _)| *option)
                .collect::<Vec<_>>(),
            [
                [Library("m"); 4].as_slice(),
                &[SearchDir("/a"); 4],
                &[Other; 4],
            ]
            .concat()
        );
        let spelled: Vec<_> = options
            .iter()
            .flat_map(|(_, args)| *args)
            .copied()
            .collect();
        assert_eq!(spelled, args);
    }
}

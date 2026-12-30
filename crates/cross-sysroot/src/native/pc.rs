//! Small dynamic-link subset used by pkg-config-rs. No host search or fallback.
use super::LibraryFormat;
use anyhow::{Context, Result, bail, ensure};
use rpkg_config::PkgConfig;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::{Path, PathBuf},
};

const DIRS: [&str; 2] = ["lib/pkgconfig/", "share/pkgconfig/"];

pub(super) fn module_paths(name: &str) -> impl Iterator<Item = String> {
    DIRS.into_iter().map(move |dir| format!("{dir}{name}.pc"))
}

pub(super) fn module_name(path: &str) -> Option<&str> {
    let name = DIRS
        .iter()
        .find_map(|dir| path.strip_prefix(dir))?
        .strip_suffix(".pc")?;
    (!name.is_empty() && !name.contains('/')).then_some(name)
}

fn version(s: &str) -> Result<Vec<u64>> {
    s.split('.').map(|n| Ok(n.parse()?)).collect()
}

struct Requirement<'a> {
    name: &'a str,
    constraint: Option<(&'a str, &'a str)>,
}

impl Requirement<'_> {
    fn check(&self, found: &str) -> Result<()> {
        let Some((op, required)) = self.constraint else {
            return Ok(());
        };
        let (x, y) = (version(found)?, version(required)?);
        let matches = match op {
            ">=" => x >= y,
            "<=" => x <= y,
            "=" => x == y,
            ">" => x > y,
            "<" => x < y,
            _ => unreachable!(),
        };
        ensure!(
            matches,
            "native module requirement {} {op} {required} failed (found {found})",
            self.name
        );
        Ok(())
    }
}

// Both CLI requests and .pc dependencies accept comma- or space-separated modules.
fn parse_requirements(text: &str) -> Result<Vec<Requirement<'_>>> {
    let mut requirements = Vec::new();
    for mut rest in text.split(',').map(str::trim) {
        while !rest.is_empty() {
            let name = rest
                .split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '='))
                .next()
                .unwrap();
            ensure!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b)),
                "unsupported pkg-config module or option: {name}"
            );
            rest = rest[name.len()..].trim_start();
            let constraint = if let Some(op) = [">=", "<=", "=", ">", "<"]
                .into_iter()
                .find(|op| rest.starts_with(op))
            {
                rest = rest[op.len()..].trim_start();
                let required = rest
                    .split_whitespace()
                    .next()
                    .context("missing module version")?;
                rest = rest[required.len()..].trim_start();
                Some((op, required))
            } else {
                None
            };
            requirements.push(Requirement { name, constraint });
        }
    }
    Ok(requirements)
}

// Runtime search paths don't belong in a build-only prefix. Drop exactly one
// path, never a second linker option bundled into the same -Wl argument.
fn runtime_path(flag: &str, flags: &mut impl Iterator<Item = Vec<u8>>) -> Result<bool> {
    let path = if flag == "-Wl,-rpath" {
        let next = String::from_utf8(flags.next().context("missing rpath")?)?;
        next.strip_prefix("-Wl,").unwrap_or(&next).to_owned()
    } else if let Some(path) = flag
        .strip_prefix("-Wl,-rpath,")
        .or_else(|| flag.strip_prefix("-Wl,-rpath="))
    {
        path.to_owned()
    } else {
        return Ok(false);
    };
    ensure!(
        !path.is_empty() && !path.starts_with('-') && !path.contains(','),
        "unsupported rpath: {path}"
    );
    Ok(true)
}

/// Missing modules can trigger provider discovery. Invalid metadata,
/// version conflicts and filesystem errors must propagate unchanged.
/// The chain equals the module name only for direct-only requirements.
#[derive(Debug, Default)]
pub struct MissingModules(pub BTreeMap<String, String>);

impl std::fmt::Display for MissingModules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "missing native pkg-config modules: {}",
            self.0.values().cloned().collect::<Vec<_>>().join(", ")
        )
    }
}
impl std::error::Error for MissingModules {}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum DevelopmentInput {
    Library(String),
    Include(String),
}

impl DevelopmentInput {
    pub fn path(&self) -> &str {
        match self {
            Self::Library(path) | Self::Include(path) => path,
        }
    }
}

#[derive(Default)]
struct Graph {
    format: LibraryFormat,
    root: PathBuf,
    stack: Vec<String>,
    missing: MissingModules,
    done: HashSet<(String, bool)>,
    // Keep all requesters when multiple modules use the same input.
    modules: BTreeMap<String, BTreeSet<DevelopmentInput>>,
    c: Vec<String>,
    l: Vec<String>,
}
impl Graph {
    // Check every edge, even if the module was already visited elsewhere.
    fn requirements(&mut self, text: &str, public: bool) -> Result<Vec<String>> {
        let mut versions = Vec::new();
        for req in parse_requirements(text)? {
            self.stack.push(req.name.to_owned());
            let mut file = None;
            for candidate in module_paths(req.name) {
                if self.root.join(&candidate).try_exists()? {
                    file = Some(candidate);
                    break;
                }
            }
            if let Some(file) = file {
                let found = self.visit(req.name, file, public)?;
                req.check(&found)?;
                versions.push(found);
            } else {
                // Keep the first transitive chain even if the caller also
                // requested this module directly, in either order.
                let chain = self.missing.0.entry(req.name.into()).or_default();
                if chain.is_empty() || chain == req.name {
                    *chain = self.stack.join(" → ");
                }
            }
            self.stack.pop();
        }
        Ok(versions)
    }

    fn visit(&mut self, n: &str, file: String, public: bool) -> Result<String> {
        let p = PkgConfig::open(&self.root.join(&file))
            .with_context(|| format!("loading {file} from native prefix"))?;
        let inputs = self.modules.entry(file.clone()).or_default();
        let field = |k: &str| -> Result<String> {
            Ok(String::from_utf8(
                p.key_bytes_expanded(k)?.unwrap_or_default(),
            )?)
        };
        let v = field("Version")?;
        if !self.done.insert((n.into(), public)) {
            return Ok(v);
        }
        for k in ["Cflags", "Libs"] {
            if !public && k == "Libs" {
                continue;
            }
            let mut flags = p
                .key_bytes_expanded_unescaped_split(k)?
                .into_iter()
                .flatten();
            while let Some(b) = flags.next() {
                let f = String::from_utf8(b)?;
                if k == "Libs" && runtime_path(&f, &mut flags)? {
                    continue;
                }
                let list = if k == "Cflags" {
                    &mut self.c
                } else {
                    &mut self.l
                };
                if let Some(dir) = f.strip_prefix(if k == "Cflags" { "-I" } else { "-L" }) {
                    let path = PathBuf::from(dir);
                    // A split package can supply a module-specific header tree.
                    // Accept only paths rooted at this prefix, including the
                    // pcfiledir/../.. spelling produced by relocation.
                    let relative = path.strip_prefix(&self.root).ok().map(|p| {
                        DIRS.iter()
                            .find_map(|d| p.strip_prefix(format!("{d}../..")).ok())
                            .unwrap_or(p)
                    });
                    let dedicated = relative
                        .and_then(Path::to_str)
                        .map(|s| s.replace(std::path::MAIN_SEPARATOR, "/"))
                        .filter(|s| {
                            k == "Cflags"
                                && super::archive::safe(s)
                                && (s.starts_with("include/")
                                    || (s.starts_with("lib/")
                                        && s.ends_with("/include")
                                        && s.matches('/').count() == 2))
                        });
                    if let Some(dir) = &dedicated {
                        inputs.insert(DevelopmentInput::Include(dir.clone()));
                    }
                    if !path.is_absolute()
                        || if path.try_exists()? {
                            !path.is_dir()
                                || !path.canonicalize()?.starts_with(self.root.canonicalize()?)
                        } else {
                            dedicated.is_none()
                        }
                    {
                        bail!("{n}: path outside native prefix or missing: {f}");
                    }
                    if list.contains(&f) {
                        continue;
                    }
                } else if let Some(name) = f.strip_prefix("-D") {
                    ensure!(
                        k == "Cflags"
                            && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                        "{file}: invalid {k} macro definition {f}; only bare -DNAME flags are supported. Choose another provider or version for modules.\"{n}\" in Cargo.toml"
                    );
                } else if let Some(lib) = f.strip_prefix("-l") {
                    ensure!(
                        k == "Libs"
                            && !lib.is_empty()
                            && lib
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"_+.-".contains(&c)),
                        "{n}: invalid library {f}"
                    );
                    let system = match self.format {
                        LibraryFormat::Elf => {
                            crate::glibc::CORE_LIBS.contains(&lib)
                                || crate::glibc::COMPAT_LIBS.contains(&lib)
                        }
                        LibraryFormat::MachO => crate::darwin::SYSTEM_LIBS.contains(&lib),
                        LibraryFormat::Coff => super::coff::system_library(lib),
                    };
                    if !system {
                        inputs.insert(DevelopmentInput::Library(format!(
                            "lib/{}",
                            self.format.filename(lib)
                        )));
                    }
                } else {
                    bail!(
                        "{file}: unsupported {k} flag {f}; choose another provider or version for modules.\"{n}\" in Cargo.toml, or use --native-prefix without a lock for this target"
                    );
                }
                list.push(f);
            }
        }
        for key in ["Requires", "Requires.private"] {
            self.requirements(&field(key)?, public && key == "Requires")?;
        }
        Ok(v)
    }
}
pub(super) struct Selection {
    pub modules: BTreeMap<String, BTreeSet<DevelopmentInput>>,
    pub output: String,
}

pub(super) fn query(root: &Path, args: &[String], format: LibraryFormat) -> Result<Selection> {
    let selected = select(root, args, format)?;
    for input in selected.modules.values().flatten() {
        let file = input.path();
        ensure!(
            match input {
                DevelopmentInput::Include(_) => root.join(file).is_dir(),
                DevelopmentInput::Library(_) => root.join(file).is_file(),
            },
            "missing native input {file}; declare the directly used pkg-config module and rerun `cargo portable native lock`"
        );
    }
    Ok(selected)
}

// During archive projection the selected library aliases don't exist yet.
pub(super) fn select(root: &Path, args: &[String], format: LibraryFormat) -> Result<Selection> {
    let mut g = Graph {
        format,
        // pcfiledir is expanded with / and .., which Windows verbatim paths
        // from canonicalize() do not normalize. Canonicalize only for containment.
        root: std::path::absolute(root)?,
        ..Default::default()
    };
    let mut versions = vec![];
    for arg in args {
        match arg.as_str() {
            "--libs" | "--cflags" | "--modversion" | "--exists" => continue,
            s if s.starts_with('-') => bail!("unsupported native pkg-config option: {s}"),
            _ => {}
        }
        versions.extend(g.requirements(arg, true)?);
    }
    if !g.missing.0.is_empty() {
        return Err(g.missing.into());
    }
    ensure!(!versions.is_empty(), "expected a pkg-config module");
    if args.iter().any(|x| x == "--modversion") {
        return Ok(Selection {
            modules: g.modules,
            output: versions.join("\n"),
        });
    }
    let mut out = vec![];
    if args.iter().any(|x| x == "--cflags") {
        out.extend(g.c)
    }
    if args.iter().any(|x| x == "--libs") {
        out.extend(g.l)
    }
    Ok(Selection {
        modules: g.modules,
        output: out
            .iter()
            .map(|x| x.replace('\\', "\\\\").replace(' ', "\\ "))
            .collect::<Vec<_>>()
            .join(" "),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn query(root: &Path, args: &[String]) -> Result<Selection> {
        super::query(root, args, LibraryFormat::Elf)
    }

    #[test]
    fn private_module_needs_its_own_link_input_when_queried_directly() -> Result<()> {
        let root = tempfile::tempdir()?;
        let lib = root.path().join("lib/pkgconfig");
        let share = root.path().join("share/pkgconfig");
        fs::create_dir_all(&lib)?;
        fs::create_dir_all(&share)?;
        fs::write(lib.join("app.pc"), "Requires.private: helper\nLibs: -lm\n")?;
        fs::write(share.join("app.pc"), "Libs: -lwrong\n")?;
        fs::write(share.join("helper.pc"), "Libs: -lhelper\n")?;
        assert_eq!(
            query(root.path(), &["--libs".into(), "app".into()])?.output,
            "-lm"
        );
        let err = query(root.path(), &["--libs".into(), "helper".into()])
            .err()
            .unwrap();
        assert!(err.to_string().contains("libhelper.so") && err.to_string().contains("pkg-config"));
        Ok(())
    }

    #[test]
    fn only_accepts_bare_macro_names_in_compiler_flags() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pc = root.path().join("lib/pkgconfig/demo.pc");
        fs::create_dir_all(pc.parent().unwrap())?;
        let args = ["--cflags".into(), "demo".into()];
        let flags = "-DPKGCONFIG_IS_NOT_STATIC -D_feature2";
        fs::write(&pc, format!("Cflags: {flags}\nLibs: -lm\n"))?;
        assert_eq!(query(root.path(), &args)?.output, flags);
        assert_eq!(
            query(root.path(), &["--libs".into(), "demo".into()])?.output,
            "-lm"
        );
        for field in [
            "Libs: -DNAME",
            "Cflags: -D",
            "Cflags: -D2FAST",
            "Cflags: -DX=1",
            "Cflags: -DA-B",
            "Libs: -framework",
        ] {
            fs::write(&pc, format!("{field}\n"))?;
            let error = query(root.path(), &args).err().unwrap().to_string();
            let (key, flag) = field.split_once(": ").unwrap();
            for detail in ["demo.pc", key, flag, "Cargo.toml"] {
                assert!(error.contains(detail), "{error}");
            }
        }
        Ok(())
    }

    #[test]
    fn drops_only_runtime_search_paths() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pc = root.path().join("lib/pkgconfig/demo.pc");
        fs::create_dir_all(pc.parent().unwrap())?;
        fs::write(root.path().join("lib/libdemo.so"), [])?;
        let args = ["--libs".into(), "demo".into()];
        for flag in [
            "-Wl,-rpath,/lib",
            "-Wl,-rpath=/lib",
            "-Wl,-rpath -Wl,/lib",
            "-Wl,-rpath /lib",
        ] {
            fs::write(&pc, format!("Libs: {flag} -ldemo\n"))?;
            assert_eq!(query(root.path(), &args)?.output, "-ldemo");
        }
        for flag in [
            "-Wl,-rpath,/lib,-other",
            "-Wl,-rpath -Wl,-other",
            "-Wl,-rpath -ldemo",
            "-Wl,-rpath-link,/lib",
            "-Wl,-rpath",
        ] {
            fs::write(&pc, format!("Libs: {flag}\n"))?;
            assert!(query(root.path(), &args).is_err(), "{flag}");
        }
        Ok(())
    }

    #[test]
    fn reports_missing_public_and_private_chains_together() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pc = root.path().join("lib/pkgconfig");
        fs::create_dir_all(&pc)?;
        fs::write(
            pc.join("app.pc"),
            "Requires: helper\nRequires.private: zlib\n",
        )?;
        fs::write(
            pc.join("helper.pc"),
            "Requires.private: freetype2 >= 21, zlib\n",
        )?;
        let err = select(
            root.path(),
            &["zlib".into(), "app".into(), "freetype2".into()],
            LibraryFormat::Elf,
        )
        .err()
        .unwrap();
        let missing = err.downcast::<MissingModules>()?;
        assert_eq!(missing.0.len(), 2);
        assert_eq!(missing.0["freetype2"], "app → helper → freetype2");
        assert_eq!(missing.0["zlib"], "app → helper → zlib");
        Ok(())
    }

    #[test]
    fn constraints_apply_even_to_repeated_private_dependencies() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pc = root.path().join("lib/pkgconfig");
        fs::create_dir_all(&pc)?;
        fs::write(pc.join("helper.pc"), "Version: 1.10\nLibs: -lhelper\n")?;
        fs::write(root.path().join("lib/libhelper.so"), [])?;
        fs::write(
            pc.join("app.pc"),
            "Version: 2\nRequires: helper >= 1.9, helper<2\nRequires.private: helper = 1.10\n",
        )?;
        let args = ["--libs".into(), "app >= 2".into()];
        assert_eq!(query(root.path(), &args)?.output, "-lhelper");
        fs::write(
            pc.join("app.pc"),
            "Version: 2\nRequires: helper\nRequires.private: helper > 1.10\n",
        )?;
        assert!(
            query(root.path(), &args)
                .err()
                .unwrap()
                .to_string()
                .contains("helper > 1.10")
        );
        Ok(())
    }
}

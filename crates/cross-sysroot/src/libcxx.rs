//! libc++ and libc++abi, built once per target and libc version with a
//! stock clang from the header pack's sources, then cached. The file lists
//! and flags follow zig's `src/libs/libcxx.zig`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail};

use crate::{GlibcVersion, Libc, Target, ar, cache, clang, data};

/// Return a directory holding `libc++.a` (libc++ and libc++abi together, so
/// cc-rs's `-lc++` is enough) and `libc++abi.a`.
pub fn prepare(clang: &clang::Clang, target: &Target) -> Result<PathBuf> {
    clang.check_cxx_version(target)?;
    let pack = data::part("libcxx")?;
    let libc = data::part(target.pack_part())?;
    let key = format!(
        "libcxx/{}-{}-{}-{}-{}",
        target.spec(),
        crate::VERSION,
        data::id(&pack, "libcxx"),
        data::id(&libc, target.pack_part()),
        cache::hash(clang.version()?.as_bytes())
    );
    cache::entry(&key, |out| build(clang, &pack, target, out))
}

fn file_list(pack: &Path, name: &str) -> Result<Vec<String>> {
    let text = fs::read_to_string(pack.join(name))
        .with_context(|| format!("the header pack has no {name}"))?;
    Ok(text
        .lines()
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect())
}

const LIBCXX_THREAD_FILES: &[&str] = &[
    "src/atomic.cpp",
    "src/barrier.cpp",
    "src/condition_variable.cpp",
    "src/condition_variable_destructor.cpp",
    "src/future.cpp",
    "src/mutex.cpp",
    "src/mutex_destructor.cpp",
    "src/shared_mutex.cpp",
    "src/thread.cpp",
];

fn filter_cxx_files(files: Vec<String>, target: &Target) -> Vec<String> {
    let windows = target.libc == Libc::Mingw;
    let wasi = target.libc == Libc::Wasi;
    let wasi_single_threaded = wasi && !target.is_wasi_threads();
    files
        .into_iter()
        .filter(|f| windows || !f.starts_with("src/support/win32/"))
        .filter(|f| !(wasi && f.starts_with("src/filesystem/")))
        .filter(|f| !(wasi_single_threaded && LIBCXX_THREAD_FILES.contains(&f.as_str())))
        .collect()
}

fn filter_abi_files(files: Vec<String>, target: &Target) -> Vec<String> {
    let windows = target.libc == Libc::Mingw;
    let wasi = target.libc == Libc::Wasi;
    let wasi_single_threaded = wasi && !target.is_wasi_threads();
    files
        .into_iter()
        .filter(|f| {
            if wasi {
                f != "src/cxa_exception.cpp" && f != "src/cxa_personality.cpp"
            } else {
                f != "src/cxa_noexception.cpp"
            }
        })
        // On Windows it defines __cxa_thread_atexit only for Linux and Fuchsia,
        // and its fallback's TLS destructor lacks the __stdcall i686 needs.
        // Single-threaded WASI has no thread-exit hooks.
        .filter(|f| !((windows || wasi_single_threaded) && f == "src/cxa_thread_atexit.cpp"))
        .collect()
}

fn build(clang: &clang::Clang, pack: &Path, target: &Target, out: &Path) -> Result<()> {
    let cxx_files = filter_cxx_files(file_list(pack, "libcxx-files.txt")?, target);
    let abi_files = filter_abi_files(file_list(pack, "libcxxabi-files.txt")?, target);

    let mut common = clang.target_flags(target, Some(pack))?;
    common.extend(
        [
            "-w",
            "-O2",
            "-DNDEBUG",
            "-std=c++23",
            "-fvisibility=hidden",
            "-fvisibility-inlines-hidden",
            "-D_LIBCPP_BUILDING_LIBRARY",
        ]
        .map(String::from),
    );
    if !matches!(target.libc, Libc::Mingw | Libc::Wasi) {
        common.push("-fPIC".into());
    }
    let inc = |dirs: &[&str]| -> Vec<String> {
        dirs.iter()
            .flat_map(|d| ["-I".to_string(), pack.join(d).display().to_string()])
            .collect()
    };
    let mut cxx_flags = common.clone();
    cxx_flags.extend(
        [
            "-DLIBC_NAMESPACE=__llvm_libc_common_utils",
            "-DLIBCXX_BUILDING_LIBCXXABI",
            "-D_LIBCPP_HAS_NO_PRAGMA_SYSTEM_HEADER",
            "-faligned-allocation",
        ]
        .map(String::from),
    );
    cxx_flags.extend(inc(&[
        "libcxx/include",
        "libcxxabi/include",
        "libcxx/src",
        "libcxx/libc",
    ]));
    let mut abi_flags = common;
    abi_flags.extend(["-D_LIBCXXABI_BUILDING_LIBRARY", "-fstrict-aliasing"].map(String::from));
    if target.libc == Libc::Wasi && !target.is_wasi_threads() {
        abi_flags.push("-D_LIBCXXABI_HAS_NO_THREADS".into());
    }
    // glibc gained __cxa_thread_atexit_impl in 2.18.
    match target.libc {
        Libc::Glibc(v) if v < GlibcVersion::new(2, 18, 0) => {}
        Libc::Glibc(_) | Libc::Darwin => abi_flags.push("-DHAVE___CXA_THREAD_ATEXIT_IMPL".into()),
        _ => {}
    }
    abi_flags.extend(inc(&["libcxxabi/include", "libcxx/include", "libcxx/src"]));

    let objs_dir = out.join("obj");
    fs::create_dir_all(&objs_dir)?;
    let mut jobs: Vec<(String, PathBuf, &Vec<String>, bool)> = Vec::new();
    for f in &cxx_files {
        jobs.push((
            format!("libcxx/{f}"),
            objs_dir.join(obj_name("cxx", f)),
            &cxx_flags,
            false,
        ));
    }
    for f in &abi_files {
        jobs.push((
            format!("libcxxabi/{f}"),
            objs_dir.join(obj_name("abi", f)),
            &abi_flags,
            true,
        ));
    }

    eprintln!(
        "cargo-portable: building libc++ for {target} ({} files, once)",
        jobs.len()
    );
    let queue = Mutex::new(jobs.iter());
    let errors = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let Some((src, obj, flags, _)) = queue.lock().unwrap().next() else {
                        break;
                    };
                    let res = clang
                        .command()
                        .args(flags.iter())
                        .arg("-c")
                        .arg(pack.join(src))
                        .arg("-o")
                        .arg(obj)
                        .output();
                    match res {
                        Ok(o) if o.status.success() => {}
                        Ok(o) => errors
                            .lock()
                            .unwrap()
                            .push(format!("{src}:\n{}", String::from_utf8_lossy(&o.stderr))),
                        Err(e) => errors
                            .lock()
                            .unwrap()
                            .push(format!("{src}: failed to run clang: {e}")),
                    }
                }
            });
        }
    });
    let errors = errors.into_inner().unwrap();
    if !errors.is_empty() {
        let first: String = errors
            .iter()
            .take(3)
            .map(|e| e.chars().take(2000).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        bail!(
            "building libc++ for {target} failed in {} files:\n{first}",
            errors.len()
        );
    }

    let kind = if target.libc == Libc::Darwin {
        ar::Kind::Darwin
    } else {
        ar::Kind::Gnu
    };
    let read = |abi: bool| -> Result<Vec<(String, Vec<u8>)>> {
        jobs.iter()
            .filter(|j| j.3 == abi)
            .map(|j| {
                Ok((
                    j.1.file_name().unwrap().to_string_lossy().into_owned(),
                    fs::read(&j.1)?,
                ))
            })
            .collect()
    };
    let (cxx, abi) = (read(false)?, read(true)?);
    ar::write(&out.join("libc++abi.a"), &abi, kind)?;
    let mut all = cxx;
    all.extend(abi);
    ar::write(&out.join("libc++.a"), &all, kind)?;
    fs::remove_dir_all(&objs_dir)?;
    Ok(())
}

fn obj_name(prefix: &str, src: &str) -> String {
    format!(
        "{prefix}-{}.o",
        src.trim_start_matches("src/")
            .replace('/', "_")
            .trim_end_matches(".cpp")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn filters_cxx_and_abi_files_per_target() {
        let all_cxx = s(&[
            "src/vector.cpp",
            "src/filesystem/operations.cpp",
            "src/filesystem/path.cpp",
            "src/support/win32/support.cpp",
            "src/atomic.cpp",
            "src/mutex.cpp",
            "src/thread.cpp",
        ]);
        let all_abi = s(&[
            "src/cxa_guard.cpp",
            "src/cxa_exception.cpp",
            "src/cxa_personality.cpp",
            "src/cxa_noexception.cpp",
            "src/cxa_thread_atexit.cpp",
        ]);

        let wasip1 = Target::parse("wasm32-wasip1").unwrap();
        assert_eq!(
            filter_cxx_files(all_cxx.clone(), &wasip1),
            s(&["src/vector.cpp"])
        );
        assert_eq!(
            filter_abi_files(all_abi.clone(), &wasip1),
            s(&["src/cxa_guard.cpp", "src/cxa_noexception.cpp"])
        );

        let wasi_threads = Target::parse("wasm32-wasip1-threads").unwrap();
        assert_eq!(
            filter_cxx_files(all_cxx.clone(), &wasi_threads),
            s(&[
                "src/vector.cpp",
                "src/atomic.cpp",
                "src/mutex.cpp",
                "src/thread.cpp"
            ])
        );
        assert_eq!(
            filter_abi_files(all_abi.clone(), &wasi_threads),
            s(&[
                "src/cxa_guard.cpp",
                "src/cxa_noexception.cpp",
                "src/cxa_thread_atexit.cpp"
            ])
        );

        let linux = Target::parse("x86_64-unknown-linux-gnu.2.17").unwrap();
        assert_eq!(
            filter_cxx_files(all_cxx.clone(), &linux),
            s(&[
                "src/vector.cpp",
                "src/filesystem/operations.cpp",
                "src/filesystem/path.cpp",
                "src/atomic.cpp",
                "src/mutex.cpp",
                "src/thread.cpp"
            ])
        );
        assert_eq!(
            filter_abi_files(all_abi.clone(), &linux),
            s(&[
                "src/cxa_guard.cpp",
                "src/cxa_exception.cpp",
                "src/cxa_personality.cpp",
                "src/cxa_thread_atexit.cpp"
            ])
        );

        let mingw = Target::parse("x86_64-pc-windows-gnu").unwrap();
        assert_eq!(filter_cxx_files(all_cxx, &mingw).len(), 7);
        assert_eq!(
            filter_abi_files(all_abi, &mingw),
            s(&[
                "src/cxa_guard.cpp",
                "src/cxa_exception.cpp",
                "src/cxa_personality.cpp"
            ])
        );
    }
}

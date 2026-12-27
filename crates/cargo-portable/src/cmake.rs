//! CMake toolchain file generation for cross-compilation targets.

use std::path::Path;

use anyhow::Result;
use cross_sysroot::{Libc, Target};

use crate::Tool;
use crate::setup::target_env_keys;

/// Write a CMake toolchain file for `target` using the wrappers in `dir`.
/// `CMAKE_FIND_ROOT_PATH` keeps `find_path` and `find_library` from finding
/// the host's own headers and libraries, which they otherwise do for every
/// target, even with the cmake crate's own cross settings.
pub(crate) fn write_cmake_toolchain(
    path: &Path,
    target: &Target,
    native: bool,
    dir: &Path,
    root: Option<&Path>,
    native_prefix: Option<&Path>,
    mt: Option<&Path>,
) -> Result<()> {
    let elf_processor = match target.arch() {
        "riscv32gc" => "riscv32",
        "riscv64gc" | "riscv64a23" => "riscv64",
        "powerpc64le" => "ppc64le",
        a if a.starts_with("armv7") => "armv7l",
        a => a,
    };
    let (system, processor) = match target.libc {
        Libc::Android(_) => return Ok(()),
        Libc::Darwin => (
            "Darwin",
            if target.arch() == "aarch64" {
                "arm64"
            } else {
                target.arch()
            },
        ),
        Libc::Wasi => ("WASI", "wasm32"),
        Libc::Mingw | Libc::Msvc => (
            "Windows",
            match target.arch() {
                "x86_64" => "AMD64",
                "aarch64" => "ARM64",
                "i686" | "i586" => "x86",
                a => a,
            },
        ),
        Libc::Bsd(os, ..) => (
            match os {
                cross_sysroot::Bsd::FreeBsd => "FreeBSD",
                cross_sysroot::Bsd::NetBsd => "NetBSD",
                cross_sysroot::Bsd::OpenBsd => "OpenBSD",
                cross_sysroot::Bsd::DragonFly => "DragonFly",
            },
            elf_processor,
        ),
        Libc::Glibc(_) if target.is_hurd() => ("GNU", elf_processor),
        Libc::Glibc(_) | Libc::Musl | Libc::Ohos => ("Linux", elf_processor),
        Libc::Haiku => ("Haiku", elf_processor),
        Libc::Solarish(_) => ("SunOS", elf_processor),
    };
    let cmake_path = |p: &Path| p.display().to_string().replace('\\', "/");
    let tool = |t: Tool| cmake_path(&dir.join(t.exe_name()));
    // musl has no sysroot of its own; any directory without headers works
    // as the root.
    let root = cmake_path(root.unwrap_or(dir));
    let (cc, cxx) = Tool::compilers(target);
    let mut text = format!(
        "# Written by cargo-portable for {target}.\n\
         set(CMAKE_SYSTEM_NAME {system})\n\
         set(CMAKE_SYSTEM_PROCESSOR {processor})\n\
         set(CMAKE_C_COMPILER \"{}\")\n\
         set(CMAKE_CXX_COMPILER \"{}\")\n\
         set(CMAKE_AR \"{}\")\n\
         set(CMAKE_RANLIB \"{}\")\n\
         set(CMAKE_FIND_ROOT_PATH \"{}\")\n\
         set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)\n\
         set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)\n\
         set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)\n\
         set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)\n",
        tool(cc),
        tool(cxx),
        tool(Tool::Ar),
        tool(Tool::Ranlib),
        root,
    );
    if target.libc != Libc::Wasi {
        let keys = target_env_keys("NM", target, native).join(" ");
        text.push_str(&format!(
            r#"foreach(_nm_key {keys})
  if(DEFINED ENV{{${{_nm_key}}}})
    set(CMAKE_NM "$ENV{{${{_nm_key}}}}" CACHE FILEPATH "Target nm")
    break()
  endif()
endforeach()
set(CMAKE_NM "{}" CACHE FILEPATH "Target nm")
"#,
            tool(Tool::Nm)
        ));
    }
    if let Some(prefix) = native_prefix {
        let prefix = cmake_path(prefix).replace('$', "\\$");
        text.push_str(&format!(
            r#"list(INSERT CMAKE_FIND_ROOT_PATH 0 "{prefix}")
list(INSERT CMAKE_LIBRARY_PATH 0 "{prefix}/lib" "{prefix}/lib64")
list(INSERT CMAKE_INCLUDE_PATH 0 "{prefix}/include")
set(PKG_CONFIG_EXECUTABLE "{}" CACHE FILEPATH "Target pkg-config")
set(PKG_CONFIG_USE_CMAKE_PREFIX_PATH FALSE)
"#,
            tool(Tool::PkgConfig)
        ));
    }
    // cmake-rs puts registered dependencies' OUT_DIRs on CMAKE_PREFIX_PATH.
    // Allow those target builds without importing the host's other prefixes.
    text.push_str(&format!(
        r#"file(TO_CMAKE_PATH "$ENV{{CMAKE_PREFIX_PATH}}" _portable_prefixes)
foreach(_prefix IN LISTS _portable_prefixes)
  if(_prefix MATCHES "/{}/[^/]+/build/.+/out$")
    list(APPEND CMAKE_FIND_ROOT_PATH "${{_prefix}}")
  endif()
endforeach()
unset(_portable_prefixes)
"#,
        target.triple
    ));
    if target.libc == Libc::Msvc {
        // CMake picks the debug runtime for Debug builds, which the SDK
        // lacks and Rust never links.
        // Rust's runtime, as cc-rs picks it: `+crt-static` reaches cmake-rs
        // through Cargo's CARGO_CFG_TARGET_FEATURE.
        text.push_str(
            "if(NOT DEFINED CMAKE_MSVC_RUNTIME_LIBRARY)\n  \
             if(\"$ENV{CARGO_CFG_TARGET_FEATURE}\" MATCHES \"(^|,)crt-static(,|$)\")\n    \
             set(CMAKE_MSVC_RUNTIME_LIBRARY MultiThreaded)\n  \
             else()\n    \
             set(CMAKE_MSVC_RUNTIME_LIBRARY MultiThreadedDLL)\n  \
             endif()\n\
             endif()\n",
        );
        // Pre-3.15 projects ignore CMAKE_MSVC_RUNTIME_LIBRARY. Windows-Clang
        // would bake msvcrtd into the Debug flags before our wrapper can
        // choose the CRT. Set only the default, respecting explicit flags.
        text.push_str(
            r#"if(POLICY CMP0091)
  cmake_policy(GET CMP0091 _portable_crt_policy)
  if(NOT _portable_crt_policy STREQUAL "NEW")
    foreach(lang C CXX)
      set(CMAKE_${lang}_FLAGS_DEBUG "/Od /Z7" CACHE STRING "Debug flags")
    endforeach()
  endif()
  unset(_portable_crt_policy)
endif()
"#,
        );
        // CMake's vs_link_exe needs the manifest tool even for compiler
        // checks. On Unix `mt` usually controls a tape drive.
        if let Some(mt) = mt {
            text.push_str(&format!(
                "set(CMAKE_MT \"{}\" CACHE FILEPATH \"Manifest tool\")\n",
                cmake_path(mt)
            ));
        }
        // CMake enables RC even without resources. Leave llvm-rc unresolved
        // if missing so only builds with .rc files need it. Windows-Clang
        // checks RC's name before CMake parses $RC to enable preprocessing.
        let rc = cross_sysroot::toolchain::which_versioned("llvm-rc")
            .or_else(|| cross_sysroot::toolchain::which("rc"))
            .map(|p| cmake_path(&p))
            .unwrap_or_else(|| "llvm-rc".into());
        text.push_str(&format!(
            r#"set(CMAKE_LINKER "{}")
if(NOT CMAKE_RC_COMPILER)
  if("$ENV{{RC}}" STREQUAL "")
    set(CMAKE_RC_COMPILER "{rc}")
  else()
    set(CMAKE_RC_COMPILER_INIT "$ENV{{RC}}")
  endif()
endif()
"#,
            tool(Tool::LldLink)
        ));
    }
    if target.libc == Libc::Darwin {
        // Otherwise CMake on macOS asks xcrun for Xcode's SDK.
        text.push_str(&format!("set(CMAKE_OSX_SYSROOT \"{root}\")\n"));
        if let Some(version) = target.macos_version {
            text.push_str(&format!("set(CMAKE_OSX_DEPLOYMENT_TARGET \"{version}\")\n"));
        }
    }
    crate::atomic_file::write_if_changed(path, text.as_bytes(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn cmake_export_respects_umask_and_preserves_existing_mode() -> anyhow::Result<()> {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let path = dir.join("toolchain.cmake");
        let reference = dir.join("regular");
        fs::write(&reference, b"")?;
        let target = Target::parse("aarch64-unknown-linux-gnu")?;
        let export = || write_cmake_toolchain(&path, &target, false, dir, Some(dir), None, None);
        export()?;
        assert_eq!(
            fs::metadata(&path)?.permissions(),
            fs::metadata(reference)?.permissions()
        );
        fs::write(&path, b"stale")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o660))?;
        export()?;
        assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o660);
        Ok(())
    }

    #[test]
    fn cmake_toolchain_sets_system_name_and_processor() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let cases = [
            ("x86_64-unknown-freebsd.14", "FreeBSD", "x86_64"),
            ("i686-unknown-hurd-gnu", "GNU", "i686"),
            ("aarch64-unknown-freebsd", "FreeBSD", "aarch64"),
            ("x86_64-unknown-netbsd.10.1", "NetBSD", "x86_64"),
            ("riscv64gc-unknown-linux-gnu.2.29", "Linux", "riscv64"),
            ("riscv64a23-unknown-linux-gnu.2.39", "Linux", "riscv64"),
            ("aarch64-apple-darwin", "Darwin", "arm64"),
            ("aarch64-pc-windows-gnullvm", "Windows", "ARM64"),
            ("x86_64-pc-windows-msvc", "Windows", "AMD64"),
            ("wasm32-wasip1", "WASI", "wasm32"),
            ("wasm32-wasip2", "WASI", "wasm32"),
            ("wasm32-wasip1-threads", "WASI", "wasm32"),
        ];
        for (spec, system, proc) in cases {
            let t = Target::parse(spec).unwrap();
            let tc = dir.join(format!("{spec}.cmake"));
            write_cmake_toolchain(&tc, &t, false, dir, Some(dir), None, None).unwrap();
            let text = std::fs::read_to_string(&tc).unwrap();
            assert!(
                text.contains(&format!("set(CMAKE_SYSTEM_NAME {system})\n")),
                "{spec}: {text}"
            );
            assert!(
                text.contains(&format!("set(CMAKE_SYSTEM_PROCESSOR {proc})\n")),
                "{spec}: {text}"
            );
            assert_eq!(
                text.contains("CMAKE_OSX_SYSROOT"),
                t.libc == Libc::Darwin,
                "{spec}"
            );
        }
    }
}

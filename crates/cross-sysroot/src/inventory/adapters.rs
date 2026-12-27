//! Measure only native runtime candidates, not SDK contents. Layout alone
//! never establishes a source revision, license or notice.
use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use super::{Basis, Inventory, Material, Role, Source, fs, hex_sha256, verified};
use crate::{Libc, Target, Toolchain, android, darwin, env_vars, mingw, msvc_sdk};

impl Inventory {
    /// Returns whether the standalone compiler-rt cache applies.
    pub(super) fn installed(
        &mut self,
        tc: &Toolchain,
        target: &Target,
        root: &Path,
    ) -> Result<bool> {
        match target.libc {
            Libc::Wasi => {
                let dir = tc.target_libdir(&target.triple).join("self-contained");
                self.files(
                    &dir,
                    "self-contained",
                    "wasi-libc",
                    &[
                        ("crt1-command.o", Role::Startup),
                        ("crt1-reactor.o", Role::Startup),
                        ("libc.a", Role::Libc),
                        ("libwasi-emulated-mman.a", Role::StaticRuntime),
                        ("libwasi-emulated-process-clocks.a", Role::StaticRuntime),
                        ("libwasi-emulated-getpid.a", Role::StaticRuntime),
                        ("libwasi-emulated-signal.a", Role::StaticRuntime),
                    ],
                )?;
                self.require("self-contained/crt1-command.o");
                self.require("self-contained/libc.a");
            }
            Libc::Mingw => self.mingw(tc, target, root)?,
            Libc::Msvc => self.msvc(target, root)?,
            Libc::Darwin => {
                let sdk = if let Some(dir) = env::var_os(env_vars::SDKROOT) {
                    PathBuf::from(dir)
                } else if let Some(dir) = self.cached(root, darwin::sdk_inputs(target, &[])?.0)? {
                    dir
                } else {
                    return Ok(true);
                };
                self.files(
                    &sdk.join("usr/lib"),
                    "sdk/usr/lib",
                    "libSystem",
                    &[
                        ("libSystem.tbd", Role::LinkStub),
                        ("libc.tbd", Role::LinkStub),
                        ("libm.tbd", Role::LinkStub),
                        ("libpthread.tbd", Role::LinkStub),
                        ("libdl.tbd", Role::LinkStub),
                    ],
                )?;
                self.require("sdk/usr/lib/libSystem.tbd");
            }
            Libc::Android(api) => {
                let portable = android::portable_for(target)?;
                let sdk = if portable {
                    if let Some(dir) = android::local_root(target, api)? {
                        dir
                    } else if let Some(dir) = self.cached(root, android::pack_key())? {
                        dir
                    } else {
                        return Ok(true);
                    }
                } else {
                    if env::var_os(env_vars::ANDROID_NDK_HOME).is_none_or(|v| v.is_empty()) {
                        self.gaps.insert("missing Android NDK".into());
                        return Ok(false);
                    }
                    android::locate(api)?
                };
                self.android(target, api, &sdk, portable)?;
                if portable {
                    if let Some(dir) = self.cached(root, android::runtime_key(target))? {
                        self.generated(target, &dir, "", None)?;
                    }
                } else {
                    self.ndk_builtins(target, &sdk)?;
                    self.prepared = !self.materials.is_empty();
                    return Ok(false);
                }
            }
            _ => bail!("runtime inventory is not supported for {target}"),
        }
        self.prepared = !self.materials.is_empty();
        Ok(true)
    }

    fn cached(&mut self, root: &Path, key: String) -> Result<Option<PathBuf>> {
        let dir = root.join(&key);
        if verified(&dir, key)? {
            Ok(Some(dir))
        } else {
            self.gaps
                .insert("no matching prepared runtime receipt".into());
            Ok(None)
        }
    }

    fn require(&mut self, key: &str) {
        if !self.materials.contains_key(key) {
            self.gaps
                .insert(format!("missing runtime candidate: {key}"));
        }
    }

    fn files(
        &mut self,
        dir: &Path,
        prefix: &str,
        component: &'static str,
        files: &[(&str, Role)],
    ) -> Result<()> {
        for &(name, role) in files {
            let path = dir.join(name);
            if !path.try_exists()? {
                continue;
            }
            let key = format!("{prefix}/{name}");
            let sha256 = hex_sha256(&fs::read(&path)?);
            self.paths.insert(key.clone(), path);
            self.materials.insert(
                key,
                Material {
                    role,
                    sha256,
                    source: Some(Source::new(component, Basis::ToolchainLayout)),
                    members: vec![],
                },
            );
            self.gaps.insert(format!(
                "{component}: unverified source revision and notice"
            ));
        }
        Ok(())
    }

    fn mingw(&mut self, tc: &Toolchain, target: &Target, root: &Path) -> Result<()> {
        let Some(dir) = self.cached(root, mingw::cache_key(tc, target))? else {
            return Ok(());
        };
        let rust = tc.target_libdir(&target.triple);
        for name in ["crt2.o", "dllcrt2.o", "rsbegin.o", "rsend.o"] {
            let (base, prefix, role) = if name.starts_with("rs") {
                (rust.clone(), "rustlib", Role::CrtBeginEnd)
            } else {
                (rust.join("self-contained"), "self-contained", Role::Startup)
            };
            if dir.join(name).try_exists()? {
                self.files(&dir, "sysroot", "MinGW", &[(name, role)])?;
            } else {
                self.files(&base, prefix, "Rust MinGW", &[(name, role)])?;
                if role == Role::Startup {
                    self.require(&format!("{prefix}/{name}"));
                }
            }
        }
        self.files(
            &dir,
            "sysroot",
            "MinGW",
            &[
                ("libmingw32.a", Role::StaticRuntime),
                ("libmingwex.a", Role::StaticRuntime),
                ("libmoldname.a", Role::StaticRuntime),
                ("libmsvcrt.a", Role::MixedRuntime),
                ("libpthread.a", Role::StaticRuntime),
                ("libwinpthread.a", Role::StaticRuntime),
                ("libkernel32.a", Role::LinkStub),
                ("libadvapi32.a", Role::LinkStub),
                ("libshell32.a", Role::LinkStub),
                ("libuser32.a", Role::LinkStub),
            ],
        )?;
        self.files(
            &dir,
            "sysroot",
            "libgcc",
            &[
                ("libgcc.a", Role::StaticRuntime),
                ("libgcc_eh.a", Role::Unwinder),
            ],
        )?;
        self.files(
            &dir,
            "sysroot",
            "libunwind",
            &[("libunwind.a", Role::Unwinder)],
        )?;
        for (name, role) in [
            ("libportable_atomic.a", Role::Nonshared),
            ("libportable_personality.a", Role::Personality),
        ] {
            let path = dir.join(name);
            if path.try_exists()? {
                let key = format!("sysroot/{name}");
                self.archive(target, &key, role, &fs::read(&path)?)?;
                self.paths.insert(key, path);
            }
        }
        Ok(())
    }

    fn msvc(&mut self, target: &Target, root: &Path) -> Result<()> {
        let sdk = if env::var_os(msvc_sdk::SDK_ENV).is_some_and(|d| !d.is_empty()) {
            msvc_sdk::locate(target)?
        } else {
            let Some(key) = msvc_sdk::current_key(root, msvc_sdk::arch_dir(target)?)? else {
                self.gaps.insert("missing MSVC SDK".into());
                return Ok(());
            };
            let Some(dir) = self.cached(root, key)? else {
                return Ok(());
            };
            dir
        };
        let dirs = msvc_sdk::lib_dirs(&sdk, target)?;
        self.files(
            &dirs[0],
            "msvc/crt",
            "Visual C++ runtime",
            &[
                ("libcmt.lib", Role::StaticRuntime),
                ("libcpmt.lib", Role::StaticRuntime),
                ("libvcruntime.lib", Role::StaticRuntime),
                ("oldnames.lib", Role::StaticRuntime),
                ("msvcrt.lib", Role::MixedRuntime),
                ("msvcprt.lib", Role::MixedRuntime),
                ("vcruntime.lib", Role::MixedRuntime),
            ],
        )?;
        self.files(
            &dirs[1],
            "msvc/um",
            "Windows SDK",
            &[("kernel32.lib", Role::LinkStub)],
        )?;
        self.files(
            &dirs[2],
            "msvc/ucrt",
            "Universal CRT",
            &[
                ("ucrt.lib", Role::LinkStub),
                ("libucrt.lib", Role::StaticRuntime),
            ],
        )?;
        self.require("msvc/crt/msvcrt.lib");
        self.require("msvc/crt/libcmt.lib");
        self.require("msvc/ucrt/ucrt.lib");
        Ok(())
    }

    fn android(&mut self, target: &Target, api: u32, sdk: &Path, portable: bool) -> Result<()> {
        let provider = if portable {
            "android-portable"
        } else {
            "android-ndk"
        };
        // NDK library directories use arm, unlike Clang's armv7a target and the portable pack.
        let lib = if !portable && android::ndk_triple(target) == "armv7a-linux-androideabi" {
            sdk.join("usr/lib/arm-linux-androideabi")
        } else {
            android::lib_dir(sdk, target)
        };
        let platform = lib.join(api.to_string());
        let prefix = format!("{provider}/{api}");
        self.files(
            &platform,
            &prefix,
            "Bionic",
            &[
                ("crtbegin_dynamic.o", Role::CrtBeginEnd),
                ("crtbegin_so.o", Role::CrtBeginEnd),
                ("crtend_android.o", Role::CrtBeginEnd),
                ("crtend_so.o", Role::CrtBeginEnd),
                ("libc.so", Role::LinkStub),
                ("libdl.so", Role::LinkStub),
                ("libm.so", Role::LinkStub),
            ],
        )?;
        self.require(&format!("{prefix}/libc.so"));
        self.require(&format!("{prefix}/crtbegin_dynamic.o"));
        self.files(
            &lib,
            provider,
            "libunwind",
            &[("libunwind.a", Role::Unwinder)],
        )?;
        if portable {
            self.require(&format!("{provider}/libunwind.a"));
        } else {
            self.files(
                &platform,
                &prefix,
                "Bionic",
                &[("crtbegin_static.o", Role::CrtBeginEnd)],
            )?;
            self.files(
                &lib,
                provider,
                "Bionic",
                &[
                    ("libc.a", Role::Libc),
                    ("libm.a", Role::StaticRuntime),
                    ("libdl.a", Role::StaticRuntime),
                ],
            )?;
            self.files(
                &lib,
                provider,
                "NDK libc++",
                &[
                    ("libc++_shared.so", Role::SharedRuntime),
                    ("libc++_static.a", Role::StaticRuntime),
                    ("libc++abi.a", Role::StaticRuntime),
                ],
            )?;
        }
        Ok(())
    }

    // `--print-libgcc-file-name` is not read-only discovery. Only consider
    // the target-specific builtins in numeric Clang resource directories.
    fn ndk_builtins(&mut self, target: &Target, sdk: &Path) -> Result<()> {
        let arch = match target.arch() {
            "arm" | "armv7" | "thumbv7neon" => "arm",
            arch => arch,
        };
        let name = format!("libclang_rt.builtins-{arch}-android.a");
        let resources = sdk.parent().unwrap().join("lib/clang");
        if resources.try_exists()? {
            for entry in fs::read_dir(resources)? {
                let entry = entry?;
                let Ok(version) = entry.file_name().into_string() else {
                    continue;
                };
                if version.parse::<u32>().is_ok() && entry.path().is_dir() {
                    self.files(
                        &entry.path().join("lib/linux"),
                        &format!("android-ndk/clang/{version}"),
                        "NDK compiler-rt",
                        &[(&name, Role::CompilerRt)],
                    )?;
                }
            }
        }
        self.gaps
            .insert("NDK compiler-rt selection not verified without the Clang driver".into());
        Ok(())
    }
}

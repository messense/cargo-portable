//! Standalone C and C++ for core WebAssembly, without WASI or target rust-std.

use std::process::ExitCode;

use anyhow::{Result, ensure};
use cross_sysroot::{Toolchain, clang};

use super::{DriverArgs, args, compile_and_link};
use crate::{env_vars, link, run_child};

impl DriverArgs {
    pub const WASM: &str = "wasm32-unknown-unknown";

    pub fn run_wasm(self) -> Result<ExitCode> {
        self.run_wasm_driver(false)
    }

    pub fn run_wasm_driver(mut self, cxx: bool) -> Result<ExitCode> {
        ensure!(
            self.native_prefix.is_none(),
            "freestanding WebAssembly does not support --native-prefix; pass explicit -I and -L paths"
        );
        self.normalize_cpu("wasm32");
        if let Some(query) = super::query::Query::driver_query(&self.args) {
            return query.print_standalone(Self::WASM, None, &self.args);
        }
        let mut builtin_headers = true;
        let mut suppress_libc = true;
        let mut suppress_cxx = true;
        for (_, group) in args::groups(&self.args) {
            let flag = group[0].as_str();
            ensure!(
                group.len() > args::operands(flag),
                "missing operand for {flag}"
            );
            ensure!(
                !matches!(flag, "-m64" | "-fhosted" | "-shared" | "-pie" | "-pthread"),
                "{flag} conflicts with freestanding wasm32"
            );
            builtin_headers &= !matches!(flag, "-nostdinc" | "-nobuiltininc");
            suppress_libc &= !matches!(flag, "-nostdinc" | "-nostdlibinc");
            suppress_cxx &= !matches!(flag, "-nostdinc" | "-nostdinc++" | "-nostdlibinc");
        }
        let step = args::one_step(&self.args);
        for &(index, language) in &step.sources {
            let input = &self.args[index];
            let supported = match language {
                Some(lang) => matches!(
                    lang,
                    "c" | "cpp-output"
                        | "c-header"
                        | "c++"
                        | "c++-cpp-output"
                        | "c++-header"
                        | "assembler"
                        | "assembler-with-cpp"
                ),
                None => {
                    input == "-"
                        || matches!(
                            input.rsplit('.').next(),
                            Some(
                                "c" | "i"
                                    | "s"
                                    | "S"
                                    | "sx"
                                    | "asm"
                                    | "cc"
                                    | "cp"
                                    | "cpp"
                                    | "CPP"
                                    | "cxx"
                                    | "c++"
                                    | "C"
                                    | "ii"
                            )
                        )
                }
            };
            ensure!(
                supported,
                "freestanding wasm32 supports only C, C++ and assembly inputs, not {input}"
            );
        }
        let compile = |clang: &clang::Clang| {
            let mut cmd = clang.isolated_command();
            if cxx {
                cmd.arg("--driver-mode=g++");
            }
            // These defaults also cover C++ selected by extension or -x in cc.
            // Explicit user flags follow them and can opt back into a runtime.
            cmd.args(["-fno-exceptions", "-fno-rtti", "-fno-threadsafe-statics"]);
            if suppress_cxx {
                cmd.arg("-nostdinc++");
            }
            cmd.args(["-target", Self::WASM, "-ffreestanding"])
                .env_remove(env_vars::CPATH)
                .env_remove(env_vars::C_INCLUDE_PATH)
                .env_remove(env_vars::CPLUS_INCLUDE_PATH);
            if suppress_libc {
                cmd.arg("-nostdlibinc");
            }
            if builtin_headers && let Some(dir) = &clang.zig_builtins {
                cmd.arg("-isystem").arg(dir);
            }
            cmd
        };
        if args::is_compile_only(&self.args) {
            let clang = clang::for_triple_driver(Self::WASM, None, crate::warn_fallback)?;
            return run_child(
                compile(&clang).args(args::clang_args(&self.args, false)),
                true,
            );
        }

        let rust = Toolchain::probe_for_driver()?;
        let link = |objects: Vec<String>| {
            let inputs = link::wasm_inputs(&objects);
            let mut cmd = rust.toolchain().lld("wasm");
            if !link::is_relocatable(&inputs)
                && !link::options(&inputs).any(|(a, _)| {
                    matches!(a, "--no-entry" | "--entry" | "-e") || a.starts_with("--entry=")
                })
            {
                cmd.arg("--no-entry");
            }
            run_child(cmd.args(inputs), false)
        };
        if step.sources.is_empty() {
            return link(args::link_args(self.args));
        }
        let clang = clang::for_triple_driver(Self::WASM, Some(&rust), crate::warn_fallback)?;
        compile_and_link(
            &self.args,
            step,
            |_, _| Ok(compile(&clang)),
            |mut cmd| run_child(&mut cmd, false),
            link,
        )
    }
}

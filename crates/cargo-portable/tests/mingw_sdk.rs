use std::fs;
use std::process::Command;

use cross_sysroot::{Target, Toolchain, clang};
use object::Object as _;

#[test]
fn libcxx_locale_accepts_symbolic_vista_before_windows_h() {
    let target = Target::parse("x86_64-pc-windows-gnu").unwrap();
    let Ok(cc) = clang::find(&target) else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("portable-locale-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("locale.cc"),
        "#include <locale>\n#include <windows.h>\nstatic_assert(_WIN32_WINNT == 0x0600, \"Vista\");\n",
    )
    .unwrap();
    let out = cc
        .compile_command(&target, true)
        .unwrap()
        .current_dir(&dir)
        .args([
            "-D_WIN32_WINNT=_WIN32_WINNT_VISTA",
            "-fsyntax-only",
            "locale.cc",
        ])
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn virtual_alloc_from_app_is_a_lazy_api_set_import() {
    let tc = Toolchain::detect().unwrap();
    for triple in ["x86_64-pc-windows-gnu", "i686-pc-windows-gnu"] {
        let target = Target::parse(triple).unwrap();
        if tc.check_target_installed(triple).is_err() || clang::find(&target).is_err() {
            continue;
        }
        let dir =
            std::env::temp_dir().join(format!("portable-memory-{triple}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (uses_api, body) in [
            (
                true,
                "VirtualAlloc2FromApp(0, 0, 4096, MEM_RESERVE, PAGE_READWRITE, 0, 0) == 0",
            ),
            (false, "0"),
        ] {
            fs::write(
                dir.join("main.c"),
                format!("#include <windows.h>\nint main(void) {{ return {body}; }}\n"),
            )
            .unwrap();
            let out = Command::new(env!("CARGO_BIN_EXE_cargo-portable"))
                .current_dir(&dir)
                .args(["cc", "--target", triple, "main.c", "-o", "main.exe"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{triple}: {out:?}");
            let bytes = fs::read(dir.join("main.exe")).unwrap();
            let file = object::File::parse(&*bytes).unwrap();
            let imports = file.imports().unwrap();
            assert_eq!(
                imports.iter().any(|i| {
                    i.name() == b"VirtualAlloc2FromApp"
                        && i.library()
                            .eq_ignore_ascii_case(b"api-ms-win-core-memory-l1-1-6.dll")
                }),
                uses_api,
                "{triple}: {imports:?}"
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

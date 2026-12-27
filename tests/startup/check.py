"""Opt-in Linux GNU startup conformance matrix. See README.md for inputs."""

import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


HERE = Path(__file__).resolve().parent
TRACE = b"PQDABML21bad"


def check_elf(label, binary, interp, baseline):
    elf = subprocess.check_output(
        ["readelf", "-W", "-hldV", "--dyn-syms", binary], text=True
    )
    versions = set(re.findall(r"Name: GLIBC_(\S+)", elf))
    imports = re.findall(r"UND\s+__libc_start_main@(\S+)", elf)
    print(label, imports, sorted(versions))
    return (
        re.search(r"Type:\s+DYN\b", elf)
        and re.search(r"Entry point address:\s+0x[1-9a-f]", elf)
        and f"[Requesting program interpreter: {interp}]" in elf
        and (label == "rust" or re.search(r"\(PREINIT_ARRAYSZ\)\s+16 \(bytes\)", elf))
        and imports == [f"GLIBC_{baseline}"]
        and versions
        and all(
            re.fullmatch(r"\d+(\.\d+)+", v)
            and tuple(map(int, v.split("."))) <= (2, 28, 0)
            for v in versions
        )
    )


def matrix(portable, packages, work, arch, deb, interp, baseline, modern):
    target = f"{arch}-unknown-linux-gnu"
    spec = ["--target", target + ".2.28"]
    old = packages / deb / "lib" / f"{arch}-linux-gnu"
    dev = packages / deb / "usr/lib" / f"{arch}-linux-gnu"
    runner = [] if deb == "amd64" else [shutil.which("qemu-aarch64")]
    if None in runner:
        sys.exit("qemu-aarch64 is required on PATH")
    work.mkdir()
    control = work / "debian" / "probe"
    candidate = work / "portable" / "probe"
    rust = work / target / "debug/probe"
    control.parent.mkdir()
    candidate.parent.mkdir()
    cc = ["clang", "--target=" + target, "-fPIC", "-c", HERE / "probe.c"]
    obj = work / "probe.o"
    dep = work / "dep.so"
    subprocess.run([*cc, "-o", obj], check=True)
    subprocess.run([*cc, "-DDEPENDENCY", "-o", work / "dep.o"], check=True)
    subprocess.run(["ld.lld", "-shared", "-soname", "dep.so", work / "dep.o",
                    old / "libc.so.6", "-o", dep], check=True)
    subprocess.run(["ld.lld", "-pie", "--dynamic-linker", interp, dev / "Scrt1.o",
                    dev / "crti.o", obj, dep, old / "libc.so.6",
                    dev / "libc_nonshared.a", dev / "crtn.o", "-o", control], check=True)
    subprocess.run([portable, "cc", *spec, obj, dep, "-o", candidate], check=True)
    subprocess.run([portable, "build", *spec, "--frozen", "--target-dir", work,
                    "--manifest-path", HERE / "Cargo.toml"], check=True)

    failures = 0
    print(target)
    probes = {"debian": control, "portable": candidate, "rust": rust}
    for label, binary in probes.items():
        if not check_elf(label, binary, interp, baseline):
            print("FAIL ELF", binary)
            failures += 1
    for lib, expected in [(old, "2.28"), (Path(modern), "2.41")]:
        if not (lib / "libgcc_s.so.1").is_file():
            sys.exit(f"missing libgcc_s.so.1 in {lib}")
        loader = [*runner, lib / Path(interp).name, "--library-path", f"{lib}:{work}"]
        isolated = [*loader[:-2], "--inhibit-cache", *loader[-2:]]
        banner = subprocess.check_output([*isolated, lib / "libc.so.6"], env={})
        print(banner.splitlines()[0].decode())
        if f"release version {expected}.".encode() not in banner:
            raise SystemExit(f"expected glibc {expected} in {lib}")
        for label, binary in probes.items():
            cases = [(isolated, "return", b"rust\n", 53)] if binary == rust else [
                (isolated, "return", TRACE, 37), (isolated, "exit", TRACE, 73)
            ]
            # Removing one loader argument shifts the incoming x86-64 stack
            # by eight bytes on glibc 2.28. Rust std needs aligned calls.
            if binary == rust and deb == "amd64" and lib == old:
                cases.append((loader, "return", b"rust\n", 53))
            for command, mode, trace, status in cases:
                result = subprocess.run(
                    [*command, "./probe", "two words", "", mode], cwd=binary.parent,
                    env={"CHECK": "a b=c"}, capture_output=True, timeout=20,
                )
                ok = (result.stdout, result.returncode) == (trace, status)
                print("PASS" if ok else "FAIL", label, mode,
                      result.stdout, result.returncode)
                if not ok:
                    print("expected", trace, status, "stderr:", result.stderr)
                    failures += 1
    return failures


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: check.py PATH_TO_CARGO_PORTABLE EXTRACTED_PACKAGES_DIR")
    os.environ["LC_ALL"] = "C"
    portable, packages = (Path(arg).resolve() for arg in sys.argv[1:])
    subprocess.run([portable, "--version"], check=True)
    with tempfile.TemporaryDirectory() as tmp:
        failures = matrix(portable, packages, Path(tmp) / "x86", "x86_64", "amd64",
                          "/lib64/ld-linux-x86-64.so.2", "2.2.5", "/lib/x86_64-linux-gnu")
        failures += matrix(portable, packages, Path(tmp) / "arm", "aarch64", "arm64",
                           "/lib/ld-linux-aarch64.so.1", "2.17", "/usr/aarch64-linux-gnu/lib")
    if failures:
        sys.exit(f"{failures} conformance failures")

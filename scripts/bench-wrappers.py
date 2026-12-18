#!/usr/bin/env python3
"""Compare two release binaries on x86_64 Linux with Clang and G++ installed.

Run with and without CARGO_PORTABLE_DATA pointing at local header tarballs.
Use --standalone for additional compile, link and cold sysroot cases. Unset
CLANG to measure the default compiler (including embedded Clang if built in).
"""

import argparse
import os
import shlex
import statistics
import subprocess
import tempfile
import time
from contextlib import nullcontext
from pathlib import Path

HOST = "x86_64-unknown-linux-gnu"


def wrappers(binary):
    output = subprocess.check_output(
        [binary, "env", "--target", HOST, "--shell", "sh"],
        text=True,
    )
    for line in output.splitlines():
        if line.startswith("export CC_x86_64_unknown_linux_gnu="):
            return Path(shlex.split(line)[1].split("=", 1)[1]).parent
    raise RuntimeError(f"{binary} did not export CC")


def compare(name, commands, runs, output=None, *, execute=False, cold=False):
    def one(command):
        if output:
            output.unlink(missing_ok=True)
        with tempfile.TemporaryDirectory() if cold else nullcontext() as tmp:
            env = None
            if cold:
                # Share warmed header packs and Clang extraction, not the sysroot.
                base = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache"))
                cache = Path(os.environ.get("CARGO_PORTABLE_CACHE_DIR", base / "cargo-portable"))
                for part in ("data", "clang"):
                    (Path(tmp) / part).symlink_to(cache.absolute() / part)
                env = dict(os.environ, CARGO_PORTABLE_CACHE_DIR=tmp)
            start = time.perf_counter_ns()
            data = subprocess.check_output(command, env=env)
            elapsed = (time.perf_counter_ns() - start) / 1e6
        if output:
            data = output.read_bytes()
        if execute:
            subprocess.run([output], check=True)
        return elapsed, data

    # Warm both binaries and check every sample against the first object or ELF.
    _, reference = one(commands[0])
    if not reference.startswith(b"\x7fELF") or one(commands[1])[1] != reference:
        raise RuntimeError(f"{name}: invalid or different output")
    samples = [[], []]
    for i in range(runs):
        for j in (i % 2, 1 - i % 2):
            elapsed, data = one(commands[j])
            if data != reference:
                raise RuntimeError(f"{name}: output changed")
            samples[j].append(elapsed)
    before, after = map(statistics.median, samples)
    delta = statistics.median(b - a for a, b in zip(*samples))
    print(f"{name:20} {before:8.2f} {after:8.2f} {delta:+9.2f}", flush=True)


def standalone_cases(binaries, runs, root):
    src, obj, exe = root / "small.c", root / "small.o", root / "small"
    src.write_text(
        "#include <stdint.h>\n"
        "uint64_t twice(uint64_t a) { return 2 * a; }\n"
        "int main(void) { return twice(20) != 40; }\n"
    )

    def cc(*inputs, target=HOST):
        return [[b, "cc", f"--target={target}", *inputs] for b in binaries]

    compare("C compile", cc("-c", src, "-o", obj), runs, obj)
    compare("C link", cc(obj, "-o", exe), runs, exe, execute=True)
    compare("C compile + link", cc(src, "-o", exe), runs, exe, execute=True)
    cross = cc("-c", src, "-o", obj, target="aarch64-unknown-linux-gnu")
    compare("aarch64 cold (7)", cross, 7, obj, cold=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--runs", type=int, default=50)
    parser.add_argument("--standalone", action="store_true", help="time cc/c++ without generated wrappers")
    args = parser.parse_args()
    os.environ.pop("CARGO_PORTABLE_GXX", None)
    binaries = [args.before.resolve(), args.after.resolve()]
    if not args.standalone:
        dirs = [wrappers(binary) for binary in binaries]
    print("Median (ms)            before    after    paired Δ")
    for name, tool, lang, flags in [
        ("C", "cc", "c", []),
        ("C++ (libc++)", "c++", "c++", []),
        ("C++ (libstdc++)", "c++", "c++", ["-stdlib=libstdc++"]),
    ]:
        inputs = [*flags, "-c", "-x", lang, "/dev/null", "-o", "-"]
        if args.standalone:
            commands = [[b, tool, f"--target={HOST}", *inputs] for b in binaries]
        else:
            commands = [[d / tool, *inputs] for d in dirs]
        compare(name, commands, args.runs)
    if args.standalone:
        with tempfile.TemporaryDirectory() as tmp:
            standalone_cases(binaries, args.runs, Path(tmp))

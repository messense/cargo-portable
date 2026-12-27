#!/usr/bin/env python3
"""Cross-build pinned upstream C and C++ projects and run them under QEMU."""

import argparse
import io
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile

import sources

HOST = "aarch64-linux-gnu"
GLIBC = "2.17"
TARGET = f"aarch64-unknown-linux-gnu.{GLIBC}"
PINS = {
    "zlib": (
        "https://zlib.net/fossils/zlib-1.3.1.tar.gz",
        "9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23",
    ),
    "libpng": (
        "https://downloads.sourceforge.net/project/libpng/libpng16/1.6.47/libpng-1.6.47.tar.xz",
        "b213cb381fbb1175327bd708a77aab708a05adde7b471bc267bd15ac99893631",
    ),
    "curl": (
        "https://curl.se/download/curl-8.13.0.tar.xz",
        "4a093979a3c2d02de2fbc00549a32771007f2e78032c6faa5ecd2f7a9e152025",
    ),
    "fmt": (
        "https://codeload.github.com/fmtlib/fmt/tar.gz/refs/tags/12.1.0",
        "ea7de4299689e12b6dddd392f9896f08fb0777ac7168897a244a6d6085043fea",
    ),
    "sqlite": (
        "https://www.sqlite.org/2025/sqlite-autoconf-3490100.tar.gz",
        "106642d8ccb36c5f7323b64e4152e9b719f7c0215acf5bfeac3d5e7f97b59254",
    ),
}


def unpack(root, name):
    data = sources.fetch(*PINS[name])
    dest = root / name
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        archive.extractall(dest, filter="data")
    (source,) = dest.iterdir()
    return source


def smoke(portable, cwd, program, expected, *args):
    binary = cwd / program
    subprocess.run([portable, "audit", "--target", TARGET, binary], check=True)
    runtime = os.environ.get("QEMU_LD_PREFIX", "/usr/aarch64-linux-gnu")
    output = subprocess.check_output(
        ["qemu-aarch64", "-L", runtime, binary, *args], cwd=cwd, text=True, timeout=30
    )
    if expected not in output.splitlines():
        raise SystemExit(f"{binary}: expected line {expected!r}, got {output!r}")
    print(f"PASS: {program}: {expected}", flush=True)


def corpus(root, portable):
    prefix = root / "prefix"
    env = dict(
        os.environ, PKG_CONFIG_LIBDIR=str(prefix / "lib/pkgconfig"), PKG_CONFIG_PATH=""
    )
    # Host flags (especially LIBS=-lm) can mask target configure failures.
    for key in ("CFLAGS", "CXXFLAGS", "CPPFLAGS", "LDFLAGS", "LIBS", "PKG_CONFIG_SYSROOT_DIR"):
        env.pop(key, None)
    for key in ("CC", "CXX", "AR", "RANLIB", "NM", "STRIP"):
        suffix = "c++" if key == "CXX" else key.lower()
        tool = root / ("portable-strip" if key == "STRIP" else f"{HOST}.{GLIBC}-{suffix}")
        tool.symlink_to(portable)
        env[key] = str(tool)

    def build(cwd, *args, **extra):
        subprocess.run(args, cwd=cwd, env=env | extra, check=True)

    make = ("make", "-j4")
    configure = ("./configure", f"--host={HOST}", "--disable-shared")
    zlib = unpack(root, "zlib")
    build(zlib, "./configure", "--static", f"--prefix={prefix}")
    build(zlib, *make)
    build(zlib, "make", "install")
    smoke(portable, zlib, "example", "large_inflate(): OK")

    png = unpack(root, "libpng")
    build(png, *configure, CPPFLAGS=f"-I{prefix}/include", LDFLAGS=f"-L{prefix}/lib")
    build(png, *make, "pngtest")
    smoke(portable, png, "pngtest", " libpng passes test")

    curl = unpack(root, "curl")
    build(
        curl, *configure, "--without-ssl", "--without-zlib", "--without-brotli",
        "--without-zstd", "--without-libpsl", "--without-libidn2", "--without-nghttp2",
        "--without-libssh2", "--disable-ldap", "--disable-ldaps", "--disable-manual",
    )
    build(curl, *make)
    payload = curl / "payload"
    payload.write_text("standalone curl\n")
    smoke(portable, curl, "src/curl", "standalone curl", "-q", "-sS", payload.as_uri())

    fmt = unpack(root, "fmt")
    build(
        fmt, "cmake", "-S", ".", "-B", "build", "-G", "Ninja",
        "-DCMAKE_SYSTEM_NAME=Linux", "-DCMAKE_SYSTEM_PROCESSOR=aarch64",
        f"-DCMAKE_AR={env['AR']}", f"-DCMAKE_RANLIB={env['RANLIB']}",
        "-DCMAKE_BUILD_TYPE=Release", "-DFMT_DOC=OFF", "-DFMT_TEST=OFF",
    )
    build(fmt, "cmake", "--build", "build")
    (fmt / "example.cpp").write_text(
        '#include <fmt/format.h>\nint main() { fmt::print("answer={}\\n", 42); }\n'
    )
    build(fmt, env["CXX"], "-Iinclude", "example.cpp", "build/libfmt.a", "-o", "example")
    smoke(portable, fmt, "example", "answer=42")

    # Exercise configure's math library detection without supplying link flags.
    sqlite = unpack(root, "sqlite")
    build(sqlite, *configure, "--disable-readline")
    build(sqlite, "make", "sqlite3")
    smoke(
        portable, sqlite, "sqlite3", "3.49.1|42.0", ":memory:",
        "select sqlite_version(), sqrt(1764);",
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("portable", type=Path, help="path to the cargo-portable binary")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="standalone-") as tmp:
        corpus(Path(tmp), args.portable.resolve(strict=True))


if __name__ == "__main__":
    main()

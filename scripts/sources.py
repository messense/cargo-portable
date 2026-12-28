"""Verified downloads, data.rs pins and pack archives shared by the generators."""

import hashlib
import http.client
import io
import lzma
import os
from pathlib import Path
import re
import sys
import tarfile
from typing import NamedTuple
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
DATA_RS = ROOT / "crates/cross-sysroot/src/data.rs"

ZIG_MIRROR_SOURCE = "github-messense-cargo-portable"

# The sysroot Rust's own CI builds the illumos standard library against. The
# header pack and the stub inventory must describe the same one.
ILLUMOS_SYSROOT = "20210501-e0b4275f34-v0"
ILLUMOS_SYSROOT_URL = (
    f"https://github.com/illumos/sysroot/releases/download/{ILLUMOS_SYSROOT}/"
    f"illumos-sysroot-i386-{ILLUMOS_SYSROOT}.tar.gz"
)
ILLUMOS_SYSROOT_SHA256 = "28d8f4f6d84331ff1e99ac3d68b917cf8174897a5c00171c5e493253eb1587f6"

RELEASE_BASE_URL = (
    "https://github.com/messense/cargo-portable/releases/download/data-{pack_version}"
)


class DataRs(NamedTuple):
    zig_version: str
    pack_version: str
    parts: dict[str, str]


def read_data_rs(path=DATA_RS):
    """The Zig version, pack date and part digests pinned in data.rs."""
    text = path.read_text(encoding="utf-8")

    def constant(name):
        match = re.search(rf'^pub const {name}: &str = "([^"]+)";$', text, re.M)
        if not match:
            raise RuntimeError(f"could not find {name} in {path}")
        return match[1]

    table = re.search(r"^pub const PARTS: .*?^\];$", text, re.M | re.S)
    parts = dict(re.findall(r'"([\w-]+)",\s*"([0-9a-f]{64})"', table[0])) if table else {}
    if not parts:
        raise RuntimeError(f"could not find PARTS in {path}")
    return DataRs(constant("ZIG_VERSION"), constant("PACK_VERSION"), parts)


def sub_once(pattern: str, repl: str, text: str, label: str, flags: int = 0) -> str:
    new_text, count = re.subn(pattern, repl, text, count=1, flags=flags)
    if count != 1:
        raise RuntimeError(f"failed to update {label}")
    return new_text


def update_data_rs(
    path: Path, zig_version: str, pack_version: str, parts: list[tuple[str, str]]
) -> None:
    text = path.read_text(encoding="utf-8")
    text = sub_once(
        r'^pub const ZIG_VERSION: &str = "[^"]+";$',
        f'pub const ZIG_VERSION: &str = "{zig_version}";',
        text,
        "ZIG_VERSION in data.rs",
        flags=re.M,
    )
    text = sub_once(
        r'^pub const PACK_VERSION: &str = "[^"]+";$',
        f'pub const PACK_VERSION: &str = "{pack_version}";',
        text,
        "PACK_VERSION in data.rs",
        flags=re.M,
    )
    base_url = RELEASE_BASE_URL.format(pack_version=pack_version)
    text = sub_once(
        r'^pub const BASE_URL: &str =\s*\n?\s*"[^"]+";$',
        f'pub const BASE_URL: &str =\n    "{base_url}";',
        text,
        "BASE_URL in data.rs",
        flags=re.M,
    )
    part_lines = ["pub const PARTS: &[(&str, &str)] = &["]
    for part, sha in parts:
        part_lines.append("    (")
        part_lines.append(f'        "{part}",')
        part_lines.append(f'        "{sha}",')
        part_lines.append("    ),")
    part_lines.append("];")
    text = sub_once(
        r"^pub const PARTS: &\[\(&str, &str\)\] = &\[.*?\n\];$",
        "\n".join(part_lines),
        text,
        "PARTS in data.rs",
        flags=re.M | re.S,
    )
    path.write_text(text, encoding="utf-8")


def zig_urls(version, mirrors_env=None):
    """Candidate Zig tarball URLs: ZIG_MIRRORS first, then ziglang.org."""
    platform = "linux-x86_64" if version == "0.13.0" else "x86_64-linux"
    filename = f"zig-{platform}-{version}.tar.xz"
    raw = os.environ.get("ZIG_MIRRORS", "") if mirrors_env is None else mirrors_env
    urls = []
    for entry in raw.split(","):
        base = entry.strip().rstrip("/")
        if not base:
            continue
        urls.append(f"{base}/{filename}?source={ZIG_MIRROR_SOURCE}")
    urls.append(f"https://ziglang.org/download/{version}/{filename}")
    return urls


def fetch_any(urls, expected_sha256=None, allow_unpinned=False):
    if not urls:
        raise SystemExit("error: no download URLs configured")
    errors = []
    for idx, url in enumerate(urls):
        print(f"downloading {url}", file=sys.stderr)
        try:
            with urllib.request.urlopen(url, timeout=60) as r:
                data = r.read()
        except (OSError, http.client.HTTPException) as err:
            # HTTPException covers truncated bodies. URLError and timeouts are OSErrors.
            reason = f"{url}: {err}"
            errors.append(reason)
            if idx + 1 < len(urls):
                print(f"warning: mirror failed ({reason}); trying next URL", file=sys.stderr)
            continue
        got = hashlib.sha256(data).hexdigest()
        if expected_sha256 is None:
            if not allow_unpinned:
                raise SystemExit(
                    f"error: no pinned sha256 in UPSTREAM_SHA256 for {url} (got {got}); "
                    "add it to UPSTREAM_SHA256 or pass --allow-unpinned"
                )
            print(f"unpinned {url}: sha256={got}", file=sys.stderr)
            return data
        if got.lower() != expected_sha256.lower():
            reason = f"{url} has sha256 {got}, expected {expected_sha256}"
            errors.append(reason)
            if idx + 1 < len(urls):
                print(f"warning: mirror failed ({reason}); trying next URL", file=sys.stderr)
            continue
        return data
    raise SystemExit("error: all download URLs failed:\n  - " + "\n  - ".join(errors))


def fetch(url, expected_sha256=None, allow_unpinned=False):
    return fetch_any([url], expected_sha256, allow_unpinned)


def fetch_libcxx_zig(version, source_sha256, allow_unpinned=False):
    url = f"https://ziglang.org/download/{version}/zig-{version}.tar.xz"
    data = fetch(url, source_sha256, allow_unpinned)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r|xz") as archive:
        for member in archive:
            if member.isfile() and member.name == f"zig-{version}/src/libs/libcxx.zig":
                return archive.extractfile(member).read()
    raise SystemExit(f"error: missing src/libs/libcxx.zig in {url}")


def write_parts(pack_version, out_dir, parts):
    os.makedirs(out_dir, exist_ok=True)
    sums = []
    for part, members in parts.items():
        asset = f"cross-sysroot-data-{pack_version}-{part}.tar.xz"
        raw = io.BytesIO()
        with tarfile.open(fileobj=raw, mode="w", format=tarfile.PAX_FORMAT) as t:
            for name in sorted(members):
                info = tarfile.TarInfo(name)
                info.size, info.mode, info.mtime = len(members[name]), 0o644, 0
                t.addfile(info, io.BytesIO(members[name]))
        data = lzma.compress(raw.getvalue(), format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC64, preset=9 | lzma.PRESET_EXTREME)
        with open(os.path.join(out_dir, asset), "wb") as f:
            f.write(data)
        sha = hashlib.sha256(data).hexdigest()
        sums.append(f"{sha}  {asset}\n")
        print(f"{asset}: {len(members)} files, {len(data)} bytes", file=sys.stderr)
        print(f'    ("{part}", "{sha}"),')
    with open(os.path.join(out_dir, "SHA256SUMS"), "w") as f:
        f.writelines(sums)

"""Prepare a Rust probe plan or collect both architectures on historical Tart guests."""

import argparse
import gzip
import io
import json
from pathlib import Path
import sys
import signal
import subprocess
import tarfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import objc2_runtime as runtime

ARCHES = ("arm64", "x86_64")
# Match the historical scanner builds, not the latest patch in each series.
IMAGES = {
    "12": ("12.0.1", "21A559", "2021FCSFall/fullrestores/002-23780/D3417F21-41BD-4DDF-9135-FA5A129AF6AF"),
    "13": ("13.0", "22A380", "2022FallFCS/fullrestores/012-92188/2C38BCD1-2BFF-4A10-B358-94E8E28BE805"),
    "14": ("14.0", "23A344", "2023FallFCS/fullrestores/042-54934/0E101AD6-3117-4B63-9BF1-143B6DB9270A"),
}


def probe_plan(entries):
    plan = {arch: [(path, sorted(groups[arch])) for path, groups in runtime.probe_paths(entries)]
            for arch in ARCHES}
    if not all(any(symbols for _, symbols in groups) for groups in plan.values()):
        raise SystemExit("expected an unfiltered two-architecture overlay")
    return gzip.compress(json.dumps(plan).encode(), mtime=0)


# Monterey lacks shared folders. Use one SSH connection and only built-in guest tools.
GUEST = """set -eu
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
tar -xf -
for arch in arm64 x86_64; do
    /usr/bin/arch -$arch ./probe plan.gz "$arch.gz" >&2
done
COPYFILE_DISABLE=1 tar -cf - arm64.gz x86_64.gz
"""


def collect(vm, user, payload):
    with subprocess.Popen(["tart", "run", "--no-graphics", vm]) as boot:
        try:
            ip = subprocess.check_output(["tart", "ip", "--wait", "180", vm], text=True).strip()
            if boot.poll() is not None:
                raise SystemExit(f"failed to start {vm}; check that it is stopped")
            return subprocess.check_output([
                "ssh", "-T", "-oBatchMode=yes", "-oStrictHostKeyChecking=yes",
                f"-oHostKeyAlias={vm}", "-oConnectTimeout=5", "-oConnectionAttempts=30",
                "-l", user, ip, GUEST,
            ], input=payload, timeout=300)
        finally:
            # Signal only the VM process we started, never a pre-existing session.
            if boot.poll() is None:
                boot.send_signal(signal.SIGINT)
                try:
                    boot.wait(timeout=60)
                except subprocess.TimeoutExpired:
                    boot.kill()


def profiles(data, entries, version, build):
    result = {}
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        for arch in ARCHES:
            raw = archive.extractfile(f"{arch}.gz").read()
            profile = json.loads(gzip.decompress(raw))
            if (profile["version"], profile["build"], profile["arch"]) != (version, build, arch):
                raise SystemExit(f"expected macOS {version} ({build}) {arch}, check guest updates")
            if profile.get("translated") is not (arch == "x86_64"):
                raise SystemExit(f"unexpected Rosetta status for {arch}")
            runtime.decode_observations(profile, entries)
            if "+" not in profile["states"]:
                raise SystemExit(f"no symbols resolved on {arch}")
            result[arch] = raw
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    create = commands.add_parser("create", help="install a pinned IPSW and open Setup Assistant")
    create.add_argument("release", choices=IMAGES)
    plan = commands.add_parser("plan", help="write a probe plan for a physical Mac")
    run = commands.add_parser("collect", help="boot prepared VMs sequentially and save profiles")
    for cmd in (plan, run):
        cmd.add_argument("overlay", type=Path)
        cmd.add_argument("output", type=Path)
    run.add_argument("collector", type=Path, help="ad-hoc signed Universal2 Rust executable")
    run.add_argument("user", help="guest SSH user")
    run.add_argument("releases", choices=IMAGES, nargs="+")
    args = parser.parse_args()
    if args.command == "create":
        version, build, path = IMAGES[args.release]
        url = f"https://updates.cdn-apple.com/{path}/UniversalMac_{version}_{build}_Restore.ipsw"
        vm = f"objc2-{build}"
        subprocess.run(["tart", "create", "--from-ipsw", url, vm], check=True)
        subprocess.run(["tart", "run", vm], check=True)
        return

    entries = sorted(runtime.frameworks(args.overlay, require_unfiltered=True))
    data = probe_plan(entries)
    if args.command == "plan":
        args.output.write_bytes(data)
        return
    if not args.collector.is_file():
        parser.error(f"expected a collector executable: {args.collector}")
    payload = io.BytesIO()
    with tarfile.open(fileobj=payload, mode="w") as archive:
        archive.add(args.collector.resolve(), arcname="probe")
        info = tarfile.TarInfo("plan.gz")
        info.size = len(data)
        archive.addfile(info, io.BytesIO(data))
    for release in args.releases:
        version, build, _ = IMAGES[release]
        output = args.output / release
        if output.exists():
            raise SystemExit(f"refusing to overwrite {output}")
        result = collect(f"objc2-{build}", args.user, payload.getvalue())
        pair = profiles(result, entries, version, build)
        output.mkdir(parents=True)
        for arch, raw in pair.items():
            (output / f"{arch}.observed.gz").write_bytes(raw)
        print(f"macOS {version} ({build}): wrote both profiles to {output}")


if __name__ == "__main__":
    main()

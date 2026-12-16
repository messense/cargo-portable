#!/usr/bin/env python3
"""Cross-build pinned crates.io binaries with this checkout and smoke-test them."""

import json
import os
import shlex
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target/app-compatibility"
GNU = "aarch64-unknown-linux-gnu.2.17"
MUSL = "x86_64-unknown-linux-musl"
MAC = "aarch64-apple-darwin"
RUNNERS = {GNU: ["qemu-aarch64", "-L", "/usr/aarch64-linux-gnu"], MUSL: []}


@dataclass(frozen=True)
class App:
    package: str
    version: str
    binary: str
    args: tuple[str, ...]
    stdin: str
    stdout: str


RG = App(
    "ripgrep", "14.1.1", "rg", ("-n", "needle", "-"), "hay\nneedle\n", "2:needle\n"
)
B3 = App(
    "b3sum",
    "1.5.5",
    "b3sum",
    ("--no-names",),
    "abc",
    "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85\n",
)
SQLX = App(
    "sqlx-cli",
    "0.8.6",
    "sqlx",
    ("database", "create", "--database-url", "sqlite://smoke.db"),
    "",
    "",
)

# The baseline is reviewed with the pins. Every row must build and pass its
# smoke test where a runner exists, except for this specific native dependency.
CASES = [
    (RG, GNU, (), None),
    (RG, MUSL, (), None),
    (RG, MAC, (), None),
    (B3, GNU, (), None),
    (B3, MUSL, (), None),
    (SQLX, GNU, (), "Could not find directory of OpenSSL installation"),
    (SQLX, GNU, ("--no-default-features", "--features", "sqlite"), None),
]


def command(log, argv, cwd, stdin="", seconds=30):
    # GNU timeout also terminates Cargo's children.
    print("$", shlex.join(map(str, argv)), file=log, flush=True)
    result = subprocess.run(
        ["timeout", "-k", "10", str(seconds), *argv],
        cwd=cwd,
        check=False,
        input=stdin,
        text=True,
        errors="replace",
        stdout=subprocess.PIPE,
        stderr=log,
    )
    print(result.stdout, file=log, end="")
    print(f"exit: {result.returncode}", file=log, flush=True)
    return result


def check(app, target, flags, known_error, work, log, row):
    build = command(
        log,
        [
            "cargo",
            "portable",
            "install",
            app.package,
            "--version",
            f"={app.version}",
            "--locked",
            "--debug",
            "--bin",
            app.binary,
            "--target",
            target,
            "--root",
            work,
            "--target-dir",
            ROOT / "target/apps",
            *flags,
        ],
        work,
        seconds=600,
    )
    binary = work / "bin" / app.binary
    if build.returncode or not binary.is_file():
        row["build"] = "failed"
        if (
            build.returncode == 101
            and known_error
            and known_error in Path(log.name).read_text(errors="replace")
        ):
            return "needs target OpenSSL"
        return "regression"
    row["build"] = "passed"

    if target != MUSL:  # audit --target does not support musl
        audit = command(
            log, ["cargo", "portable", "audit", "--target", target, binary], work
        )
        row["audit"] = "failed" if audit.returncode else "passed"
    if target != MAC:
        run = command(log, [*RUNNERS[target], binary, *app.args], work, app.stdin)
        ok = run.returncode == 0 and run.stdout == app.stdout
        if run.stdout != app.stdout:
            print(f"Expected stdout: {app.stdout!r}, got {run.stdout!r}", file=log)
        if app == SQLX and ok:
            db = work / "smoke.db"
            ok = db.exists() and db.read_bytes().startswith(b"SQLite format 3\0")
            if not ok:
                print("Expected smoke.db with a SQLite header", file=log)
        row["run"] = "passed" if ok else "failed"
    if "failed" in (row["audit"], row["run"]):
        return "regression"
    if known_error:
        return "improved"
    return "build only" if target == MAC else "runs"


def report(rows):
    revision = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True
    ).strip()
    rust = subprocess.check_output(["rustc", "-V"], text=True).strip()
    failures = sum(row["result"] == "regression" for row in rows)
    built = sum(row["build"] == "passed" for row in rows)
    ran = sum(row["run"] == "passed" for row in rows)
    data = {"commit": revision, "rust": rust, "regressions": failures, "cases": rows}
    (OUT / "report.json").write_text(json.dumps(data, indent=2) + "\n")
    lines = [
        "## Application compatibility",
        "",
        f"`{revision[:12]}` · {rust}",
        "",
        f"{len(rows)} cases · {built} built · {ran} passed smoke tests · **{failures} regressions**",
        "",
        "| Application | Target | Features | Build | Audit | Run | Result | Log |",
        "|---|---|---|---|---|---|---|---|",
    ]
    for row in rows:
        lines.append("| " + " | ".join(row.values()) + " |")
    lines.extend(
        [
            "",
            (
                "AArch64 Linux runs under QEMU with the installed cross glibc (2.17 is the link target); x86-64 musl runs natively. "
                "macOS has no runner here. A dash means not tested. Logs are in the artifact."
            ),
            "",
        ]
    )
    markdown = "\n".join(lines)
    (OUT / "report.md").write_text(markdown)
    print(markdown)
    return int(failures > 0)


def main():
    if not (ROOT / "target/release/cargo-portable").is_file():
        raise SystemExit("Run cargo build --locked --release -p cargo-portable first")
    os.environ["PATH"] = f"{ROOT}/target/release:{os.environ['PATH']}"
    os.environ["CARGO_PROFILE_DEV_DEBUG"] = "0"
    OUT.mkdir(parents=True, exist_ok=True)
    rows = []
    for index, (app, target, flags, known_error) in enumerate(CASES, 1):
        name = f"{index}-{app.binary}.log"
        print(name, target, *flags, flush=True)
        row = {
            "application": f"{app.package} {app.version}",
            "target": target,
            "features": " ".join(flags) or "default",
            "build": "-",
            "audit": "-",
            "run": "-",
            "result": "-",
            "log": name,
        }
        with tempfile.TemporaryDirectory() as tmp, (OUT / name).open("w") as log:
            row["result"] = check(app, target, flags, known_error, Path(tmp), log, row)
        rows.append(row)
    return report(rows)


if __name__ == "__main__":
    raise SystemExit(main())

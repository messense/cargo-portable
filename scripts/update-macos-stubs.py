#!/usr/bin/env python3
"""Copy the macOS framework and /usr/lib link stubs from a pinned osxcross
Open SDK release and add the imports it lacks."""

import fnmatch
import hashlib
import io
import json
from pathlib import Path
import re
import tarfile
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / "crates/cross-sysroot/data"
LIB_RS = ROOT / "crates/cross-sysroot/src/lib.rs"

RELEASE = "232a9d8"
SDK = "MacOSX26.5"
SHA256 = "e05e37e1f41d77b72fd74ad2ed952439b1f15e2fca50abe3cb943e90348fbff2"
URL = (
    "https://github.com/tpoechtrager/osxcross-open-sdk/releases/download/"
    f"{RELEASE}/{SDK}-open-sdk-{RELEASE}.tar.xz"
)
FRAMEWORK = re.compile(r"System/Library/Frameworks/(\w+)\.framework/Versions/[A-Z]/\1\.tbd")
LIB = re.compile(r"usr/lib/(lib[\w+]+)[\w.]*\.tbd")
# libSystem stays zig's; C++ links use cargo-portable's own libc++.
SKIP_LIBS = {"libSystem", "libc++", "libc++abi"}

# Imports the Open SDK does not list. It has no Objective-C classes; crates
# and C code that reference them statically need these.
EXTRA = {
    "AppKit": {
        # AppKit re-exports CoreGraphics through ApplicationServices, so rfd
        # links CGShieldingWindowLevel with AppKit alone.
        "symbols": "CGShieldingWindowLevel",
        "classes": """NSApplication NSWindow NSView NSScreen NSColor NSImage NSFont NSMenu
        NSMenuItem NSEvent NSPasteboard NSWorkspace NSRunningApplication NSCursor NSAlert
        NSButton""",
    },
    "CoreFoundation": {"symbols": "CFURLEnumeratorGetSourceDidChange"},
    # font-kit's private smoothing call and a core-graphics binding.
    "CoreGraphics": {"symbols": "CGContextSetFontSmoothingStyle kCGWindowWorkspace"},
    "Foundation": {
        "classes": """NSArray NSMutableArray NSData NSMutableData NSDate NSDictionary
        NSMutableDictionary NSError NSException NSFileManager NSFileHandle NSBundle
        NSNotificationCenter NSNumber NSNull NSObject NSProcessInfo NSRunLoop NSSet
        NSMutableSet NSString NSMutableString NSThread NSTimer NSURL NSURLRequest
        NSURLSession NSUserDefaults NSValue NSAutoreleasePool""",
    },
    # sysinfo's sensor readings use these private HID functions.
    "IOKit": {
        "symbols": """IOHIDEventGetFloatValue IOHIDEventSystemClientCopyServices
        IOHIDEventSystemClientCreate IOHIDEventSystemClientSetMatching
        IOHIDServiceClientCopyEvent IOHIDServiceClientCopyProperty""",
    },
    # The C header renames it to $LEGACYMAC on arm64, but security-framework-sys
    # links the plain name, which arm64 macOS also exports.
    "Security": {"arm64": "SecCertificateCopyPublicKey"},
    "UniformTypeIdentifiers": {"classes": "UTType"},
    "libobjc": {"symbols": "objc_retainAutoreleaseReturnValue"},
}

# Exports newer than the default deployment targets. lib.rs adds them back,
# from macos-additions.json, only when the minimum is at least this version.
GATED = {
    "CoreAudio": {"AudioHardwareCreateProcessTap": "14.2", "AudioHardwareDestroyProcessTap": "14.2"},
    "IOKit": {"kIOMainPortDefault": "12.0"},
    "Security": {"SecTrustCopyCertificateChain": "12.0"},
}


def flow(key, items):
    """A tbd v4 flow list, wrapped like the Open SDK's own."""
    lines, line = [], ""
    for item in items:
        if line and len(line) + len(item) > 96:
            lines.append(line.rstrip())
            line = ""
        line += item + ", "
    lines.append(line.removesuffix(", "))
    return f"    {key + ':':<17}[ " + "\n                     ".join(lines) + " ]\n"


def exported_targets(text, item):
    found = set()
    for block in text.split("\n  - targets:")[1:]:
        if re.search(rf"(?<![\w$]){re.escape(item)}(?![\w$])", block):
            found.update(t.strip() for t in block[block.index("[") + 1 : block.index("]")].split(","))
    return found


def remove_gated(name, text):
    gated = {"_" + symbol for symbol in GATED.get(name, {})}
    found = set()

    def rewrite(match):
        items = [s.strip() for s in match.group(1).split(",")]
        kept = [s for s in items if s not in gated]
        if kept == items:
            return match.group(0)
        found.update(set(items) - set(kept))
        if not kept:
            raise SystemExit(f"{name}: removing {gated} empties a symbols list")
        return flow("symbols", kept).removeprefix("    ").rstrip("\n")

    text = re.sub(r"symbols:\s*\[(.*?)\]", rewrite, text, flags=re.S)
    if missing := gated - found:
        raise SystemExit(f"{name}: the Open SDK no longer lists {', '.join(sorted(missing))}")
    return text


def add_exports(name, text):
    extra = EXTRA.get(name, {})
    targets = re.search(r"^targets:\s*\[(.*?)\]", text, re.M).group(1).split(",")
    targets = [t.strip() for t in targets]
    blocks = [
        (targets, ["_" + s for s in extra.get("symbols", "").split()], extra.get("classes", "").split()),
        ([t for t in targets if t.startswith("arm64")], ["_" + s for s in extra.get("arm64", "").split()], []),
    ]
    out = ""
    for block_targets, symbols, classes in blocks:
        for item in symbols + classes:
            if exported_targets(text, item) & set(block_targets):
                raise SystemExit(f"{name}: the Open SDK now has {item}; remove it from EXTRA")
        if symbols or classes:
            out += f"  - {'targets:':<17}[ {', '.join(block_targets)} ]\n"
            if symbols:
                out += flow("symbols", sorted(symbols))
            if classes:
                out += flow("objc-classes", sorted(classes))
    if not out:
        return text
    if text.count("\nexports:\n") != 1:
        raise SystemExit(f"{name}: expected one exports section")
    return text.replace("\nexports:\n", "\nexports:\n" + out, 1)


with urllib.request.urlopen(URL, timeout=60) as response:
    tarball = response.read()
if hashlib.sha256(tarball).hexdigest() != SHA256:
    raise SystemExit(f"unexpected checksum for {URL}")

stubs = {}
with tarfile.open(fileobj=io.BytesIO(tarball), mode="r:xz") as archive:
    prefix = f"{SDK}.sdk/"
    meta = json.load(archive.extractfile(prefix + "OpenSDK.json"))
    license_text = archive.extractfile(prefix + "usr/share/licenses/open-sdk/own-files-0BSD/LICENSE.txt")
    license_text = license_text.read().decode()
    links = {}
    for member in archive:
        path = member.name.removeprefix(prefix)
        match = FRAMEWORK.fullmatch(path) or LIB.fullmatch(path)
        name = match.group(1) if match else None
        if member.issym() and path.startswith("usr/lib/"):
            # Names such as libcurses.tbd -> libncurses.5.4.tbd.
            links[path.removeprefix("usr/lib/").removesuffix(".tbd")] = LIB.fullmatch("usr/lib/" + member.linkname)
        if not member.isfile() or not name or name in SKIP_LIBS:
            continue
        if name in stubs:
            raise SystemExit(f"two stubs named {name}")
        # Only the files the generator wrote are 0BSD; the rest keep their projects' licenses.
        if not any(fnmatch.fnmatchcase(path, own) for own in meta["own_files"]):
            raise SystemExit(f"{path} is not one of the Open SDK's own (0BSD) files")
        stubs[name] = archive.extractfile(member).read().decode()

# lib.rs writes each stub as <name>.tbd and at its install name; these are the
# Open SDK's other names for a stub.
aliases = {}
for alias, target in links.items():
    if target and target.group(1) in stubs:
        name = target.group(1)
        install = re.search(r"^install-name:\s*'(.*)'", stubs[name], re.M).group(1)
        if alias not in (name, Path(install).stem):
            aliases[alias] = name

if " ".join(license_text.split()) not in " ".join((DATA / "LICENSES").read_text().split()):
    raise SystemExit(f"the Open SDK's 0BSD terms changed; update {DATA / 'LICENSES'}")
if unknown := set(EXTRA) - set(stubs):
    raise SystemExit(f"EXTRA names stubs the Open SDK lacks: {', '.join(sorted(unknown))}")
lib_rs = LIB_RS.read_text()
embedded = re.search(r"= darwin_stubs!\[(.*?)\];", lib_rs, re.S)
embedded = set(re.findall(r'"([\w+]+)"', embedded.group(1)))
if embedded != set(stubs):
    raise SystemExit(f"make DARWIN_STUBS in {LIB_RS} embed exactly: {', '.join(sorted(stubs))}")
listed = re.search(r"DARWIN_LIB_ALIASES: .*? = &\[(.*?)\];", lib_rs, re.S)
listed = dict(re.findall(r'\("([\w.+]+)", "([\w+]+)"\)', listed.group(1)))
if listed != aliases:
    raise SystemExit(f"make DARWIN_LIB_ALIASES in {LIB_RS} exactly: {sorted(aliases.items())}")

for name, text in sorted(stubs.items()):
    (DATA / f"{name}.tbd").write_bytes(add_exports(name, remove_gated(name, text)).encode())
    print(name)
additions = {name: {"_" + s: v for s, v in symbols.items()} for name, symbols in GATED.items()}
(DATA / "macos-additions.json").write_text(json.dumps(additions, indent=2, sort_keys=True) + "\n")

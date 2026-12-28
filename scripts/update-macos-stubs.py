#!/usr/bin/env python3
"""Copy the macOS framework and /usr/lib link stubs from a pinned osxcross
Open SDK release and add the imports it lacks."""

import fnmatch
import io
import json
import re
import sys
import tarfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from sources import fetch

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / "crates/cross-sysroot/data"
DARWIN_RS = ROOT / "crates/cross-sysroot/src/darwin.rs"

RELEASE = "c5f472a"
SDK = "MacOSX26.5"
SHA256 = "8d47392136faf4d4052eec828c3efac8fed723e0361ae93f39f1b414a9f0018d"
SOURCE_SHA256 = "5528103d2401f56ca819ab917598d30c11291e9a6e4b90d4daf76db2eefafbfe"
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
    # nokhwa's AVFoundation camera bindings.
    "AVFoundation": {
        "symbols": """AVCaptureExposureDurationCurrent AVCaptureExposureTargetBiasCurrent
        AVCaptureISOCurrent AVMediaTypeMetadataObject""",
    },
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

# Framework exports are filtered in the SDK. Keep system library declarations
# intact for weak references and check their final imports after linking.
GATED = {
    "CoreAudio": {"AudioHardwareCreateProcessTap": "14.2", "AudioHardwareDestroyProcessTap": "14.2"},
    "IOKit": {"kIOMainPortDefault": "12.0"},
    "Security": {"SecTrustCopyCertificateChain": "12.0"},
}

# Cite the public baseline for each system library rule in macos-availability/floors.md.
# A later observed export can raise that floor; an early export cannot lower it.
for lib, since, names in [
    # macOSdb dyldCache versions and upstream APIs.
    ("libcurl", "12.0", "curl_easy_option_by_id curl_easy_option_by_name curl_easy_option_next curl_multi_poll curl_multi_wakeup"),
    ("libcurl", "13.0", "curl_easy_header curl_easy_nextheader curl_url_strerror"),
    ("libcurl", "13.2", "curl_ws_meta curl_ws_recv curl_ws_send"),
    ("libexpat", "11.6", "XML_SetBillionLaughsAttackProtectionActivationThreshold XML_SetBillionLaughsAttackProtectionMaximumAmplification"),
    ("libncurses", "14.0", "get_escdelay is_pad is_subwin tiparm use_tioctl wgetdelay"),
    # Even Monterey 12.6.1 lacks this export.
    ("libpcap", "13.0", "pcap_init"),
    ("libsqlite3", "12.0", "sqlite3_txn_state"),
    ("libsqlite3", "12.3", "sqlite3_autovacuum_pages sqlite3_changes64 sqlite3_total_changes64"),
    ("libsqlite3", "13.0", """sqlite3_db_name sqlite3_error_offset sqlite3_vtab_distinct sqlite3_vtab_in
                            sqlite3_vtab_in_first sqlite3_vtab_in_next sqlite3_vtab_rhs_value"""),
    ("libxml2", "13.0", "xmlHashDefaultDeallocator xmlPopOutputCallbacks"),
    # Apple distribution-macOS release.json and the corresponding headers or .exp lists.
    ("libarchive", "12.0", """archive_entry_digest archive_entry_set_symlink_type archive_entry_symlink_type
        archive_libzstd_version archive_match_set_inclusion_recursion archive_read_support_filter_by_code
        archive_read_support_filter_zstd archive_read_support_format_rar5 archive_write_add_filter_zstd
        archive_write_open2"""),
    ("libarchive", "13.0", "archive_write_set_format_cpio_bin archive_write_set_format_cpio_odc archive_write_set_format_cpio_pwb"),
    ("libffi", "12.3", "ffi_tramp_alloc ffi_tramp_free ffi_tramp_get_addr ffi_tramp_is_supported ffi_tramp_set_parms"),
    ("libform", "14.0", "form_driver_w"),
    ("libiconv", "14.0", "__iconv __iconv_free_list __iconv_get_list iconv_open_into"),
    ("libobjc", "13.0", "objc_enumerateClasses"),
    ("libxslt", "13.0", "xsltCompMatchClearCache xsltDecimalFormatGetByQName xsltFlagRVTs xsltParseStylesheetUser"),
    ("libz", "14.0", "crc32_combine_gen crc32_combine_op"),
]:
    GATED.setdefault(lib, {}).update(dict.fromkeys(names.split(), since))


# Zig supplies libSystem and its aliases. Leave the declarations intact for
# weak imports; check strong references in the linked Mach-O instead.
LIBSYSTEM = {
    "11.3": "mach_task_is_self",
    "11.4": "pthread_jit_write_with_callback_np",
    "12.0": """XPC_ACTIVITY_PREVENT_DEVICE_SLEEP _xpc_error_peer_code_signing_requirement
        backtrace_async xpc_connection_copy_invalidation_reason
        xpc_connection_set_peer_code_signing_requirement""",
    "12.1": "pthread_jit_write_freeze_callbacks_np",
    # freadlink was exported in 12.3, but the public API starts at 13.0.
    "13.0": """DNSServiceAttributeCreate DNSServiceAttributeDeallocate
        DNSServiceAttributeSetAAAAPolicy DNSServiceAttributeSetTimestamp
        DNSServiceQueryRecordWithAttribute DNSServiceRegisterRecordWithAttribute
        DNSServiceRegisterWithAttribute DNSServiceSendQueuedRequests
        DNSServiceUpdateRecordWithAttribute _dyld_get_dlopen_image_header
        freadlink kDNSServiceAttributeAAAAFallback mkfifoat mknodat
        xpc_session_activate xpc_session_cancel xpc_session_copy_description
        xpc_session_create_mach_service xpc_session_create_xpc_service
        xpc_session_send_message xpc_session_send_message_with_reply_async
        xpc_session_send_message_with_reply_sync xpc_session_set_cancel_handler
        xpc_session_set_incoming_message_handler""",
    "14.0": """malloc_type_aligned_alloc malloc_type_calloc malloc_type_free
        malloc_type_malloc malloc_type_posix_memalign malloc_type_realloc malloc_type_valloc
        malloc_type_zone_calloc malloc_type_zone_free malloc_type_zone_malloc
        malloc_type_zone_memalign malloc_type_zone_realloc malloc_type_zone_valloc
        xpc_listener_activate xpc_listener_cancel xpc_listener_copy_description
        xpc_listener_create xpc_listener_reject_peer xpc_session_set_target_queue""",
    "14.4": """dispatch_allow_send_signals os_sync_wait_on_address
        os_sync_wait_on_address_with_deadline os_sync_wait_on_address_with_timeout
        os_sync_wake_by_address_all os_sync_wake_by_address_any
        xpc_connection_set_peer_entitlement_exists_requirement
        xpc_connection_set_peer_entitlement_matches_value_requirement
        xpc_connection_set_peer_lightweight_code_requirement
        xpc_connection_set_peer_platform_identity_requirement
        xpc_connection_set_peer_team_identity_requirement
        xpc_listener_set_peer_code_signing_requirement xpc_session_set_peer_code_signing_requirement""",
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
    for symbol in gated:
        if not {"arm64-macos", "x86_64-macos"} <= exported_targets(text, symbol):
            raise SystemExit(f"{name}: expected a shared export for {symbol}")
    if name.startswith("lib"):
        return text

    def rewrite(match):
        items = [s.strip() for s in match.group(1).split(",")]
        kept = [s for s in items if s not in gated]
        if kept == items:
            return match.group(0)
        found.update(set(items) - set(kept))
        if not kept:
            raise SystemExit(f"{name}: removing {gated} empties a symbols list")
        return flow("symbols", kept).removeprefix("    ").rstrip("\n")

    text = re.sub(r"symbols:\s*\[(.*?)\]", rewrite, text, flags=re.DOTALL)
    if missing := gated - found:
        raise SystemExit(f"{name}: the Open SDK no longer lists {', '.join(sorted(missing))}")
    return text


def add_exports(name, text):
    extra = EXTRA.get(name, {})
    targets = re.search(r"^targets:\s*\[(.*?)\]", text, re.MULTILINE).group(1).split(",")
    targets = [t.strip() for t in targets]
    # device_query links CoreGraphics through the ApplicationServices umbrella.
    if name == "ApplicationServices":
        if "reexported-libraries:" in text:
            raise SystemExit(f"{name}: review the Open SDK's new re-exports")
        libraries = [
            f"'/System/Library/Frameworks/{lib}.framework/Versions/A/{lib}'"
            for lib in ("CoreGraphics", "CoreText", "ImageIO")
        ]
        reexports = (
            "reexported-libraries:\n"
            f"  - {'targets:':<17}[ {', '.join(targets)} ]\n"
            + flow("libraries", libraries)
        )
        text = text.replace("\nexports:\n", f"\n{reexports}exports:\n", 1)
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


def gate_documented_exports(stubs, commit):
    # The release stubs omit introduction versions. Read the matching generator's data.
    source = fetch(
        f"https://codeload.github.com/tpoechtrager/osxcross-open-sdk/tar.gz/{commit}",
        SOURCE_SHA256,
    )
    names = (
        "CoreBluetooth", "CoreLocation", "CoreMIDI", "LocalAuthentication",
        "ScreenCaptureKit", "ServiceManagement", "UserNotifications",
    )
    with tarfile.open(fileobj=io.BytesIO(source)) as archive:
        root = f"osxcross-open-sdk-{commit}/data"
        frameworks = archive.extractfile(f"{root}/frameworks.txt").read().decode()
        floors = dict(re.findall(r"^(\w+)\s+([\d.]+)$", frameworks, re.M))
        for name in names:
            floor = max((10, 12), tuple(map(int, floors[name].split("."))))
            docs = archive.extractfile(f"{root}/symbols/doc/{name}.txt").read().decode()
            for line in docs.splitlines():
                if not line.startswith("_"):
                    continue
                symbol, _, since, _ = line.split()
                if since == "-" or tuple(map(int, since.split("."))) <= floor:
                    continue
                if exported_targets(stubs[name], symbol):
                    GATED.setdefault(name, {})[symbol[1:]] = since


stubs = {}
with tarfile.open(fileobj=io.BytesIO(fetch(URL, SHA256)), mode="r:xz") as archive:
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

gate_documented_exports(stubs, meta["generator"]["commit"])

# darwin.rs writes each stub as <name>.tbd and at its install name; these are the
# Open SDK's other names for a stub.
aliases = {}
for alias, target in links.items():
    if target and target.group(1) in stubs:
        name = target.group(1)
        install = re.search(r"^install-name:\s*'(.*)'", stubs[name], re.MULTILINE).group(1)
        if alias not in (name, Path(install).stem):
            aliases[alias] = name

if " ".join(license_text.split()) not in " ".join((DATA / "LICENSES").read_text().split()):
    raise SystemExit(f"the Open SDK's 0BSD terms changed; update {DATA / 'LICENSES'}")
if unknown := set(EXTRA) - set(stubs):
    raise SystemExit(f"EXTRA names stubs the Open SDK lacks: {', '.join(sorted(unknown))}")
darwin_rs = DARWIN_RS.read_text()
embedded = re.search(r"= darwin_stubs!\[(.*?)\];", darwin_rs, re.DOTALL)
embedded = set(re.findall(r'"([\w+]+)"', embedded.group(1)))
if embedded != set(stubs):
    raise SystemExit(f"make DARWIN_STUBS in {DARWIN_RS} embed exactly: {', '.join(sorted(stubs))}")
listed = re.search(r"DARWIN_LIB_ALIASES: .*? = &\[(.*?)\];", darwin_rs, re.DOTALL)
listed = dict(re.findall(r'\("([\w.+]+)", "([\w+]+)"\)', listed.group(1)))
if listed != aliases:
    raise SystemExit(f"make DARWIN_LIB_ALIASES in {DARWIN_RS} exactly: {sorted(aliases.items())}")

if missing := GATED.keys() - stubs.keys():
    raise SystemExit(f"missing gated stubs: {sorted(missing)}")
additions = {
    "/usr/lib/libSystem.B.dylib": {
        "_" + name: version for version, names in LIBSYSTEM.items() for name in names.split()
    }
}
for name, text in sorted(stubs.items()):
    (DATA / f"{name}.tbd").write_bytes(add_exports(name, remove_gated(name, text)).encode())
    if name in GATED:
        install = re.search(r"^install-name:\s*'(.*)'", text, re.MULTILINE).group(1)
        additions[install] = {"_" + s: v for s, v in GATED[name].items()}
    print(name)
(DATA / "macos-additions.json").write_text(json.dumps(additions, indent=2, sort_keys=True) + "\n")

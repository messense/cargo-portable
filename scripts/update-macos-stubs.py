#!/usr/bin/env python3
"""Generate macOS link stubs from pinned Rust crates and common CLI imports."""

import hashlib
import io
import json
from pathlib import Path
import re
import tarfile
import urllib.request

DATA = Path(__file__).resolve().parents[1] / "crates/cross-sysroot/data"
TARGETS = "x86_64-macos, arm64-macos"
LICENSES = (DATA / "LICENSES").read_text(encoding="utf-8")
ADDITIONS = {}


def bindings(framework, crate, sha256, *, versioned=None):
    name, version = crate.rsplit("-", 1)
    url = f"https://static.crates.io/crates/{name}/{crate}.crate"
    with urllib.request.urlopen(url, timeout=30) as response:
        data = response.read()
    if hashlib.sha256(data).hexdigest() != sha256:
        raise SystemExit(f"unexpected checksum for {crate}")

    symbols = set()
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for member in archive:
            if not member.name.startswith(f"{crate}/src/") or not member.name.endswith(".rs"):
                continue
            source = archive.extractfile(member).read().decode()
            for block in re.findall(r'^(?:unsafe )?extern "C" \{\n(.*?)^\}', source, re.M | re.S):
                # core-text leaves some of its declarations private. Elsewhere a
                # private one can belong to another framework.
                visibility = "(?:pub )?" if framework == "CoreText" else "pub "
                symbols.update(re.findall(rf"^    {visibility}(?:fn|static) (\w+)", block, re.M))
                if versioned is not None:
                    for major, symbol in re.findall(
                        r'#\[cfg\(any\(feature = "macos-(\d+)", not\(target_os = "macos"\)\)\)\]'
                        r'\s+pub (?:fn|static) (\w+)', block
                    ):
                        versioned.setdefault(f"{major}.0", set()).add(symbol)
                        symbols.remove(symbol)
            if framework == "Security":
                # key.rs declares algorithm constants through the names! macro.
                symbols.update(re.findall(r"=> (kSecKeyAlgorithm\w+)", source))
        license_file = "LICENSE" if name == "fsevent-sys" else "LICENSE-MIT"
        license_text = archive.extractfile(f"{crate}/{license_file}").read().decode()
    if not symbols:
        raise SystemExit(f"no foreign declarations in {crate}")
    # The crates wrap the same MIT terms differently. Stop on new terms or attribution.
    notice, _, terms = license_text.removeprefix("The MIT License (MIT)").strip().partition("\n\n")
    attribution = f"{framework}.tbd ({name} {version})\n{notice}\n"
    if (
        attribution not in LICENSES
        or terms.split() != LICENSES.split("The MIT License (Expat)\n")[-1].split()
    ):
        raise SystemExit(f"review {crate}'s license and update {DATA / 'LICENSES'}")
    return symbols


def write_stub(name, symbols, *, x86=(), arm=(), classes=(), versioned=None):
    version = "C" if name in ("Foundation", "AppKit") else "A"
    path = f"/System/Library/Frameworks/{name}.framework/Versions/{version}/{name}"
    if name == "libobjc":
        path = "/usr/lib/libobjc.A.dylib"
    elif name == "libiconv":
        path = "/usr/lib/libiconv.2.dylib"
    lines = [
        "--- !tapi-tbd",
        "tbd-version: 4",
        f"targets: [ {TARGETS} ]",
        f"install-name: '{path}'",
        "exports:",
    ]
    for target, names in [(TARGETS, symbols), ("x86_64-macos", x86), ("arm64-macos", arm)]:
        if names:
            lines.append(f"  - targets: [ {target} ]")
            exports = ",\n               ".join("_" + sym for sym in sorted(names))
            lines.append(f"    symbols: [ {exports} ]")
            if target == TARGETS and classes:
                lines.append("    objc-classes: [ " + ", ".join(sorted(classes)) + " ]")
    # The linker reads these files verbatim for pre-11 deployment targets.
    if versioned:
        ADDITIONS[name] = {"_" + symbol: minimum for minimum, names in versioned.items()
                           for symbol in names}
    (DATA / f"{name}.tbd").write_bytes(("\n".join(lines) + "\n...\n").encode())
    print(name, len(symbols) + len(x86) + len(arm), "symbols", len(classes), "classes")


core = bindings(
    "CoreFoundation",
    "core-foundation-sys-0.8.7",
    "773648b94d0e5d620f64f280777445740e61fe701025087ec8b57f45c791888b",
)
core.add("kCFURLVolumeAvailableCapacityForImportantUsageKey")
write_stub("CoreFoundation", core)
write_stub(
    "SystemConfiguration",
    bindings(
        "SystemConfiguration",
        "system-configuration-sys-0.6.0",
        "8e1d1b10ced5ca923a1fcb8d03e96b8d3268065d724548c0211415ff6ac6bac4",
    ),
)
write_stub(
    "CoreServices",
    bindings(
        "CoreServices",
        "fsevent-sys-5.2.0",
        "e90520699e70a2008360ae6259fa3474a8c14fcf2e6b067c71b58eb6b1f53625",
    ),
)
security_versions = {}
security = bindings(
    "Security",
    "security-framework-sys-2.17.0",
    "6ce2691df843ecc5d231c0b14ece2acc3efb62c0a398c7e1d875f3983ce020e3",
    versioned=security_versions,
)
write_stub("Security", security, arm=["SecCertificateCopyPublicKey$LEGACYMAC"], versioned=security_versions)
iokit = bindings(
    "IOKit", "io-kit-sys-0.5.0", "06d3a048d09fbb6597dbf7c69f40d14df4a49487db1487191618c893fc3b1c26"
)
# sysinfo also imports these HID functions directly for sensor readings.
iokit.update(
    """IOHIDServiceClientCopyProperty IOHIDEventSystemClientCopyServices
    IOHIDEventSystemClientSetMatching IOHIDEventSystemClientCreate
    IOHIDEventGetFloatValue IOHIDServiceClientCopyEvent""".split()
)
# IOKitUser's IOKitLib.h declares the renamed main port on macOS 12.
write_stub("IOKit", iokit, versioned={"12.0": ["kIOMainPortDefault"]})

# Small hand-maintained subsets for libgit2, sysinfo and Objective-C clients.
# AppKit re-exports CoreGraphics through ApplicationServices, so rfd links
# CGShieldingWindowLevel with AppKit alone; listing it here binds it the same way.
write_stub("libiconv", "iconv iconv_open iconv_close iconvctl iconvlist".split())
write_stub(
    "AppKit",
    """
    NSApp NSApplicationMain NSBeep NSAppKitVersionNumber NSPasteboardTypeString
    NSPasteboardTypeFileURL NSPasteboardTypePNG NSPasteboardTypeHTML NSPasteboardTypeURL
    NSApplicationDidFinishLaunchingNotification NSApplicationWillTerminateNotification
    CGShieldingWindowLevel""".split(),
    classes="""NSApplication NSWindow NSView NSScreen NSColor NSImage NSFont NSMenu NSMenuItem
    NSEvent NSPasteboard NSWorkspace NSRunningApplication NSCursor NSAlert NSButton""".split(),
)
write_stub(
    "CoreText",
    bindings(
        "CoreText",
        "core-text-22.0.0",
        "333dab512ce710ca2d08574c373d246dbeac8b22769e47da4c0e72730ce442b7",
    ),
)
graphics = bindings(
    "CoreGraphics",
    "core-graphics-0.25.0",
    "064badf302c3194842cf2c5d61f56cc88e54a759313879cdf03abdd27d0c3b97",
)
# Imports of screen and input crates, core-graphics 0.23 (font-kit) and rfd.
graphics.update(
    """
    CGMainDisplayID CGDisplayBounds CGDisplayPixelsWide CGDisplayPixelsHigh CGDisplayScreenSize
    CGGetActiveDisplayList CGGetOnlineDisplayList CGDisplayIsMain CGDisplayIsBuiltin
    CGEventCreate CGEventGetLocation CGEventPost CGEventCreateKeyboardEvent CGEventCreateMouseEvent
    CGColorSpaceCreateDeviceRGB CGColorSpaceCreateDeviceGray CGColorSpaceRelease
    CGImageGetWidth CGImageGetHeight CGImageRelease CGImageRetain CGImageGetDataProvider
    CGDataProviderCopyData CGDataProviderRelease CGColorSpaceCreateWithName kCGColorSpaceSRGB
    CGRectZero CGPointZero CGSizeZero CGRectContainsPoint CGRectIntersectsRect
    CGContextSetFontSmoothingStyle CGShieldingWindowLevel""".split()
)
write_stub("CoreGraphics", graphics)
# cpal and coreaudio-rs, through objc2-core-audio and objc2-audio-toolbox.
write_stub(
    "CoreAudio",
    """
    AudioObjectGetPropertyData AudioObjectGetPropertyDataSize AudioObjectSetPropertyData
    AudioObjectHasProperty AudioObjectIsPropertySettable AudioObjectAddPropertyListener
    AudioObjectRemovePropertyListener AudioHardwareCreateAggregateDevice
    AudioHardwareDestroyAggregateDevice""".split(),
    # https://developer.apple.com/documentation/coreaudio/capturing-system-audio-with-core-audio-taps
    versioned={"14.2": ["AudioHardwareCreateProcessTap", "AudioHardwareDestroyProcessTap"]},
)
write_stub(
    "AudioToolbox",
    """
    AudioComponentFindNext AudioComponentInstanceNew AudioComponentInstanceDispose
    AudioComponentCopyName AudioComponentGetDescription AudioUnitInitialize
    AudioUnitUninitialize AudioUnitGetProperty AudioUnitSetProperty AudioUnitRender
    AudioOutputUnitStart AudioOutputUnitStop""".split(),
)
# rfd's file dialogs, through objc2-uniform-type-identifiers.
write_stub(
    "UniformTypeIdentifiers",
    """
    UTTypeItem UTTypeContent UTTypeData UTTypeDirectory UTTypeFolder UTTypeText
    UTTypePlainText UTTypeUTF8PlainText UTTypeURL UTTypeFileURL UTTypeJSON UTTypePDF
    UTTypeImage UTTypePNG UTTypeJPEG UTTypeAudio UTTypeMovie UTTypeApplication
    UTTypeExecutable""".split(),
    classes=["UTType"],
)
write_stub(
    "OpenDirectory",
    """
    ODNodeCreateWithName ODQueryCreateWithNode ODQueryCopyResults ODRecordCopyValues
    kODAttributeTypePrimaryGroupID kODAttributeTypeRecordName kODAttributeTypeUniqueID
    kODRecordTypeUsers kODSessionDefault""".split(),
)
write_stub(
    "Foundation",
    """
    NSClassFromString NSStringFromClass NSSelectorFromString NSStringFromSelector
    NSHomeDirectory NSTemporaryDirectory NSUserName NSFullUserName NSLog
    NSSearchPathForDirectoriesInDomains NSDefaultRunLoopMode NSRunLoopCommonModes
    NSFileSize NSFileModificationDate NSUnderlyingErrorKey NSLocalizedDescriptionKey
    NSCocoaErrorDomain NSURLErrorDomain NSFoundationVersionNumber""".split(),
    classes="""NSArray NSMutableArray NSData NSMutableData NSDate NSDictionary
    NSMutableDictionary NSError NSException NSFileManager NSFileHandle NSBundle
    NSNotificationCenter NSNumber NSNull NSObject NSProcessInfo NSRunLoop NSSet
    NSMutableSet NSString NSMutableString NSThread NSTimer NSURL NSURLRequest
    NSURLSession NSUserDefaults NSValue NSAutoreleasePool""".split(),
)
write_stub(
    "libobjc",
    """
    objc_getClass objc_getMetaClass objc_getProtocol objc_lookUpClass objc_getClassList
    objc_allocateClassPair objc_registerClassPair objc_disposeClassPair objc_msgSend
    objc_msgSendSuper objc_msgSendSuper2 objc_retain objc_release objc_autorelease
    objc_autoreleasePoolPush objc_autoreleasePoolPop objc_retainAutoreleasedReturnValue
    objc_retainAutorelease objc_retainAutoreleaseReturnValue objc_autoreleaseReturnValue
    objc_retainBlock objc_alloc objc_allocWithZone objc_alloc_init objc_storeStrong
    objc_initWeak objc_loadWeakRetained objc_destroyWeak objc_storeWeak objc_copyWeak
    objc_moveWeak objc_sync_enter objc_sync_exit objc_exception_throw objc_begin_catch
    objc_end_catch objc_exception_rethrow __objc_personality_v0 objc_setAssociatedObject
    objc_getAssociatedObject sel_registerName sel_getName sel_isEqual object_getClass
    object_getClassName object_setClass class_addMethod class_addIvar class_addProtocol
    class_getSuperclass class_getName class_getInstanceSize class_getInstanceVariable
    class_getInstanceMethod class_getClassMethod class_respondsToSelector class_isMetaClass
    class_conformsToProtocol class_getMethodImplementation ivar_getOffset method_getImplementation
    method_getName method_getTypeEncoding method_getNumberOfArguments protocol_getName
    protocol_copyMethodDescriptionList method_setImplementation OBJC_EHTYPE_id""".split(),
    x86="objc_msgSend_stret objc_msgSendSuper_stret objc_msgSendSuper2_stret objc_msgSend_fpret".split(),
)
(DATA / "macos-additions.json").write_text(json.dumps(ADDITIONS, sort_keys=True, indent=2) + "\n")

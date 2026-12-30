#!/usr/bin/env bash
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fixture=tests/fixtures/native-lock
export CARGO_PORTABLE_CACHE_DIR="$work/cache"

for spec in aarch64-apple-darwin.11.0 x86_64-apple-darwin.10.12; do
    triple=${spec%%.*}
    # Force a new link offline, sharing only the downloaded inputs.
    for mode in locked frozen; do
        target/release/cargo-portable build "--$mode" --target "$spec" \
            --target-dir "$work/$mode" --manifest-path "$fixture/Cargo.toml"
    done
    exe="$work/frozen/$triple/debug/native-lock-probe"
    arch=${triple%%-*}
    [[ $(lipo -archs "$exe") == "${arch/aarch64/arm64}" ]]
    minimum=$(otool -l "$exe" | awk '
        $1 == "cmd" { legacy = ($2 == "LC_VERSION_MIN_MACOSX") }
        $1 == "minos" || (legacy && $1 == "version") { print $2 }
    ')
    [[ $minimum == "${spec#*.}" ]]
    # Homebrew OpenSSL would leave absolute install names in the executable.
    prefix=$(sed -n 's/^native_prefix=//p' "$work/frozen/cargo-portable/$spec"/*/config)
    if [[ $arch == aarch64 ]]; then
        # libxml2 depends on conda iconv at runtime. Its header would redirect
        # C calls to libiconv_open, which the SDK doesn't export.
        cat >"$work/iconv.c" <<'EOF'
#include <iconv.h>
#include <libxml/parser.h>
int main(void) {
    xmlInitParser();
    return iconv_close(iconv_open("UTF-8", "UTF-8"));
}
EOF
        for lib in iconv iconv.2; do
            "$work/frozen/cargo-portable/$spec"/*/cc -I"$prefix/include/libxml2" \
                "$work/iconv.c" -lxml2 "-l$lib" -o "$work/iconv"
            otool -L "$work/iconv" | grep -F /usr/lib/libiconv.2.dylib
            otool -L "$work/iconv" | grep -F @rpath/libxml2.
        done

        # A losing directory is harmless. Opening its versioned library,
        # even through an object file's implicit request, must reject the link.
        cc=("$work/frozen/cargo-portable/$spec"/*/cc)
        cp "$prefix/lib/libcrypto.dylib" "$work/libcrypto.dylib"
        cp "$prefix/lib/libcrypto.dylib" "$work/libcrypto.3.dylib"
        cat >"$work/crypto.c" <<'EOF'
#ifdef AUTO
#pragma comment(lib, "crypto.3")
#endif
extern unsigned long OpenSSL_version_num(void);
int main(void) { return OpenSSL_version_num() == 0; }
EOF
        "${cc[0]}" "$work/crypto.c" -L"$prefix/lib" -L"$work" -lcrypto -o "$work/ok"
        for flag in -lcrypto.3 -Wl,-weak-lcrypto.3 -DAUTO; do
            if "${cc[0]}" -fms-extensions "$work/crypto.c" -L"$work" "$flag" \
                -o "$work/rejected" >"$work/log" 2>&1; then
                exit 1
            fi
            grep -F 'libcrypto.3.dylib conflicts with locked' "$work/log"
            [[ ! -e $work/rejected ]]
        done
    fi
    for lib in ssl crypto; do
        otool -L "$exe" | grep -F "@rpath/lib$lib.3.dylib"
        ln -s "$prefix/lib/lib$lib.dylib" "$work/frozen/$triple/lib$lib.3.dylib"
    done
    version=$(jq -er --arg spec "$spec" '.targets[$spec].packages[].filename |
        select(startswith("openssl-")) | split("-")[1]' "$fixture/Portable.lock")
    DYLD_LIBRARY_PATH="$work/frozen/$triple" "$exe" | grep -F "OpenSSL $version "
done

# On the native target openssl-sys reads these overrides instead of pkg-config.
host=$(rustc -vV | sed -n 's/^host: //p')
for setting in OPENSSL_STATIC=1 OPENSSL_LIBS=other; do
    if env "$setting" target/release/cargo-portable build --frozen --target "$host" \
        --target-dir "$work/frozen" --manifest-path "$fixture/Cargo.toml" >"$work/log" 2>&1; then
        exit 1
    fi
    grep -F "unset ${setting%=*}: locked OpenSSL" "$work/log"
done

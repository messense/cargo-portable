#!/usr/bin/env bash
# Run a native GNU/Linux release binary with CentOS 7's loader and libraries.
set -euo pipefail
arch=$(uname -m)
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
(
    cd "$root"
    case "$arch" in
        x86_64)
            repo=7.9.2009/os/x86_64
            glibc=49eb081de1ddd13f5440abdbb3b42cdd01d11b74d624793ae1b80a1cf432551b
            libgcc=cb1967fba485ad3da345e33018c0e8b367359f251c6b1a8847a4976579d74ffa
            zlib=35c675532754fb15dce330b8f56f3627efa453382d7888b2b9a55cfffb39be0e ;;
        aarch64)
            repo=altarch/7.9.2009/os/aarch64
            glibc=ca1976545bcd4a6c099f1b3e2505469083b6bb4901d2517275a8da4138c0b21a
            libgcc=4f44c5be70ed9d8d74c2a616cde92a842b15eefaccd766959e5fbd7fbe965d2d
            zlib=629cfdddad600e61a65b748ff022693ba9cb10dcdbd5be21287d9d06f180738c ;;
        *) exit 1 ;;
    esac
    for pkg in glibc-2.17-317.el7 libgcc-4.8.5-44.el7 zlib-1.2.7-18.el7; do
        name=${pkg%%-*}
        curl -fsSL --retry 3 "https://vault.centos.org/$repo/Packages/$pkg.$arch.rpm" -o pkg.rpm
        echo "${!name}  pkg.rpm" | sha256sum -c -
        rpm2cpio pkg.rpm | cpio -idm --quiet
    done
)
# Invoking ld-2.17.so directly can run PIE constructors twice. Let the kernel
# load it through PT_INTERP on a disposable copy instead.
binary=$1
shift
mkdir "$root/bin"
cp "$binary" "$root/bin/probe"
patchelf --set-interpreter "$root/lib64/ld-2.17.so" "$root/bin/probe"
LD_BIND_NOW=1 LD_LIBRARY_PATH="$root/lib64:$root/usr/lib64:$(dirname "$binary")/../lib" \
    "$root/bin/probe" "$@"

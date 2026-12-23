#!/bin/bash
# Maintainer-only, on x86-64 Linux with gcc-multilib, flex, bison and gawk.
# Run in a fresh directory containing the four unpacked source trees.
set -euo pipefail
export LC_ALL=C
src=$PWD
arch=$1
case $arch in
    x86_64) bits=64 ;;
    i686) bits=32 ;;
    *) exit 1 ;;
esac
root=$src/build-$arch
inc=$root/usr/include
mkdir -p "$root"/{kernel,mig,libc} "$inc/hurd"

# Only install Mach's public headers and Hurd's interface definitions
# (INSTHDRS in hurd/hurd/Makefile). Neither needs a running Mach kernel.
cd "$root/kernel"
CC="gcc -m$bits" "$src"/gnumach-*/configure --host="$arch-gnu" --prefix=/usr --build=x86_64-linux-gnu
make install-data DESTDIR="$root"
cp "$src"/hurd-*/hurd/{*.defs,hurd_types.h,version.h,ioctl_types.h,paths.h,shared.h,console.h,rtc.h} "$inc/hurd"

# MiG runs on the build host but generates its type constants for the target.
cd "$root/mig"
"$src"/mig-*/configure --prefix="$root/tools" TARGET_CPPFLAGS="-m$bits -I$inc"
make -j4 install

# Use glibc's own sysdeps selection and Machrules, including the shortcut
# renames and the public and internal prototypes. No target code is linked.
cd "$root/libc"
MIG="$root/tools/bin/mig" CC="gcc -m$bits -D__GNU__ -D__MACH__ -D__gnu_hurd__ -U__linux__ -U__linux -Ulinux" \
    "$src"/glibc-*/configure --build=x86_64-linux-gnu --host="$arch-gnu" \
    --prefix=/usr --with-headers="$inc" --disable-werror
make -j4 install-headers install_root="$root"

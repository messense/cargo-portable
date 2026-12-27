#!/usr/bin/env bash
# Linux host: bash scripts/check-lld-crt.sh /absolute/path/to/cargo-portable \
#   aarch64-unknown-linux-gnu qemu-aarch64 -L /usr/aarch64-linux-gnu
set -euo pipefail
bin=$(realpath "$1")
target=$2
shift 2
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
cc() { "$bin" cc --target "$target" -fuse-ld=lld "$@"; }
begin=$(cc -print-file-name=crtbeginS.o)
ordinary=$("$bin" cc --target "$target" -fuse-ld=mold -print-file-name=crtbeginS.o)
[[ $begin == "${ordinary%/*}/lld/crtbeginS.o" && -f $ordinary ]]
if readelf -SW "$ordinary" | grep -E ' \.(ctors|dtors) '; then exit 1; fi

cat > part.c <<'C'
extern int puts(const char *);
static void up(void) { puts(ID "+" PART); }
static void down(void) { puts(ID "-" PART); }
__attribute__((used, section(".ctors"), aligned(64))) static void (*start)(void) = up;
__attribute__((used, section(".dtors"), aligned(64))) static void (*stop)(void) = down;
C
cat > image.c <<'C'
#include <stdio.h>
#include <stdlib.h>
extern void *__dso_handle;
__attribute__((constructor)) static void init(void) {
    if (__dso_handle != &__dso_handle) abort();
    puts(ID " init");
}
__attribute__((destructor)) static void fini(void) { puts(ID " fini"); }
#ifdef LIB
static void cleanup(void) { puts(ID " cleanup"); }
__attribute__((constructor)) static void reg(void) { if (atexit(cleanup)) abort(); }
#else
#include <dlfcn.h>
static void *load(const char *name) {
    void *h = dlopen(name, RTLD_NOW | RTLD_GLOBAL);
    if (!h) { puts(dlerror()); exit(1); }
    return h;
}
int main(void) {
    void *a = load("./a.so");
    void *b = load("./b.so");
    if (dlclose(load("./a.so"))) return 1;
    puts("retained");
    return dlclose(a) || dlclose(load("./a.so")) || dlclose(b);
}
#endif
C
for id in a b main; do
    opts=(-shared -DLIB)
    out=$id.so
    if [[ $id == main ]]; then opts=(-ldl); out=main; fi
    for n in 1 2; do
        cc -fPIC -DID="\"$id\"" -DPART="\"$n\"" -c part.c -o "$n.o"
    done
    cc -fPIC -DID="\"$id\"" 1.o 2.o image.c "${opts[@]}" -o "$out"
    if readelf --dyn-syms -W "$out" | grep -E '__dso_handle|__(C|D)TOR_END__'; then exit 1; fi
done
"$@" ./main >actual
diff -u - actual <<'EXPECTED'
main+2
main+1
main init
a+2
a+1
a init
b+2
b+1
b init
retained
a fini
a-1
a-2
a cleanup
a+2
a+1
a init
a fini
a-1
a-2
a cleanup
b fini
b-1
b-2
b cleanup
main fini
main-1
main-2
EXPECTED

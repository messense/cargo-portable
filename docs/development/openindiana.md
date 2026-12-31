---
icon: lucide/server
---

# SPARC testing with OpenIndiana

This test procedure runs `sparcv9-sun-solaris` repository fixtures under full-system QEMU on a SPARC V9 illumos kernel. Linux user-mode `qemu-sparc64` cannot supply Solaris system calls. This checks startup, the C ABI, and Rust execution, **not compatibility with Oracle Solaris 11.4**. The Rust fixtures require two guest-only workarounds.

Run the commands from the repository root in one Bash session on x86-64 Linux. Install Rust, [`mold`](../reference/compilers.md#targets-requiring-external-linkers), Clang with the `sparcv9` backend, GNU tar, and Docker. Only the guest needs Docker. Reserve room for a 20 GiB virtual disk and the appliance image.

## Build the fixtures on the host

```bash
set -e -o pipefail
t=sparcv9-sun-solaris
rustup target add "$t"
cargo build --release --locked
cpbin=target/release/cargo-portable
out=$PWD/target/oi-test
bin=$out/$t/release
src=tests/fixtures/openindiana
for f in hello ctest; do
    "$cpbin" build --release --locked --audit --target "$t" \
        --manifest-path "tests/fixtures/$f/Cargo.toml" --target-dir "$out"
done
"$cpbin" cc --target "$t" -O2 "$src/abi.c" -lpthread -o "$bin/abi"
"$cpbin" cc --target "$t" -O2 -funwind-tables "$src/fde.c" -ldl -o "$bin/fde"
"$cpbin" cc --target "$t" -O2 -fPIC -shared "$src/xpg.c" -lsocket -o "$bin/xpg.so"
tar --format=ustar -cf "$out/test.tar" -C "$bin" abi fde hello ctest xpg.so
```

## Boot an isolated guest

This pins the OpenIndiana Hipster 2025.12 appliance with its Niagara QEMU build. The entrypoint override enables buffered disk I/O on hosts where direct I/O fails. Keep networking off because the appliance automates root login. Start the console watcher immediately. Boot takes about 11 minutes.

```bash
image=ghcr.io/ryancnelson/sparc64-qemu-openindiana-20g@sha256:fa0e671daa2ce6b2af33e49a207bd6f09d8f9ef5d5965b1fed8b6066749684f9
vm=$(docker run -d --rm --network none -e NIAGARA_NETWORK=off -e CONSOLE_MODE=socket \
    --tmpfs /run/unit100:rw,size=1200m,mode=0700 --entrypoint /bin/bash "$image" \
    -c 'sed s/cache=none/cache=writeback/g /usr/local/sbin/illumos-appliance-entrypoint | bash')
docker exec -e AUTO_BOOT_REQUIRED=1 -e CONSOLE_SOCKET=/state/console.sock \
    -e EVIDENCE_PATH=/state/boot.log "$vm" appliance-smoke-login
guest() {
    docker exec "$vm" appliance-guest-command --socket /state/console.sock \
        --transcript /state/run.log --command "$1"
}
guest 'uname -a'
```

Look for `sun4v sparc`. The `guest` function runs one command at a time in the same serial shell and returns its exit status. If boot fails, inspect `docker logs "$vm"` and `/state/boot.log` inside the container.

## Transfer and run the tests

Use only this appliance's **disposable carrier disk**. The host writes at 256 MiB (4096 x 65536 bytes), and the guest reads the same offset in 32 KiB blocks. Never substitute a host device or the guest root disk.

```bash
blocks=$(( ($(stat -c%s "$out/test.tar") + 32767) / 32768 ))
docker exec -i "$vm" dd of=/run/unit100/carrier-unit100.raw \
    bs=65536 seek=4096 conv=notrunc < "$out/test.tar"
guest "mkdir -p /tmp/oi-test && cd /tmp/oi-test && dd if=/dev/rdsk/c1d0s2 of=test.tar bs=32768 skip=8192 count=$blocks && tar xf test.tar"
guest 'export LD_LIBRARY_PATH_64=/usr/gcc/13/lib/sparcv9'
guest 'CHECK=V9 ./abi one "two words"'
guest 'LD_PRELOAD_64=./xpg.so ./ctest'
```

`abi` should print `V9 ABI ok` and `atexit ok`. It checks arguments, the environment, register layout, stack alignment, pthreads, and quad arithmetic without a preload. `ctest` should print `sha256(abc)=[ba, 78, 16, bf]` and `sqlite=3.50.2 3`. The preload maps missing Solaris XPG7 names to illumos functions for these tests only. Never deploy it or the sysroot's link stubs.

## Check unwinding before running hello

`hello` catches an intentional panic. OpenIndiana's GCC 13.4.0 runtime has an empty `.eh_frame_hdr` search table even though `.eh_frame` contains frame descriptions. The probe asks `_Unwind_Find_FDE` for `main` and for libgcc's own `_Unwind_RaiseException`. On the affected image only the second lookup fails (`libgcc raise frame=0`), and `hello` aborts with the stock library.

```bash
guest 'elfdump -u "$LD_LIBRARY_PATH_64/libgcc_s.so.1" | head -9'
if ! guest './fde'; then
    echo 'Check the probe output before continuing.'
fi
```

If both addresses are nonzero, skip the next block. For the pinned library only, mark the frame count and table encodings as `DW_EH_PE_omit` in a private copy so libgcc scans the frame records. The digest guard ties the byte offset to this exact file. Leave the system library untouched.

```bash
guest 'lib=$LD_LIBRARY_PATH_64/libgcc_s.so.1; test "$(digest -a sha256 "$lib")" = dde68a2532e24b2e0ffb38642ee27a6763227035266399faa7fd8787d0ad85af && mkdir linear && cp "$lib" linear/libgcc_s.so.1'
guest 'printf "\377\377" | dd of=linear/libgcc_s.so.1 bs=1 seek=1138 conv=notrunc'
guest 'export LD_LIBRARY_PATH_64=$PWD/linear'
```

Run `fde` and `hello`:

```bash
guest './fde && LD_PRELOAD_64=./xpg.so ./hello'
```

Require two nonzero addresses, `hello args=1 map=3 unwind_ok=true t=true` after the panic message, and `GUEST_COMMAND=PASS rc=0`. A pass with the private copy does not validate the stock unwinder. When finished, discard the container and its anonymous volume:

```bash
docker stop "$vm"
```

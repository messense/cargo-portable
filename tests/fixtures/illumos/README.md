# Run the ARM64 illumos fixture on Braich

Build on the host with nightly, `rust-src` and AArch64-capable Clang. The
fixture uses `cc` to compile C against the `illumos-arm64` header part. For a
local pack, set `CARGO_PORTABLE_DATA` to the directory containing its archive.
Run from the repository root:

```sh
rustup toolchain install nightly --component rust-src
cargo build --locked
RUSTUP_TOOLCHAIN=nightly target/debug/cargo-portable build --locked --audit \
  --target aarch64-unknown-illumos --manifest-path tests/fixtures/illumos/Cargo.toml
mkdir -p binaries/braich
cp tests/fixtures/illumos/target/aarch64-unknown-illumos/debug/illumos binaries/braich/
python3 -m http.server 18991 --bind 127.0.0.1 --directory binaries/braich
```

The guest is only for execution. In a separate terminal and scratch directory,
download the [Braich 151059 image](https://downloads.omnios.org/media/braich/)
and its firmware. The upstream `run` script still names an older image.
These commands use QEMU 10.0.13 with user networking and a disposable disk overlay:

```sh
set -e
url=https://downloads.omnios.org/media/braich
curl -fsSLO "$url/braich-151059.raw.zst"
curl -fsSLO "$url/u-boot.bin"
sha256sum -c <<'EOF'
c6e8faed3d9b1a747a827fbef21101100f1fc148ef19e821ffbf1491f45230b5  braich-151059.raw.zst
3aa554094ffe1d86d7f9637e548d07df804f5034c32ac3da542ee8da6e2e783e  u-boot.bin
EOF
zstd -d --sparse braich-151059.raw.zst
qemu-system-aarch64 -nographic -machine virt -accel tcg,thread=multi \
  -m 3G -smp 2 -cpu cortex-a53 -bios u-boot.bin \
  -netdev user,id=net0 -device virtio-net-device,netdev=net0 \
  -device virtio-blk-device,drive=hd0 \
  -drive file=braich-151059.raw,format=raw,id=hd0,if=none,snapshot=on
```

Wait for the multiuser console (several minutes under TCG). Log in as root
on the fresh image, pressing Return at the password prompt. In the guest:

```sh
uname -a
ipadm create-if -t vioif0
ipadm create-addr -t -T static -a 10.0.2.15/24 vioif0/v4
cd /tmp
curl -fsSO http://10.0.2.2:18991/illumos && chmod +x illumos
ldd -r illumos
./illumos abc; echo rc=$?
LD_BIND_NOW=1 ./illumos abc; echo rc=$?
```

Expect `arm64-gate-0-g1ba5fbc24a` in `uname`, no unresolved references and
both runs ending in `child=23 main=18`, `caught panic`, `rc=0`. The child
starts with its own C TLS counter at 10. Exit QEMU with Ctrl-A, X and stop
the HTTP server with Ctrl-C.

#!/bin/sh
# Linux runtime test only. Pass the uncompressed 6.4.2 release ISO and the
# directory of cargo-portable-built dragonfly, hello and ctest executables.
set -eu
iso=${1:?usage: test-dragonfly.sh dfly-x86_64-6.4.2_REL.iso binary-dir}
bin=${2:?missing binary directory}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Rebuilding the ISO changes file names expected by the BIOS loader. Keep the
# original layout and change only loader.conf and rc on a verified copy. LBAs
# and lengths come from xorriso -indev <iso> -find <path> -exec report_lba --.
cp "$iso" "$work/boot.iso"
echo "972edc4ce9421cba501fbeb2f41dbc7236526441beb113d6204aa62ef0a5d63c  $work/boot.iso" | sha256sum -c -
printf 'kernel_options="-Ch"\nconsole="comconsole"\n#        ' |
    dd of="$work/boot.iso" bs=2048 seek=283302 conv=notrunc status=none
cat > "$work/rc" <<'EOF'
#!/bin/sh
PATH=/sbin:/bin:/usr/sbin:/usr/bin
export PATH
uname -a
mount_tmpfs tmpfs /tmp
mount_cd9660 /dev/cd1 /mnt
ldd /mnt/dragonfly
DFPROBE=guest /mnt/dragonfly
echo DRAGONFLY_EXIT=$?
/mnt/hello
echo HELLO_EXIT=$?
/mnt/ctest
echo CTEST_EXIT=$?
halt -p
exit 0
EOF
test "$(wc -c < "$work/rc")" -le 2855
{ cat "$work/rc"; yes '#'; } | head -c 2855 |
    dd of="$work/boot.iso" bs=2048 seek=282266 conv=notrunc status=none
xorriso -outdev "$work/test.iso" -map "$bin/dragonfly" /dragonfly \
    -map "$bin/hello" /hello -map "$bin/ctest" /ctest -commit
timeout 240 qemu-system-x86_64 -accel tcg -cpu max -m 1536 -smp 2 -nic none \
    -display none -serial "file:$work/serial" -no-reboot -boot d -cdrom "$work/boot.iso" \
    -drive "file=$work/test.iso,media=cdrom,index=3,readonly=on"
tr -d '\r' < "$work/serial" | tee "$work/log"
for name in DRAGONFLY HELLO CTEST; do
    grep -qx "${name}_EXIT=0" "$work/log"
done
grep -q 'catch_unwind payload and Drop OK' "$work/log"
grep -q 'unwind_ok=true t=true' "$work/log"
grep -Fq 'sha256(abc)=[ba, 78, 16, bf] sqlite=3' "$work/log"

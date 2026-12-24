#!/bin/sh
# Run the FreeBSD, NetBSD, illumos or Solaris binaries ci-test.sh built, on
# that OS (CI runs it in a vmactions VM). POSIX sh, as the BSDs have no bash
# by default.
#
# usage: scripts/ci/bsd-run.sh <x86_64-unknown-freebsd|x86_64-unknown-illumos|...> <dir>...
set -u
target=$1
shift
# shellcheck source=scripts/ci/run-fixture.sh
. "$(dirname "$0")/run-fixture.sh"
export LLVM_PROFILE_FILE="${TMPDIR:-/tmp}/hellopgo-$$.profraw"
trap 'rm -f "$LLVM_PROFILE_FILE"' EXIT
failures=0 ran=0
for dir in "$@"; do
    for path in "$dir"/*--"$target"*; do
        [ -f "$path" ] || continue
        file=$(basename "$path")
        fixture=${file%%--*}
        # A cdylib does not run on its own.
        if [ "$fixture" = cdylib ] || [ -z "$(expected "$fixture")" ]; then continue; fi
        ran=$((ran + 1))
        chmod +x "$path"
        name="run $fixture $target ($(basename "$dir"))"
        rm -f "$LLVM_PROFILE_FILE"
        # ci-test.sh pgo builds hellopgo instrumented, so it must write a profile.
        if ! err=$(run_fixture "$fixture" "$path"); then
            echo "FAIL $name: $err"
            failures=$((failures + 1))
        elif [ "$fixture" = hellopgo ] && [ ! -s "$LLVM_PROFILE_FILE" ]; then
            echo "FAIL $name: no profile"
            failures=$((failures + 1))
        else
            echo "ok   $name"
        fi
    done
done
[ "$ran" -gt 0 ] || { echo "FAIL found no $target binaries"; exit 1; }
[ "$failures" -eq 0 ] || { echo "$failures failed"; exit 1; }
echo "all passed"

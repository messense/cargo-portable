# Fixture outputs and the check on them, sourced by ci-test.sh and bsd-run.sh.
# POSIX sh, as the BSDs have no bash by default.

# expected <fixture>: text its output must contain; empty for an unknown fixture.
expected() {
    case $1 in
    hello | hellopgo) echo "hello args=1 map=3 unwind_ok=true t=true" ;;
    ctest) echo "sha256(abc)=[ba, 78, 16, bf] sqlite=3" ;;
    cpptest) echo "from C++: map=2 caught=1 thread_tls=3 rt=1" ;;
    onestep | cmake) echo "cdriver add=5" ;;
    rustlib | rustlibdyn) echo "rustlib linkme=3 inventory=2 add=5" ;;
    rustlibtest) echo "test result: ok. 1 passed" ;;
    cdylib) echo "cdylib add=5" ;;
    sysdeps) echo "sysdeps jemalloc=true zng=true zlib=2" ;;
    wasic | wasionestep) echo "wasic add=5" ;;
    wasicpp) echo "wasicpp add=5" ;;
    bindgen) echo "bindgen sum=5" ;;
    corpus) echo "corpus aws_lc=true openssl=true zstd=true bzip2=true git2=true probe=true" ;;
    esac
}

# run_fixture <fixture> <command>...: the command must exit 0 and print the
# fixture's expected output. A crash after printing is a failure too.
# Prints what went wrong, so call it in a command substitution, which also
# keeps its variables from the caller (POSIX sh has no `local`).
run_fixture() {
    fixture=$1 want=$(expected "$1")
    shift
    [ -n "$want" ] || { echo "no expected output for $fixture"; return 1; }
    log=$(mktemp) || return 1
    status=0
    out=$("$@" 2>"$log") || status=$?
    err=$(tail -n 20 "$log")
    rm -f "$log"
    problem=
    [ "$status" -eq 0 ] || problem="exit status $status; "
    case $out in
    *"$want"*) [ -n "$problem" ] || return 0 ;;
    *) problem="${problem}unexpected output; " ;;
    esac
    echo "${problem}stdout: $out"
    [ -z "$err" ] || echo "stderr: $err"
    return 1
}

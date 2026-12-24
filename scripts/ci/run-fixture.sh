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

# run_fixture <fixture> <command>...: run the command and check its output.
# Prints what went wrong, so call it in a command substitution, which also
# keeps its variables from the caller (POSIX sh has no `local`).
run_fixture() {
    want=$(expected "$1")
    shift
    out=$("$@" 2>/dev/null) || true
    case $out in
    *"$want"*) ;;
    *)
        echo "unexpected output: $out"
        return 1
        ;;
    esac
}

use std::ffi::CStr;

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn glibc_abi_probe() -> i32;
}

#[cfg(target_os = "linux")]
fn run_probe() -> bool {
    unsafe { glibc_abi_probe() == 1 }
}

#[cfg(not(target_os = "linux"))]
fn run_probe() -> bool {
    true
}

fn check_aws_lc() -> bool {
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, b"abc");
    digest.as_ref()[..4] == [0xba, 0x78, 0x16, 0xbf]
}

fn check_openssl() -> bool {
    let ver = unsafe { CStr::from_ptr(openssl_sys::OpenSSL_version(openssl_sys::OPENSSL_VERSION)) };
    ver.to_str().is_ok_and(|s| s.contains("OpenSSL"))
}

fn check_zstd() -> bool {
    let input = b"cargo-portable zstd roundtrip cargo-portable zstd roundtrip";
    let bound = unsafe { zstd_sys::ZSTD_compressBound(input.len()) };
    let mut compressed = vec![0u8; bound];
    let csize = unsafe {
        zstd_sys::ZSTD_compress(
            compressed.as_mut_ptr().cast(),
            compressed.len(),
            input.as_ptr().cast(),
            input.len(),
            1,
        )
    };
    if unsafe { zstd_sys::ZSTD_isError(csize) } != 0 {
        return false;
    }
    let mut out = vec![0u8; input.len()];
    let dsize = unsafe {
        zstd_sys::ZSTD_decompress(
            out.as_mut_ptr().cast(),
            out.len(),
            compressed.as_ptr().cast(),
            csize,
        )
    };
    (unsafe { zstd_sys::ZSTD_isError(dsize) == 0 }) && dsize == input.len() && out == input
}

fn check_bzip2() -> bool {
    let mut stream: bzip2_sys::bz_stream = unsafe { std::mem::zeroed() };
    let init = unsafe { bzip2_sys::BZ2_bzCompressInit(&mut stream, 1, 0, 0) };
    if init != bzip2_sys::BZ_OK {
        return false;
    }
    unsafe { bzip2_sys::BZ2_bzCompressEnd(&mut stream) == bzip2_sys::BZ_OK }
}

fn check_git2() -> bool {
    let (mut major, mut minor, mut rev) = (0, 0, 0);
    unsafe {
        libgit2_sys::git_libgit2_init();
        libgit2_sys::git_libgit2_version(&mut major, &mut minor, &mut rev);
        libgit2_sys::git_libgit2_shutdown();
    }
    major >= 1
}

fn main() {
    // Exercise statx and both Rust and native entropy sources under seccomp.
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        assert!(std::fs::metadata(".").unwrap().is_dir());
        std::hint::black_box(std::hash::RandomState::new());
        aws_lc_rs::rand::fill(&mut [0; 32]).expect("AWS-LC randomness");
    }

    println!(
        "corpus aws_lc={} openssl={} zstd={} bzip2={} git2={} probe={}",
        check_aws_lc(),
        check_openssl(),
        check_zstd(),
        check_bzip2(),
        check_git2(),
        run_probe()
    );
}

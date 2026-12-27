use super::*;

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

#[test]
fn filters_cxx_and_abi_files_per_target() {
    let all_cxx = s(&[
        "src/vector.cpp",
        "src/filesystem/operations.cpp",
        "src/filesystem/path.cpp",
        "src/support/win32/support.cpp",
        "src/atomic.cpp",
        "src/mutex.cpp",
        "src/thread.cpp",
    ]);
    let all_abi = s(&[
        "src/cxa_guard.cpp",
        "src/cxa_exception.cpp",
        "src/cxa_personality.cpp",
        "src/cxa_noexception.cpp",
        "src/cxa_thread_atexit.cpp",
    ]);

    let wasip1 = Target::parse("wasm32-wasip1").unwrap();
    let tz = s(&["src/tz.cpp", "src/tzdb_list.cpp"]);
    assert!(filter_cxx_files(tz, &wasip1).is_empty());
    assert_eq!(
        filter_cxx_files(all_cxx.clone(), &wasip1),
        s(&["src/vector.cpp"])
    );
    assert_eq!(
        filter_abi_files(all_abi.clone(), &wasip1),
        s(&["src/cxa_guard.cpp", "src/cxa_noexception.cpp"])
    );

    let wasi_threads = Target::parse("wasm32-wasip1-threads").unwrap();
    assert_eq!(
        filter_cxx_files(all_cxx.clone(), &wasi_threads),
        s(&[
            "src/vector.cpp",
            "src/atomic.cpp",
            "src/mutex.cpp",
            "src/thread.cpp"
        ])
    );
    assert_eq!(
        filter_abi_files(all_abi.clone(), &wasi_threads),
        s(&[
            "src/cxa_guard.cpp",
            "src/cxa_noexception.cpp",
            "src/cxa_thread_atexit.cpp"
        ])
    );

    let linux = Target::parse("x86_64-unknown-linux-gnu.2.17").unwrap();
    assert_eq!(
        filter_cxx_files(all_cxx.clone(), &linux),
        s(&[
            "src/vector.cpp",
            "src/filesystem/operations.cpp",
            "src/filesystem/path.cpp",
            "src/atomic.cpp",
            "src/mutex.cpp",
            "src/thread.cpp"
        ])
    );
    assert_eq!(
        filter_abi_files(all_abi.clone(), &linux),
        s(&[
            "src/cxa_guard.cpp",
            "src/cxa_exception.cpp",
            "src/cxa_personality.cpp",
            "src/cxa_thread_atexit.cpp"
        ])
    );

    let mingw = Target::parse("x86_64-pc-windows-gnu").unwrap();
    assert_eq!(filter_cxx_files(all_cxx, &mingw).len(), 7);
    assert_eq!(
        filter_abi_files(all_abi, &mingw),
        s(&[
            "src/cxa_guard.cpp",
            "src/cxa_exception.cpp",
            "src/cxa_personality.cpp"
        ])
    );
}

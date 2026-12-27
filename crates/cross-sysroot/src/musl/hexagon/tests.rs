use super::*;

#[test]
fn overlay_selects_only_regular_hexagon_port_files() {
    let mut tar = tar::Builder::new(Vec::new());
    for file in [
        "arch/hexagon/bits/test.h",
        "arch/hexagon2/test.h",
        "src/thread/hexagon/test.s",
        "src/math/hexagon/test.c",
        "src/thread/test.c",
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(0o644);
        tar.append_data(&mut header, format!("fork/{file}"), &b"x"[..])
            .unwrap();
    }
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Symlink);
    link.set_size(0);
    tar.append_link(&mut link, "fork/arch/hexagon/link.h", "bits/test.h")
        .unwrap();
    let bytes = tar.into_inner().unwrap();
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        download::unpack_tar(&bytes[..], dir.path(), 1, port_file).unwrap(),
        2
    );
    assert!(dir.path().join("arch/hexagon/bits/test.h").is_file());
    assert!(dir.path().join("src/thread/hexagon/test.s").is_file());
}

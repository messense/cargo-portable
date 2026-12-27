use super::*;

#[test]
fn coff_rs_object_patches_make_ctors_writable_and_rename_eh_frame() {
    use object::read::coff::CoffFile;
    use object::write::{Object as WriteObject, SectionKind};
    use object::{Architecture, BinaryFormat, Endianness, Object, ObjectSection, SectionFlags, pe};

    let mut begin_obj =
        WriteObject::new(BinaryFormat::Coff, Architecture::I386, Endianness::Little);
    let ctors = begin_obj.add_section(
        Vec::new(),
        b".ctors.65535".to_vec(),
        SectionKind::ReadOnlyData,
    );
    begin_obj.append_section_data(ctors, &[1, 2, 3, 4], 4);
    let patched_begin = patch_coff_rsbegin(begin_obj.write().unwrap()).unwrap();
    let parsed_begin = CoffFile::<_, pe::ImageFileHeader>::parse(patched_begin.as_slice()).unwrap();
    let sec = parsed_begin.section_by_name(".ctors.65535").unwrap();
    let SectionFlags::Coff { characteristics } = sec.flags() else {
        panic!("expected COFF section flags");
    };
    assert_ne!(characteristics & pe::IMAGE_SCN_MEM_WRITE, 0);

    let mut end_obj = WriteObject::new(BinaryFormat::Coff, Architecture::I386, Endianness::Little);
    let eh = end_obj.add_section(Vec::new(), b".eh_frame".to_vec(), SectionKind::ReadOnlyData);
    end_obj.append_section_data(eh, &[0, 0, 0, 0], 4);
    let patched_end = patch_coff_rsend(end_obj.write().unwrap()).unwrap();
    let parsed_end = CoffFile::<_, pe::ImageFileHeader>::parse(patched_end.as_slice()).unwrap();
    assert!(parsed_end.section_by_name(".eh_frame").is_none());
    assert!(parsed_end.section_by_name(".eh_frame$z").is_some());
}

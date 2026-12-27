use super::*;

#[test]
fn arm64ec_bigobj_round_trips_without_indexing_anti_dependencies() {
    use object::pod::from_bytes_mut;
    let mut obj =
        vec![0u8; size_of::<pe::AnonObjectHeaderBigobj>() + 3 * pe::IMAGE_SIZEOF_SYMBOL_EX + 4];
    let (header, tail) = from_bytes_mut::<pe::AnonObjectHeaderBigobj>(&mut obj).unwrap();
    header.sig2.set(LittleEndian, 0xffff);
    header.version.set(LittleEndian, 2);
    header
        .machine
        .set(LittleEndian, pe::IMAGE_FILE_MACHINE_ARM64EC);
    header.class_id = pe::ANON_OBJECT_HEADER_BIGOBJ_CLASS_ID;
    header
        .pointer_to_symbol_table
        .set(LittleEndian, size_of::<pe::AnonObjectHeaderBigobj>() as u32);
    header.number_of_symbols.set(LittleEndian, 3);
    let (symbol, tail) = from_bytes_mut::<pe::ImageSymbolEx>(tail).unwrap();
    symbol.name = *b"defined\0";
    symbol.storage_class = pe::IMAGE_SYM_CLASS_EXTERNAL;
    symbol
        .section_number
        .set(LittleEndian, pe::IMAGE_SYM_ABSOLUTE);
    let (weak, tail) = from_bytes_mut::<pe::ImageSymbolEx>(tail).unwrap();
    weak.name = *b"omitted\0";
    weak.storage_class = pe::IMAGE_SYM_CLASS_WEAK_EXTERNAL;
    weak.number_of_aux_symbols = 1;
    let (aux, _) = from_bytes_mut::<pe::ImageAuxSymbolWeak>(tail).unwrap();
    aux.weak_search_type
        .set(LittleEndian, pe::IMAGE_WEAK_EXTERN_ANTI_DEPENDENCY);
    tail[pe::IMAGE_SIZEOF_SYMBOL_EX..].copy_from_slice(&4u32.to_le_bytes());
    for name in ["a.o", "a-long-member-name.obj"] {
        let members = [(name.to_owned(), obj.clone())];
        let bytes = encode(&members, Kind::Coff).unwrap();
        let index = &bytes[..bytes.len() - obj.len()];
        let has = |s: &[u8]| index.windows(s.len()).any(|w| w == s);
        assert!(has(b"/<ECSYMBOLS>/"));
        assert!(has(b"defined\0"));
        assert!(!has(b"omitted\0"));
        assert_eq!(parse(&bytes).unwrap(), members);
    }
}

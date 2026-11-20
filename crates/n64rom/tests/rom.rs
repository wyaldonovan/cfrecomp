use n64rom::{Cic, Rom, RomError};

fn synth() -> Vec<u8> {
    // 0x1000 bytes, big-endian header
    let mut b = vec![0u8; 0x1000];
    b[0..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    b[8..12].copy_from_slice(&0x8000_0400u32.to_be_bytes());
    b[0x20..0x2E].copy_from_slice(b"Clayfighter SC");
    b[0x3B..0x3F].copy_from_slice(b"NC2E");
    b
}

#[test]
fn z64_v64_n64_load_the_same() {
    let z = synth();
    let v: Vec<u8> = z.chunks(2).flat_map(|c| [c[1], c[0]]).collect();
    let n: Vec<u8> = z.chunks(4).flat_map(|c| [c[3], c[2], c[1], c[0]]).collect();
    let a = Rom::from_bytes(z.clone()).unwrap();
    assert_eq!(a.bytes(), &z[..]);
    assert_eq!(Rom::from_bytes(v).unwrap().bytes(), a.bytes());
    assert_eq!(Rom::from_bytes(n).unwrap().bytes(), a.bytes());
}

#[test]
fn header_fields() {
    let h = Rom::from_bytes(synth()).unwrap().header();
    assert_eq!(h.name, "Clayfighter SC");
    assert_eq!(&h.code, b"NC2E");
    assert_eq!(h.entry, 0x8000_0400);
}

#[test]
fn unknown_byte_order_is_an_error() {
    let mut b = synth();
    b[0..4].copy_from_slice(&[1, 2, 3, 4]);
    assert!(matches!(Rom::from_bytes(b), Err(RomError::UnknownByteOrder(_))));
}

#[test]
fn wrong_game_names_the_expected_one() {
    let mut b = synth();
    b[0x3B..0x3F].copy_from_slice(b"NSME");
    let e = Rom::from_bytes(b).unwrap().check_clay_fighter().unwrap_err();
    assert!(e.to_string().contains("NC2E"), "{e}");
}

#[test]
fn right_game_passes_the_check() {
    Rom::from_bytes(synth()).unwrap().check_clay_fighter().unwrap();
}

#[test]
fn too_small() {
    assert!(matches!(Rom::from_bytes(vec![0x80, 0x37]), Err(RomError::TooSmall)));
}

#[test]
fn unknown_boot_chip_reports_its_crc() {
    assert!(matches!(Rom::from_bytes(synth()).unwrap().cic(), Cic::Other(_)));
}

#[test]
#[ignore]
fn users_rom() {
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    let r = Rom::open(path.as_ref()).unwrap();
    r.check_clay_fighter().unwrap();
    assert!(matches!(r.cic(), Cic::Cic6102), "{:?}", r.cic());
    assert_eq!(r.bytes().len(), 16 * 1024 * 1024);
    assert!(r.is_known_good(), "your ROM should be the known good USA dump");
}

#[test]
fn synthetic_rom_is_not_the_known_good_dump() {
    assert!(!Rom::from_bytes(synth()).unwrap().is_known_good());
}

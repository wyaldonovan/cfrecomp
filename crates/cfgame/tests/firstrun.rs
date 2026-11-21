//! The first run's ROM check, with synthetic ROM images of our own (a
//! header and nothing else): never the game's bytes.

use cfgame::firstrun::{check_rom, check_rom_with};
use std::path::PathBuf;

fn image(name: &[u8], code: &[u8; 4]) -> Vec<u8> {
    let mut b = vec![0u8; 0x1000];
    b[0..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    b[8..12].copy_from_slice(&0x8000_0400u32.to_be_bytes());
    b[0x20..0x20 + name.len()].copy_from_slice(name);
    b[0x3B..0x3F].copy_from_slice(code);
    b
}

fn file(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cfgame-firstrun-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

#[test]
fn missing_rom_says_so() {
    let p = std::env::temp_dir().join("cfgame-no-such-rom.z64");
    let e = check_rom(&p).err().unwrap();
    assert!(e.starts_with("That file is not there any more:"), "{e}");
    assert!(e.contains("cfgame-no-such-rom.z64"), "{e}");
}

#[test]
fn not_a_rom_says_so() {
    let e = check_rom(&file("notes.z64", b"these are my notes, not a game")).err().unwrap();
    assert!(e.contains("not an N64 ROM"), "{e}");
    let e = check_rom(&file("big.z64", &vec![7u8; 0x2000])).err().unwrap();
    assert!(e.contains("not an N64 ROM"), "{e}");
}

#[test]
fn other_game_is_named() {
    let e = check_rom(&file("other.z64", &image(b"SUPER RACER", b"NSRE"))).err().unwrap();
    assert_eq!(e, "This is SUPER RACER, not Clay Fighter: Sculptor's Cut");
}

#[test]
fn pal_region_is_named() {
    let e = check_rom(&file("pal.z64", &image(b"Clayfighter SC", b"NC2P"))).err().unwrap();
    assert_eq!(e, "This is the European version; you need the USA one (NC2E)");
    let e = check_rom(&file("jp.z64", &image(b"Clayfighter SC", b"NC2J"))).err().unwrap();
    assert_eq!(e, "This is the Japanese version; you need the USA one (NC2E)");
}

#[test]
fn byte_swapped_copy_is_accepted() {
    let z = image(b"Clayfighter SC", b"NC2E");
    let v: Vec<u8> = z.chunks(2).flat_map(|c| [c[1], c[0]]).collect();
    let n: Vec<u8> = z.chunks(4).flat_map(|c| [c[3], c[2], c[1], c[0]]).collect();
    // Our synthetic image stands in for the known good dump here.
    let good = n64rom::Rom::from_bytes(z.clone()).unwrap().identity();
    let known = |r: &n64rom::Rom| r.identity() == good;
    for (name, bytes) in [("a.z64", &z), ("a.v64", &v), ("a.n64", &n)] {
        let rom = check_rom_with(&file(name, bytes), known).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(rom.bytes(), &z[..], "{name}");
    }
}

#[test]
fn damaged_copy_is_called_damaged() {
    // The right game and region, but not byte for byte the known good dump.
    let e = check_rom(&file("damaged.z64", &image(b"Clayfighter SC", b"NC2E"))).err().unwrap();
    assert_eq!(e, "This copy of the ROM is damaged or modified");
}

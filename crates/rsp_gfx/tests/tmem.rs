use rsp_gfx::tmem::{decode_tile, Tmem};
use rsp_gfx::{Image, RdpState, Tile};

const RGBA: u8 = 0;
const CI: u8 = 2;
const IA: u8 = 3;
const I: u8 = 4;
const B4: u8 = 0;
const B8: u8 = 1;
const B16: u8 = 2;
const B32: u8 = 3;

/// A tile of `w` x `h` texels at TMEM word 0 with a line of `line` words.
fn tile(format: u8, size: u8, w: u32, h: u32, line: u32) -> Tile {
    Tile { format, size, line, lrs: (w - 1) << 2, lrt: (h - 1) << 2, ..Tile::default() }
}

fn tmem_with(bytes: &[u8]) -> Tmem {
    let mut t = Tmem::default();
    t.0[..bytes.len()].copy_from_slice(bytes);
    t
}

#[test]
fn rgba16() {
    let t = tmem_with(&[0xF8, 0x01, 0x07, 0xC0]);
    let (w, h, px) = decode_tile(&t, &tile(RGBA, B16, 2, 1, 1), 0);
    assert_eq!((w, h), (2, 1));
    assert_eq!(&px[0..4], &[255, 0, 0, 255]);
    assert_eq!(&px[4..8], &[0, 255, 0, 0]);
}

#[test]
fn rgba32_is_split_across_the_two_tmem_halves() {
    // Red/green in the low half, blue/alpha at the same offset + 0x800.
    let mut t = tmem_with(&[1, 2, 5, 6]);
    t.0[0x800..0x804].copy_from_slice(&[3, 4, 7, 8]);
    let (_, _, px) = decode_tile(&t, &tile(RGBA, B32, 2, 1, 1), 0);
    assert_eq!(px, vec![1, 2, 3, 4, 5, 6, 7, 8]);
}

#[test]
fn load_tile_32bit_rows_use_half_width_lines() {
    // A 4x2 RGBA32 image: one 64-bit word per row per half, as the game's
    // own tiles describe it (line = width * 2 bytes / 8).
    let mut rdram = vec![0u8; 0x10000];
    for i in 0..8u8 {
        rdram[0x1000 + i as usize * 4..0x1004 + i as usize * 4].copy_from_slice(&[i, i + 10, i + 20, 255]);
    }
    let mut rdp = RdpState::default();
    rdp.tex_image = Image { addr: 0x1000, format: RGBA, size: B32, width: 4 };
    rdp.tiles[7] = Tile { format: RGBA, size: B32, line: 1, ..Tile::default() };
    rdp.load_tile(&rdram, 7, 0, 0, 3 << 2, 1 << 2);
    let (_, _, px) = decode_tile(&rdp.tmem, &tile(RGBA, B32, 4, 2, 1), 0);
    let want: Vec<u8> = (0..8u8).flat_map(|i| [i, i + 10, i + 20, 255]).collect();
    assert_eq!(px, want);
}

#[test]
fn ia4_ia8_ia16() {
    let t = tmem_with(&[0xF1]); // I=7 A=1, I=0 A=1
    let (_, _, px) = decode_tile(&t, &tile(IA, B4, 2, 1, 1), 0);
    assert_eq!(&px[0..4], &[255, 255, 255, 255]);
    assert_eq!(&px[4..8], &[0, 0, 0, 255]);
    let t = tmem_with(&[0xF8]);
    let (_, _, px) = decode_tile(&t, &tile(IA, B8, 1, 1, 1), 0);
    assert_eq!(&px[0..4], &[255, 255, 255, 136]);
    let t = tmem_with(&[0x40, 0x80]);
    let (_, _, px) = decode_tile(&t, &tile(IA, B16, 1, 1, 1), 0);
    assert_eq!(&px[0..4], &[0x40, 0x40, 0x40, 0x80]);
}

#[test]
fn i4_i8() {
    let t = tmem_with(&[0x8F]);
    let (_, _, px) = decode_tile(&t, &tile(I, B4, 2, 1, 1), 0);
    assert_eq!(&px[0..4], &[136, 136, 136, 136]);
    assert_eq!(&px[4..8], &[255, 255, 255, 255]);
    let t = tmem_with(&[0x7F]);
    let (_, _, px) = decode_tile(&t, &tile(I, B8, 1, 1, 1), 0);
    assert_eq!(&px[0..4], &[0x7F; 4]);
}

/// TLUT entries live in the upper half of TMEM, one per 8 bytes.
fn with_tlut(mut t: Tmem, entries: &[u16]) -> Tmem {
    for (i, e) in entries.iter().enumerate() {
        let a = 0x800 + i * 8;
        t.0[a..a + 2].copy_from_slice(&e.to_be_bytes());
    }
    t
}

#[test]
fn ci4_and_ci8_through_rgba16_tlut() {
    let t = with_tlut(tmem_with(&[0x10]), &[0x0001, 0x07C1]);
    let (_, _, px) = decode_tile(&t, &tile(CI, B4, 2, 1, 1), 2);
    assert_eq!(&px[0..4], &[0, 255, 0, 255], "index 1");
    assert_eq!(&px[4..8], &[0, 0, 0, 255], "index 0");
    let t = with_tlut(tmem_with(&[0x01]), &[0x0001, 0xF801]);
    let (_, _, px) = decode_tile(&t, &tile(CI, B8, 1, 1, 1), 2);
    assert_eq!(&px[0..4], &[255, 0, 0, 255]);
}

#[test]
fn ci4_uses_the_tile_palette() {
    let mut entries = vec![0u16; 32];
    entries[16 + 3] = 0x003F; // palette 1, index 3: blue
    let t = with_tlut(tmem_with(&[0x30]), &entries);
    let mut tl = tile(CI, B4, 1, 1, 1);
    tl.palette = 1;
    let (_, _, px) = decode_tile(&t, &tl, 2);
    assert_eq!(&px[0..4], &[0, 0, 255, 255]);
}

#[test]
fn ci_through_ia16_tlut() {
    let t = with_tlut(tmem_with(&[0x00]), &[0x50A0]);
    let (_, _, px) = decode_tile(&t, &tile(CI, B8, 1, 1, 1), 3);
    assert_eq!(&px[0..4], &[0x50, 0x50, 0x50, 0xA0]);
}

/// RDRAM with a 16-bit texture of `w` x `h` at 0x1000, texel value = index.
fn rdp_with_texture(w: u32, h: u32) -> (RdpState, Vec<u8>) {
    let mut rdram = vec![0u8; 0x10000];
    for i in 0..(w * h) as usize {
        rdram[0x1000 + i * 2..0x1002 + i * 2].copy_from_slice(&(i as u16 + 1).to_be_bytes());
    }
    let mut rdp = RdpState::default();
    rdp.tex_image = Image { addr: 0x1000, format: RGBA, size: B16, width: w };
    (rdp, rdram)
}

fn tmem16(rdp: &RdpState, word: usize, k: usize) -> u16 {
    let a = word * 8 + k * 2;
    u16::from_be_bytes([rdp.tmem.0[a], rdp.tmem.0[a + 1]])
}

#[test]
fn load_block_odd_rows_swapped() {
    let (mut rdp, rdram) = rdp_with_texture(4, 2);
    rdp.tiles[7] = Tile { format: RGBA, size: B16, ..Tile::default() };
    // 8 texels, one 64-bit word per row: dxt = 1 << 11.
    rdp.load_block(&rdram, 7, 0, 0, 7, 1 << 11);
    assert_eq!([tmem16(&rdp, 0, 0), tmem16(&rdp, 0, 1), tmem16(&rdp, 0, 2), tmem16(&rdp, 0, 3)], [1, 2, 3, 4]);
    // Row 1's two 32-bit halves are swapped in TMEM ...
    assert_eq!([tmem16(&rdp, 1, 0), tmem16(&rdp, 1, 1), tmem16(&rdp, 1, 2), tmem16(&rdp, 1, 3)], [7, 8, 5, 6]);
    // ... and come back in order when the tile is read.
    let (_, _, px) = decode_tile(&rdp.tmem, &tile(RGBA, B16, 4, 2, 1), 0);
    let expect: Vec<u8> = [5u16, 6, 7, 8].iter().flat_map(|&v| expand16(v)).collect();
    assert_eq!(&px[16..32], &expect[..]);
}

/// The reference RGBA5551 expansion.
fn expand16(v: u16) -> [u8; 4] {
    let x = |c: u16| ((c << 3) | (c >> 2)) as u8;
    [x((v >> 11) & 31), x((v >> 6) & 31), x((v >> 1) & 31), if v & 1 != 0 { 255 } else { 0 }]
}

#[test]
fn load_tile_respects_line_stride() {
    let (mut rdp, rdram) = rdp_with_texture(4, 2);
    rdp.tiles[7] = Tile { format: RGBA, size: B16, line: 2, ..Tile::default() };
    rdp.load_tile(&rdram, 7, 0, 0, 3 << 2, 1 << 2);
    assert_eq!(tmem16(&rdp, 0, 0), 1);
    // Row 1 starts two words in, and is an odd row: halves swapped.
    assert_eq!(tmem16(&rdp, 2, 2), 5);
    assert_eq!(tmem16(&rdp, 2, 0), 7);
}

#[test]
fn load_tlut_stores_entries_every_8_bytes() {
    let (mut rdp, rdram) = rdp_with_texture(4, 1);
    rdp.tiles[7] = Tile { tmem: 256, ..Tile::default() };
    rdp.load_tlut(&rdram, 7, 0, 3);
    assert_eq!(u16::from_be_bytes([rdp.tmem.0[0x800], rdp.tmem.0[0x801]]), 1);
    assert_eq!(u16::from_be_bytes([rdp.tmem.0[0x810], rdp.tmem.0[0x811]]), 3);
}

#[test]
fn same_texels_same_key_and_tile_texture_is_decoded() {
    let (mut rdp, rdram) = rdp_with_texture(4, 1);
    rdp.tiles[0] = Tile { format: RGBA, size: B16, line: 1, lrs: 3 << 2, ..Tile::default() };
    rdp.load_block(&rdram, 0, 0, 0, 3, 1 << 11);
    let a = rdp.texture(0).expect("a texture");
    let b = rdp.texture(0).expect("a texture");
    assert_eq!((a.width, a.height), (4, 1));
    assert_eq!(a.key, b.key);
    // A new load of different texels gives a different texture.
    let mut other = rdram.clone();
    other[0x1000] ^= 0xFF;
    rdp.load_block(&other, 0, 0, 0, 3, 1 << 11);
    assert_ne!(rdp.texture(0).unwrap().key, a.key);
    // Loading the same texels again gives the same key.
    rdp.load_block(&rdram, 0, 0, 0, 3, 1 << 11);
    assert_eq!(rdp.texture(0).unwrap().key, a.key);
}

#[test]
fn tile_offset_and_shift_reach_the_texture() {
    let (mut rdp, rdram) = rdp_with_texture(4, 1);
    rdp.tiles[0] = Tile { format: RGBA, size: B16, line: 1, uls: 8, lrs: 20, shift_s: 1, shift_t: 15, ..Tile::default() };
    rdp.load_block(&rdram, 0, 0, 0, 3, 1 << 11);
    let t = rdp.texture(0).unwrap();
    assert_eq!((t.s_offset, t.s_scale, t.t_scale), (2.0, 0.5, 2.0));
}

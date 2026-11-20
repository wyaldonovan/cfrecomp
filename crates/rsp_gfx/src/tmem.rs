//! TMEM: the RDP's 4 KB texture memory, its loads, and texel decoding.
//!
//! Odd texture rows are stored with their 32-bit halves swapped (64-bit
//! halves for 32-bit texels), as the RDP stores them; decoding swaps them
//! back. TLUT entries live in the upper half of TMEM, one per 8 bytes.

use crate::{RdpState, Tile, TextureRef};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Tmem(pub Vec<u8>);

impl Default for Tmem {
    fn default() -> Self {
        Tmem(vec![0; 4096])
    }
}

/// Decoded textures since the last load, by tile descriptor and TLUT mode.
#[derive(Debug, Clone, Default)]
pub struct TexCache {
    generation: u64,
    entries: Vec<(TileKey, TextureRef)>,
}

type TileKey = (u8, u8, u32, u32, u8, u8, u8, u32, u32, u32, u32, u32);

fn tile_key(t: &Tile, tlut: u32) -> TileKey {
    (t.format, t.size, t.line, t.tmem, t.palette, t.mask_s, t.mask_t, t.uls, t.ult, t.lrs, t.lrt, tlut)
}

fn odd_swap(size: u8) -> usize {
    if size == 3 {
        8
    } else {
        4
    }
}

/// Bytes `n` texels of `size` take.
fn texel_bytes(n: u32, size: u8) -> u32 {
    match size {
        0 => n.div_ceil(2),
        s => n << (s - 1),
    }
}

fn expand5(v: u16) -> u8 {
    let v = (v & 31) as u8;
    (v << 3) | (v >> 2)
}

fn rgba5551(v: u16) -> [u8; 4] {
    [expand5(v >> 11), expand5(v >> 6), expand5(v >> 1), if v & 1 != 0 { 255 } else { 0 }]
}

fn fnv64(data: &[u8], w: u32, h: u32) -> u64 {
    let mut x: u64 = 0xCBF2_9CE4_8422_2325;
    for &b in data.iter().chain(w.to_le_bytes().iter()).chain(h.to_le_bytes().iter()) {
        x ^= b as u64;
        x = x.wrapping_mul(0x0000_0100_0000_01B3);
    }
    x
}

fn shift_scale(shift: u8) -> f32 {
    match shift {
        0 => 1.0,
        1..=10 => 1.0 / (1u32 << shift) as f32,
        _ => (1u32 << (16 - shift)) as f32,
    }
}

/// Decodes the texels a tile describes to RGBA8. `tlut_mode` is the other
/// mode's TLUT field: 0 none, 2 RGBA16, 3 IA16.
pub fn decode_tile(tmem: &Tmem, tile: &Tile, tlut_mode: u32) -> (u32, u32, Vec<u8>) {
    let mut w = ((tile.lrs.saturating_sub(tile.uls)) >> 2) + 1;
    let mut h = ((tile.lrt.saturating_sub(tile.ult)) >> 2) + 1;
    if tile.mask_s != 0 {
        w = w.min(1 << tile.mask_s);
    }
    if tile.mask_t != 0 {
        h = h.min(1 << tile.mask_t);
    }
    let (w, h) = (w.min(1024), h.min(1024));
    let m = &tmem.0;
    let at = |a: usize| m[a & 0xFFF];
    let tlut = |idx: usize| -> [u8; 4] {
        let a = 0x800 + idx * 8;
        let e = u16::from_be_bytes([at(a), at(a + 1)]);
        if tlut_mode == 3 {
            let (i, al) = ((e >> 8) as u8, e as u8);
            [i, i, i, al]
        } else {
            rgba5551(e)
        }
    };
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let row = tile.tmem as usize * 8 + (y * tile.line) as usize * 8;
        let swap = if y & 1 == 1 { odd_swap(tile.size) } else { 0 };
        for x in 0..w as usize {
            let px: [u8; 4] = match (tile.format, tile.size) {
                (_, 0) => {
                    let b = at((row + x / 2) ^ swap);
                    let n = if x & 1 == 0 { b >> 4 } else { b & 0xF };
                    match tile.format {
                        2 if tlut_mode != 0 => tlut(tile.palette as usize * 16 + n as usize),
                        3 => {
                            let i = n >> 1;
                            let i = (i << 5) | (i << 2) | (i >> 1);
                            [i, i, i, if n & 1 != 0 { 255 } else { 0 }]
                        }
                        _ => {
                            let i = (n << 4) | n;
                            [i, i, i, i]
                        }
                    }
                }
                (_, 1) => {
                    let b = at((row + x) ^ swap);
                    match tile.format {
                        2 if tlut_mode != 0 => tlut(b as usize),
                        3 => {
                            let (i, a) = (b >> 4, b & 0xF);
                            [(i << 4) | i, (i << 4) | i, (i << 4) | i, (a << 4) | a]
                        }
                        _ => [b, b, b, b],
                    }
                }
                (_, 2) => {
                    let a = (row + x * 2) ^ swap;
                    let v = u16::from_be_bytes([at(a), at(a + 1)]);
                    match tile.format {
                        3 => [(v >> 8) as u8, (v >> 8) as u8, (v >> 8) as u8, v as u8],
                        2 if tlut_mode != 0 => tlut((v >> 8) as usize),
                        1 => [255, 0, 255, 255],
                        _ => rgba5551(v),
                    }
                }
                _ => {
                    let a = (row + x * 4) ^ swap;
                    [at(a), at(a + 1), at(a + 2), at(a + 3)]
                }
            };
            out.extend_from_slice(&px);
        }
    }
    (w, h, out)
}

impl RdpState {
    fn touch_tmem(&mut self) {
        self.tex_cache.generation += 1;
        self.tex_cache.entries.clear();
    }

    /// LOAD_TLUT: `count` 16-bit entries from the texture image, starting at
    /// entry `start`, to the tile's TMEM address, one entry per 8 bytes.
    pub fn load_tlut(&mut self, rdram: &[u8], tile: usize, start: u32, count: u32) {
        let src = self.tex_image.addr as usize + start as usize * 2;
        let dst = self.tiles[tile & 7].tmem as usize * 8;
        for i in 0..count.min(256) as usize {
            let s = (src + i * 2) & 0x7F_FFFF;
            let (hi, lo) = (rdram.get(s).copied().unwrap_or(0), rdram.get(s + 1).copied().unwrap_or(0));
            for k in 0..4 {
                let a = (dst + i * 8 + k * 2) & 0xFFF;
                self.tmem.0[a] = hi;
                self.tmem.0[(a + 1) & 0xFFF] = lo;
            }
        }
        self.touch_tmem();
    }

    /// LOAD_BLOCK: `lrs - uls + 1` texels in a row, with odd lines (as
    /// counted by `dxt`, 1.11 fixed words per line) stored swapped.
    pub fn load_block(&mut self, rdram: &[u8], tile: usize, uls: u32, ult: u32, lrs: u32, dxt: u32) {
        let img = self.tex_image;
        let texels = lrs.saturating_sub(uls) + 1;
        let bytes = texel_bytes(texels, img.size) as usize;
        let src = img.addr as usize + texel_bytes(ult * img.width + uls, img.size) as usize;
        let dst = self.tiles[tile & 7].tmem as usize * 8;
        let swap = odd_swap(img.size);
        for i in 0..bytes.div_ceil(8) {
            let line = (i as u32).wrapping_mul(dxt) >> 11;
            let x = if line & 1 == 1 { swap } else { 0 };
            for k in 0..8 {
                let b = rdram.get((src + i * 8 + k) & 0x7F_FFFF).copied().unwrap_or(0);
                self.tmem.0[((dst + i * 8 + k) ^ x) & 0xFFF] = b;
            }
        }
        self.touch_tmem();
    }

    /// LOAD_TILE: a rectangle (10.2 coordinates) of the texture image, one
    /// row per tile line, odd rows swapped.
    pub fn load_tile(&mut self, rdram: &[u8], tile: usize, uls: u32, ult: u32, lrs: u32, lrt: u32) {
        let img = self.tex_image;
        let t = self.tiles[tile & 7];
        let (x0, y0) = (uls >> 2, ult >> 2);
        let width = (lrs >> 2).saturating_sub(x0) + 1;
        let height = (lrt >> 2).saturating_sub(y0) + 1;
        let row_bytes = texel_bytes(width, img.size) as usize;
        let swap = odd_swap(img.size);
        for y in 0..height as usize {
            let src = img.addr as usize + texel_bytes((y0 + y as u32) * img.width + x0, img.size) as usize;
            let dst = t.tmem as usize * 8 + y * t.line as usize * 8;
            let x = if y & 1 == 1 { swap } else { 0 };
            for k in 0..row_bytes {
                let b = rdram.get((src + k) & 0x7F_FFFF).copied().unwrap_or(0);
                self.tmem.0[((dst + k) ^ x) & 0xFFF] = b;
            }
        }
        self.touch_tmem();
    }

    /// The texture a tile describes, decoded (cached until the next load).
    pub fn texture(&mut self, tile: u8) -> Option<TextureRef> {
        let t = self.tiles[(tile & 7) as usize];
        let tlut = (self.other_h >> 14) & 3;
        let key = tile_key(&t, tlut);
        if let Some((_, r)) = self.tex_cache.entries.iter().find(|(k, _)| *k == key) {
            return Some(r.clone());
        }
        let (w, h, rgba) = decode_tile(&self.tmem, &t, tlut);
        let r = TextureRef {
            key: fnv64(&rgba, w, h),
            width: w,
            height: h,
            rgba: Arc::new(rgba),
            clamp_s: t.clamp_s,
            clamp_t: t.clamp_t,
            mirror_s: t.mirror_s,
            mirror_t: t.mirror_t,
            s_offset: t.uls as f32 / 4.0,
            t_offset: t.ult as f32 / 4.0,
            s_scale: shift_scale(t.shift_s),
            t_scale: shift_scale(t.shift_t),
        };
        if self.tex_cache.entries.len() >= 16 {
            self.tex_cache.entries.remove(0);
        }
        self.tex_cache.entries.push((key, r.clone()));
        Some(r)
    }
}

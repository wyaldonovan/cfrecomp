//! The RDP color combiner and other modes, as shader parameters.

use bytemuck::{Pod, Zeroable};
use rsp_gfx::RenderState;

#[allow(dead_code)]
pub const CYCLE_1: u32 = 0;
pub const CYCLE_2: u32 = 1;
pub const CYCLE_COPY: u32 = 2;
pub const CYCLE_FILL: u32 = 3;

/// Per-draw shader parameters (a uniform block).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Params {
    /// Color a, b, c, d selectors for cycle 1 and 2; alpha likewise.
    pub csel0: [u32; 4],
    pub asel0: [u32; 4],
    pub csel1: [u32; 4],
    pub asel1: [u32; 4],
    pub prim: [f32; 4],
    pub env: [f32; 4],
    pub fill: [f32; 4],
    pub blend: [f32; 4],
    /// x: cycle type; y: alpha test (0 none, 1 blend-alpha threshold,
    /// 2 coverage (alpha >= 0.5)); z: textured; w: solid fill.
    pub mode: [u32; 4],
    /// x: primitive LOD fraction.
    pub misc: [f32; 4],
}

pub fn rgba8(c: u32) -> [f32; 4] {
    let b = c.to_be_bytes();
    [b[0] as f32 / 255.0, b[1] as f32 / 255.0, b[2] as f32 / 255.0, b[3] as f32 / 255.0]
}

fn expand5(v: u32) -> f32 {
    let v = v & 31;
    ((v << 3) | (v >> 2)) as f32 / 255.0
}

pub fn rgba5551(v: u16) -> [f32; 4] {
    let v = v as u32;
    [expand5(v >> 11), expand5(v >> 6), expand5(v >> 1), (v & 1) as f32]
}

/// The fill color as the color image's pixel size stores it.
pub fn fill_color(c: u32, pixel_size: u8) -> [f32; 4] {
    if pixel_size == 3 {
        rgba8(c)
    } else {
        rgba5551((c >> 16) as u16)
    }
}

/// Splits the 64-bit combine word into its sixteen selectors.
pub fn selectors(c: u64) -> ([u32; 4], [u32; 4], [u32; 4], [u32; 4]) {
    let f = |shift: u32, bits: u32| ((c >> shift) & ((1 << bits) - 1)) as u32;
    (
        [f(52, 4), f(28, 4), f(47, 5), f(15, 3)],
        [f(44, 3), f(12, 3), f(41, 3), f(9, 3)],
        [f(37, 4), f(24, 4), f(32, 5), f(6, 3)],
        [f(21, 3), f(3, 3), f(18, 3), f(0, 3)],
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mode {
    pub cycle: u32,
    pub alpha_test: u32,
    pub blend: bool,
    pub z_test: bool,
    pub z_write: bool,
    pub z_prim: bool,
    pub linear: bool,
}

pub fn mode(s: &RenderState) -> Mode {
    let cycle = (s.other_h >> 20) & 3;
    let l = s.other_l;
    let alpha_test = if l & 3 == 1 {
        1
    } else if l & 3 != 0 || (l & (1 << 13) != 0 && cycle < CYCLE_COPY) {
        2
    } else {
        0
    };
    // Blender: the cycle that writes the pixel (cycle 2 in 2-cycle mode).
    let (p, a, m, b) = if cycle == CYCLE_2 {
        ((l >> 28) & 3, (l >> 24) & 3, (l >> 20) & 3, (l >> 16) & 3)
    } else {
        ((l >> 30) & 3, (l >> 26) & 3, (l >> 22) & 3, (l >> 18) & 3)
    };
    let force_bl = l & (1 << 14) != 0;
    let blend = cycle < CYCLE_COPY && force_bl && p == 0 && a == 0 && m == 1 && b == 0;
    let zbuf = s.geometry & 1 != 0 || cycle >= CYCLE_COPY;
    Mode {
        cycle,
        alpha_test,
        blend,
        z_test: zbuf && cycle < CYCLE_COPY && l & (1 << 4) != 0,
        z_write: zbuf && cycle < CYCLE_COPY && l & (1 << 5) != 0,
        z_prim: l & (1 << 2) != 0,
        linear: cycle < CYCLE_COPY && (s.other_h >> 12) & 3 != 0,
    }
}

pub fn params(s: &RenderState, m: &Mode, textured: bool, solid: Option<[f32; 4]>) -> Params {
    let (c0, a0, c1, a1) = selectors(s.combine);
    Params {
        csel0: c0,
        asel0: a0,
        csel1: c1,
        asel1: a1,
        prim: rgba8(s.prim),
        env: rgba8(s.env),
        fill: solid.unwrap_or([0.0; 4]),
        blend: rgba8(s.blend),
        mode: [m.cycle, m.alpha_test, textured as u32, solid.is_some() as u32],
        misc: [0.0; 4],
    }
}

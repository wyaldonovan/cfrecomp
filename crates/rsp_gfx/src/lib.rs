//! Replaces the RSP graphics microcode (F3DEX 1.21 family) at command level:
//! a display list in RDRAM becomes draw batches for the renderer.
//!
//! RSP-side state (segments, matrices, vertices, lights) resets with every
//! task, because the microcode reloads its DMEM each time. RDP-side state
//! (modes, colors, tiles, images) persists, as it does in the RDP.

mod f3dex;
mod rdp;
pub mod tmem;

use n64types::{OsTask, Ucode};
use std::collections::HashSet;
use std::sync::Arc;

/// A vertex in screen space at native resolution (the viewport's
/// coordinates); the renderer scales it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Clip-space w, for perspective-correct texturing.
    pub w: f32,
    /// Texture coordinates in texels.
    pub s: f32,
    pub t: f32,
    pub rgba: [u8; 4],
}

#[derive(Debug, Clone)]
pub struct TextureRef {
    /// Hash of the decoded texels and their size: stable across runs.
    pub key: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    pub clamp_s: bool,
    pub clamp_t: bool,
    pub mirror_s: bool,
    pub mirror_t: bool,
    /// Texel coordinates are `s * s_scale - s_offset` (tile shift and origin).
    pub s_offset: f32,
    pub t_offset: f32,
    pub s_scale: f32,
    pub t_scale: f32,
}

impl PartialEq for TextureRef {
    fn eq(&self, o: &Self) -> bool {
        self.key == o.key
            && (self.clamp_s, self.clamp_t, self.mirror_s, self.mirror_t)
                == (o.clamp_s, o.clamp_t, o.mirror_s, o.mirror_t)
            && (self.s_offset, self.t_offset, self.s_scale, self.t_scale)
                == (o.s_offset, o.t_offset, o.s_scale, o.t_scale)
    }
}

/// Everything about how a primitive is shaded and blended.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderState {
    pub combine: u64,
    pub other_h: u32,
    pub other_l: u32,
    pub geometry: u32,
    pub prim: u32,
    pub env: u32,
    pub fog: u32,
    pub blend: u32,
    pub fill: u32,
    pub tex: Option<TextureRef>,
    /// ulx, uly, lrx, lry in pixels.
    pub scissor: [u32; 4],
    /// The depth buffer: a fill into this address clears depth.
    pub z_image: u32,
    /// Triangles drawn through a perspective projection: world geometry,
    /// which a wider picture can show more of. False for orthographic
    /// triangles and rectangles (screen-space 2D). Display only: nothing in
    /// the game reads it.
    pub persp: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DrawCmd {
    Tris { verts: Vec<Vertex>, state: RenderState },
    TexRect {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        s: f32,
        t: f32,
        dsdx: f32,
        dtdy: f32,
        flip: bool,
        state: RenderState,
    },
    /// Inclusive pixel bounds.
    FillRect { x0: u32, y0: u32, x1: u32, y1: u32, color: u32, state: RenderState },
    SetColorImage { addr: u32, width: u32, format: u8, size: u8 },
}

/// What one graphics task drew.
#[derive(Debug, Clone, Default)]
pub struct DrawList {
    /// The color image set when the list began.
    pub color_image: u32,
    pub width: u32,
    pub cmds: Vec<DrawCmd>,
    /// The list ended with gDPFullSync: the RDP raises its interrupt.
    pub full_sync: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Tile {
    pub format: u8,
    pub size: u8,
    /// Line length in 64-bit words.
    pub line: u32,
    /// TMEM address in 64-bit words.
    pub tmem: u32,
    pub palette: u8,
    pub clamp_t: bool,
    pub mirror_t: bool,
    pub mask_t: u8,
    pub shift_t: u8,
    pub clamp_s: bool,
    pub mirror_s: bool,
    pub mask_s: u8,
    pub shift_s: u8,
    /// Tile size in 10.2 fixed point.
    pub uls: u32,
    pub ult: u32,
    pub lrs: u32,
    pub lrt: u32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Image {
    pub addr: u32,
    pub format: u8,
    pub size: u8,
    pub width: u32,
}

/// RDP state: lasts across tasks.
#[derive(Debug, Clone)]
pub struct RdpState {
    pub other_h: u32,
    pub other_l: u32,
    pub combine: u64,
    pub fill: u32,
    pub fog: u32,
    pub blend: u32,
    pub prim: u32,
    pub env: u32,
    pub prim_depth: u32,
    pub scissor: [u32; 4],
    pub tiles: [Tile; 8],
    pub tex_image: Image,
    pub color_image: Image,
    pub z_image: u32,
    pub tmem: tmem::Tmem,
    pub tex_cache: tmem::TexCache,
}

impl Default for RdpState {
    fn default() -> Self {
        RdpState {
            other_h: 0,
            other_l: 0,
            combine: 0,
            fill: 0,
            fog: 0,
            blend: 0,
            prim: 0,
            env: 0,
            prim_depth: 0,
            scissor: [0, 0, 320, 240],
            tiles: [Tile::default(); 8],
            tex_image: Image::default(),
            color_image: Image::default(),
            z_image: 0,
            tmem: tmem::Tmem::default(),
            tex_cache: tmem::TexCache::default(),
        }
    }
}

/// Everything that lasts beyond one command.
#[derive(Debug, Clone, Default)]
pub struct GfxState {
    pub rdp: RdpState,
    logged: HashSet<u8>,
}

impl GfxState {
    fn log_once(&mut self, cmd: u8, what: &str) {
        if self.logged.insert(cmd) {
            eprintln!("rsp_gfx: command {cmd:02X} {what}");
        }
    }
}

/// Runs one graphics task's display list.
pub fn run_task(rdram: &mut [u8], task: &OsTask, _ucode: Ucode, state: &mut GfxState) -> DrawList {
    let mut rsp = f3dex::Rsp::new();
    let mut out = DrawList {
        color_image: state.rdp.color_image.addr,
        width: state.rdp.color_image.width,
        cmds: Vec::new(),
        full_sync: false,
    };
    rsp.run(rdram, task.data_ptr & 0x00FF_FFFF, state, &mut out);
    out
}

pub(crate) fn be32(m: &[u8], a: u32) -> u32 {
    let a = (a & 0x7F_FFFF) as usize;
    if a + 4 > m.len() {
        return 0;
    }
    u32::from_be_bytes(m[a..a + 4].try_into().unwrap())
}

pub(crate) fn be16(m: &[u8], a: u32) -> u16 {
    let a = (a & 0x7F_FFFF) as usize;
    if a + 2 > m.len() {
        return 0;
    }
    u16::from_be_bytes([m[a], m[a + 1]])
}

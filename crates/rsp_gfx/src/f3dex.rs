//! F3DEX 1.21 RSP commands: display list walking, matrices, vertices,
//! lighting, clipping and triangle setup.

use crate::{be16, be32, DrawCmd, DrawList, GfxState, RenderState, Vertex};

pub(crate) type Mat = [[f32; 4]; 4];

const IDENTITY: Mat = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

pub(crate) const G_CULL_FRONT: u32 = 0x0000_1000;
pub(crate) const G_CULL_BACK: u32 = 0x0000_2000;
pub(crate) const G_FOG: u32 = 0x0001_0000;
pub(crate) const G_LIGHTING: u32 = 0x0002_0000;

/// Most commands one task may run before we call it a runaway list.
const COMMAND_BUDGET: u32 = 2_000_000;
/// Most vertices one task may draw (32 MB of them); a game draws a few
/// thousand. Past it, triangles are dropped.
pub(crate) const MAX_VERTS: usize = 1 << 20;
/// Most draw commands one task may produce; past it, they are dropped.
pub(crate) const MAX_CMDS: usize = 1 << 17;
/// Most TMEM work one task may do: texels decoded plus bytes loaded. TMEM
/// holds 4 KB, so a game's frame needs a tiny part of this; a list that
/// asks for more (a 1024x1024 tile decoded or loaded over and over) has
/// the rest of its loads and decodes skipped.
pub(crate) const TMEM_WORK: u64 = 1 << 24;
/// The microcode's display list stack depth.
const DL_STACK: usize = 18;
const MV_STACK: usize = 10;
/// Clip plane: vertices must have w at least this to be in front.
const NEAR_W: f32 = 1e-5;
/// The guard band: clipping keeps corners within this many views of the
/// centre, so a triangle passing behind the camera keeps sane coordinates.
const GUARD: f32 = 8.0;

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ClipVert {
    pub pos: [f32; 4],
    pub s: f32,
    pub t: f32,
    pub rgba: [u8; 4],
    /// Set by G_MODIFYVTX XYSCREEN: screen position overrides the transform.
    pub screen: Option<(f32, f32)>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Viewport {
    sx: f32,
    sy: f32,
    sz: f32,
    tx: f32,
    ty: f32,
    tz: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct Light {
    col: [u8; 3],
    dir: [f32; 3],
}

pub(crate) struct Rsp {
    segments: [u32; 16],
    mv_stack: Vec<Mat>,
    mv: Mat,
    proj: Mat,
    mvp: Mat,
    pub verts: [ClipVert; 32],
    pub geometry: u32,
    viewport: Viewport,
    lights: [Light; 8],
    num_lights: usize,
    pub tex_scale: (f32, f32),
    pub tex_on: bool,
    pub tex_tile: u8,
    rdphalf1: u32,
    fog_mul: f32,
    fog_off: f32,
    /// Vertices drawn so far by this task.
    pub verts_drawn: usize,
    /// TMEM work left for this task (see [`TMEM_WORK`]).
    pub tmem_work: u64,
}

pub(crate) fn mat_mul(a: &Mat, b: &Mat) -> Mat {
    let mut r = [[0.0f32; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            r[i][j] = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    r
}

impl Rsp {
    pub fn new() -> Rsp {
        Rsp {
            segments: [0; 16],
            mv_stack: Vec::new(),
            mv: IDENTITY,
            proj: IDENTITY,
            mvp: IDENTITY,
            verts: [ClipVert::default(); 32],
            geometry: 0,
            viewport: Viewport { sx: 160.0, sy: 120.0, sz: 511.0, tx: 160.0, ty: 120.0, tz: 511.0 },
            lights: [Light::default(); 8],
            num_lights: 1,
            tex_scale: (1.0, 1.0),
            tex_on: false,
            tex_tile: 0,
            rdphalf1: 0,
            fog_mul: 0.0,
            fog_off: 0.0,
            verts_drawn: 0,
            tmem_work: TMEM_WORK,
        }
    }

    pub fn seg(&self, a: u32) -> u32 {
        (self.segments[((a >> 24) & 0xF) as usize].wrapping_add(a & 0x00FF_FFFF)) & 0x00FF_FFFF
    }

    fn load_matrix(rdram: &[u8], a: u32) -> Mat {
        let mut m = [[0.0f32; 4]; 4];
        for i in 0..4 {
            for j in 0..4 {
                let k = (i * 4 + j) as u32 * 2;
                let hi = be16(rdram, a + k) as i16 as i32;
                let lo = be16(rdram, a + 32 + k) as i32;
                m[i][j] = ((hi << 16) | lo) as f32 / 65536.0;
            }
        }
        m
    }

    /// Walks the display list starting at `start` (physical).
    pub fn run(&mut self, rdram: &mut [u8], start: u32, st: &mut GfxState, out: &mut DrawList) {
        let mut pc = start;
        let mut stack: Vec<u32> = Vec::new();
        let mut budget = COMMAND_BUDGET;
        loop {
            if budget == 0 {
                st.log_once(0xB8, "display list ran past its command budget: stopped");
                return;
            }
            budget -= 1;
            let w0 = be32(rdram, pc);
            let w1 = be32(rdram, pc + 4);
            pc += 8;
            let cmd = (w0 >> 24) as u8;
            match cmd {
                0x00 | 0xC0 => {}
                0x01 => self.cmd_mtx(rdram, w0, w1),
                0x03 => self.cmd_movemem(rdram, w0, w1, st),
                0x04 => self.cmd_vtx(rdram, w0, w1),
                0x06 => {
                    if (w0 >> 16) & 0xFF == 0 {
                        if stack.len() >= DL_STACK {
                            st.log_once(0x06, "display list stack overflow: call skipped");
                            continue;
                        }
                        stack.push(pc);
                    }
                    pc = self.seg(w1);
                }
                0xB0 => {
                    let v = self.verts[((w0 & 0xFFF) / 2) as usize % 32];
                    let p = v.pos;
                    let w = if p[3].abs() < NEAR_W { NEAR_W } else { p[3] };
                    let z = (self.viewport.tz + p[2] / w * self.viewport.sz) * 32.0;
                    if (z as i32) <= w1 as i32 {
                        pc = self.seg(self.rdphalf1);
                    }
                }
                0xB1 => {
                    self.tri(st, out, (w0 >> 16) & 0xFF, (w0 >> 8) & 0xFF, w0 & 0xFF);
                    self.tri(st, out, (w1 >> 16) & 0xFF, (w1 >> 8) & 0xFF, w1 & 0xFF);
                }
                0xB2 => self.cmd_modifyvtx(w0, w1, st),
                0xB3 => {}
                0xB4 => self.rdphalf1 = w1,
                0xB5 => {
                    let (a, b, c, d) = (w1 >> 24, (w1 >> 16) & 0xFF, (w1 >> 8) & 0xFF, w1 & 0xFF);
                    self.tri(st, out, a, b, c);
                    self.tri(st, out, a, c, d);
                }
                0xB6 => self.geometry &= !w1,
                0xB7 => self.geometry |= w1,
                0xB8 => match stack.pop() {
                    Some(r) => pc = r,
                    None => return,
                },
                0xB9 | 0xBA => {
                    let shift = (w0 >> 8) & 0xFF;
                    let len = w0 & 0xFF;
                    // The game supplies both; anything past bit 31 selects nothing.
                    let mask = ((((1u64 << len.min(32)) - 1) << shift.min(32)) & 0xFFFF_FFFF) as u32;
                    let r = if cmd == 0xB9 { &mut st.rdp.other_l } else { &mut st.rdp.other_h };
                    *r = (*r & !mask) | (w1 & mask);
                }
                0xBB => {
                    self.tex_on = w0 & 0xFF != 0;
                    self.tex_tile = ((w0 >> 8) & 7) as u8;
                    self.tex_scale = ((w1 >> 16) as f32 / 65536.0, (w1 & 0xFFFF) as f32 / 65536.0);
                }
                0xBC => self.cmd_moveword(w0, w1, st),
                0xBD => {
                    if let Some(m) = self.mv_stack.pop() {
                        self.mv = m;
                        self.mvp = mat_mul(&self.mv, &self.proj);
                    }
                }
                0xBE => {} // G_CULLDL: drawing everything is always correct
                0xBF => self.tri(st, out, (w1 >> 16) & 0xFF, (w1 >> 8) & 0xFF, w1 & 0xFF),
                0xE4 | 0xE5 => {
                    let h1 = be32(rdram, pc + 4);
                    let h2 = be32(rdram, pc + 12);
                    pc += 16;
                    self.texrect(st, out, w0, w1, h1, h2, cmd == 0xE5, rdram);
                }
                0xE6..=0xFF => self.rdp_cmd(rdram, st, out, cmd, w0, w1),
                _ => st.log_once(cmd, "is not handled: skipped"),
            }
        }
    }

    fn cmd_mtx(&mut self, rdram: &[u8], w0: u32, w1: u32) {
        let flags = (w0 >> 16) & 0xFF;
        let m = Self::load_matrix(rdram, self.seg(w1));
        if flags & 1 != 0 {
            self.proj = if flags & 2 != 0 { m } else { mat_mul(&m, &self.proj) };
        } else {
            if flags & 4 != 0 && self.mv_stack.len() < MV_STACK {
                self.mv_stack.push(self.mv);
            }
            self.mv = if flags & 2 != 0 { m } else { mat_mul(&m, &self.mv) };
        }
        self.mvp = mat_mul(&self.mv, &self.proj);
    }

    fn cmd_movemem(&mut self, rdram: &[u8], w0: u32, w1: u32, st: &mut GfxState) {
        let a = self.seg(w1);
        let s16 = |o: u32| be16(rdram, a + o) as i16 as f32;
        match (w0 >> 16) & 0xFF {
            0x80 => {
                self.viewport = Viewport {
                    sx: s16(0) / 4.0,
                    sy: s16(2) / 4.0,
                    sz: s16(4),
                    tx: s16(8) / 4.0,
                    ty: s16(10) / 4.0,
                    tz: s16(12),
                };
            }
            i @ 0x86..=0x94 if i % 2 == 0 => {
                let n = ((i - 0x86) / 2) as usize;
                let b = |o: u32| rdram[((a + o) & 0x7F_FFFF) as usize];
                let d = [b(8) as i8 as f32, b(9) as i8 as f32, b(10) as i8 as f32];
                let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
                self.lights[n] = Light { col: [b(0), b(1), b(2)], dir: [d[0] / len, d[1] / len, d[2] / len] };
            }
            0x82 | 0x84 => {} // look-at, for texture generation
            _ => st.log_once(0x03, "with a movemem index we do not handle: skipped"),
        }
    }

    fn cmd_vtx(&mut self, rdram: &[u8], w0: u32, w1: u32) {
        let v0 = ((w0 >> 16) & 0xFF) / 2;
        let n = (w0 >> 10) & 0x3F;
        let a = self.seg(w1);
        for i in 0..n {
            let idx = (v0 + i) as usize;
            if idx >= 32 {
                break;
            }
            let p = a + i * 16;
            let s16 = |o: u32| be16(rdram, p + o) as i16 as f32;
            let b = |o: u32| rdram[((p + o) & 0x7F_FFFF) as usize];
            let (x, y, z) = (s16(0), s16(2), s16(4));
            let m = &self.mvp;
            let pos = [
                x * m[0][0] + y * m[1][0] + z * m[2][0] + m[3][0],
                x * m[0][1] + y * m[1][1] + z * m[2][1] + m[3][1],
                x * m[0][2] + y * m[1][2] + z * m[2][2] + m[3][2],
                x * m[0][3] + y * m[1][3] + z * m[2][3] + m[3][3],
            ];
            let mut rgba = [b(12), b(13), b(14), b(15)];
            if self.geometry & G_LIGHTING != 0 {
                rgba = self.light([b(12) as i8 as f32, b(13) as i8 as f32, b(14) as i8 as f32], b(15));
            }
            if self.geometry & G_FOG != 0 {
                let w = if pos[3].abs() < NEAR_W { NEAR_W } else { pos[3] };
                let f = (pos[2] / w) * self.fog_mul + self.fog_off;
                rgba[3] = f.clamp(0.0, 255.0) as u8;
            }
            self.verts[idx] = ClipVert {
                pos,
                s: s16(8) / 32.0 * self.tex_scale.0,
                t: s16(10) / 32.0 * self.tex_scale.1,
                rgba,
                screen: None,
            };
        }
    }

    fn light(&self, n: [f32; 3], alpha: u8) -> [u8; 4] {
        let m = &self.mv;
        let mut t = [
            n[0] * m[0][0] + n[1] * m[1][0] + n[2] * m[2][0],
            n[0] * m[0][1] + n[1] * m[1][1] + n[2] * m[2][1],
            n[0] * m[0][2] + n[1] * m[1][2] + n[2] * m[2][2],
        ];
        let len = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt().max(1e-6);
        t = [t[0] / len, t[1] / len, t[2] / len];
        let amb = self.lights[self.num_lights.min(7)].col;
        let mut c = [amb[0] as f32, amb[1] as f32, amb[2] as f32];
        for l in &self.lights[..self.num_lights.min(7)] {
            let d = (t[0] * l.dir[0] + t[1] * l.dir[1] + t[2] * l.dir[2]).max(0.0);
            for k in 0..3 {
                c[k] += d * l.col[k] as f32;
            }
        }
        [c[0].min(255.0) as u8, c[1].min(255.0) as u8, c[2].min(255.0) as u8, alpha]
    }

    fn cmd_modifyvtx(&mut self, w0: u32, w1: u32, st: &mut GfxState) {
        let v = &mut self.verts[((w0 & 0xFFFF) / 2) as usize % 32];
        match (w0 >> 16) & 0xFF {
            0x10 => v.rgba = w1.to_be_bytes(),
            0x14 => {
                v.s = (w1 >> 16) as i16 as f32 / 32.0;
                v.t = w1 as i16 as f32 / 32.0;
            }
            0x18 => v.screen = Some(((w1 >> 16) as i16 as f32 / 4.0, w1 as i16 as f32 / 4.0)),
            _ => st.log_once(0xB2, "modifies a vertex field we do not handle: skipped"),
        }
    }

    fn cmd_moveword(&mut self, w0: u32, w1: u32, st: &mut GfxState) {
        let offset = (w0 >> 8) & 0xFFFF;
        match w0 & 0xFF {
            0x02 => self.num_lights = (((w1 & 0x7FFF_FFFF) / 32) as usize).saturating_sub(1).min(7),
            0x06 => self.segments[((offset / 4) & 0xF) as usize] = w1 & 0x00FF_FFFF,
            0x08 => {
                self.fog_mul = (w1 >> 16) as i16 as f32;
                self.fog_off = w1 as i16 as f32;
            }
            0x0A => {
                let n = (offset / 0x20) as usize;
                if n < 8 && offset & 7 == 0 {
                    let c = w1.to_be_bytes();
                    self.lights[n].col = [c[0], c[1], c[2]];
                }
            }
            0x04 | 0x0E => {}
            _ => st.log_once(0xBC, "moves a word we do not handle: skipped"),
        }
    }

    fn project(&self, v: &ClipVert) -> Vertex {
        let p = v.pos;
        let w = if p[3].abs() < NEAR_W { NEAR_W } else { p[3] };
        let (x, y) = match v.screen {
            Some(s) => s,
            None => (self.viewport.tx + p[0] / w * self.viewport.sx, self.viewport.ty - p[1] / w * self.viewport.sy),
        };
        let z = ((self.viewport.tz + p[2] / w * self.viewport.sz) / 1023.0).clamp(0.0, 1.0);
        Vertex { x, y, z, w, s: v.s, t: v.t, rgba: v.rgba }
    }

    /// How far inside each clip plane a vertex is: the eye guard (w >=
    /// NEAR_W), then a guard band of GUARD views on each side, as the RSP
    /// clips at its sides. (The game's NoN microcode does not clip at the
    /// near plane.) Corners stay near the screen, where the GPU draws them
    /// exactly.
    fn planes(v: &ClipVert) -> [f32; 5] {
        let [x, y, _, w] = v.pos;
        [w - NEAR_W, GUARD * w - x, GUARD * w + x, GUARD * w - y, GUARD * w + y]
    }

    fn inside(v: &ClipVert) -> bool {
        Self::planes(v).iter().all(|d| *d >= 0.0)
    }

    /// Clips a polygon against every plane in turn.
    fn clip(poly: &[ClipVert]) -> Vec<ClipVert> {
        let mut poly = poly.to_vec();
        for k in 0..5 {
            poly = Self::clip_plane(&poly, k);
            if poly.len() < 3 {
                break;
            }
        }
        poly
    }

    fn clip_plane(poly: &[ClipVert], k: usize) -> Vec<ClipVert> {
        let mut out = Vec::with_capacity(poly.len() + 1);
        for i in 0..poly.len() {
            let a = &poly[i];
            let b = &poly[(i + 1) % poly.len()];
            let (da, db) = (Self::planes(a)[k], Self::planes(b)[k]);
            if da >= 0.0 {
                out.push(*a);
            }
            if (da >= 0.0) != (db >= 0.0) {
                let t = da / (da - db);
                let lerp = |x: f32, y: f32| x + (y - x) * t;
                let mut c = ClipVert::default();
                for k in 0..4 {
                    c.pos[k] = lerp(a.pos[k], b.pos[k]);
                }
                c.s = lerp(a.s, b.s);
                c.t = lerp(a.t, b.t);
                for k in 0..4 {
                    c.rgba[k] = lerp(a.rgba[k] as f32, b.rgba[k] as f32).round() as u8;
                }
                out.push(c);
            }
        }
        out
    }

    fn tri(&mut self, st: &mut GfxState, out: &mut DrawList, a: u32, b: u32, c: u32) {
        if self.verts_drawn >= MAX_VERTS {
            st.log_once(0xBF, "drew more vertices than one task may: the rest are dropped");
            return;
        }
        let v = |i: u32| self.verts[(i / 2) as usize % 32];
        let tri = [v(a), v(b), v(c)];
        let in_front = tri.iter().all(Self::inside);
        let poly = if in_front { tri.to_vec() } else { Self::clip(&tri) };
        if poly.len() < 3 {
            return;
        }
        let pv: Vec<Vertex> = poly.iter().map(|v| self.project(v)).collect();
        // Facing from the clipped polygon on screen (every corner is in
        // front of the eye now), so a back face reaching behind the camera
        // is still culled. Screen y points down: a counter-clockwise (front)
        // face has a negative signed area.
        if self.geometry & (G_CULL_FRONT | G_CULL_BACK) != 0 {
            let area: f32 = (0..pv.len()).map(|i| {
                let (a, b) = (&pv[i], &pv[(i + 1) % pv.len()]);
                a.x * b.y - b.x * a.y
            }).sum();
            if (self.geometry & G_CULL_BACK != 0 && area >= 0.0) || (self.geometry & G_CULL_FRONT != 0 && area <= 0.0) {
                return;
            }
        }
        let tile = self.tex_on.then_some(self.tex_tile);
        let mut state = self.render_state(st, tile);
        state.persp = self.proj[2][3].abs() > 1e-6 && v_screen_free(&tri);
        let mut verts = Vec::with_capacity((pv.len() - 2) * 3);
        for i in 1..pv.len() - 1 {
            verts.extend([pv[0], pv[i], pv[i + 1]]);
        }
        if self.verts_drawn + verts.len() > MAX_VERTS {
            self.verts_drawn = MAX_VERTS;
            st.log_once(0xBF, "drew more vertices than one task may: the rest are dropped");
            return;
        }
        self.verts_drawn += verts.len();
        if let Some(DrawCmd::Tris { verts: last, state: s }) = out.cmds.last_mut() {
            if *s == state {
                last.extend(verts);
                return;
            }
        }
        push(st, out, DrawCmd::Tris { verts, state });
    }

    pub fn render_state(&mut self, st: &mut GfxState, tile: Option<u8>) -> RenderState {
        let tex = tile.and_then(|t| {
            let r = st.rdp.texture_within(t, &mut self.tmem_work);
            if r.is_none() {
                st.log_once(0xF4, "decoded more texels than one task may: the rest are drawn untextured");
            }
            r
        });
        let r = &st.rdp;
        RenderState {
            combine: r.combine,
            other_h: r.other_h,
            other_l: r.other_l,
            geometry: self.geometry,
            prim: r.prim,
            env: r.env,
            fog: r.fog,
            blend: r.blend,
            fill: r.fill,
            tex,
            scissor: r.scissor,
            z_image: r.z_image,
            persp: false,
        }
    }
}

/// No corner was placed on screen by G_MODIFYVTX.
fn v_screen_free(tri: &[ClipVert; 3]) -> bool {
    tri.iter().all(|v| v.screen.is_none())
}

/// Adds a draw command, unless the task has made [`MAX_CMDS`] already.
pub(crate) fn push(st: &mut GfxState, out: &mut DrawList, cmd: DrawCmd) {
    if out.cmds.len() >= MAX_CMDS {
        st.log_once(0xF6, "made more draw commands than one task may: the rest are dropped");
        return;
    }
    out.cmds.push(cmd);
}

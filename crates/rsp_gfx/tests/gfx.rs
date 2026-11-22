use n64types::{OsTask, Ucode};
use rsp_gfx::{run_task, DrawCmd, DrawList, GfxState};

/// A test RDRAM with the main display list at 0x1000.
struct Mem(Vec<u8>);

impl Mem {
    fn new() -> Self {
        Mem(vec![0; 0x40_0000])
    }
    fn words(&mut self, at: u32, ws: &[(u32, u32)]) {
        for (i, (a, b)) in ws.iter().enumerate() {
            let p = at as usize + i * 8;
            self.0[p..p + 4].copy_from_slice(&a.to_be_bytes());
            self.0[p + 4..p + 8].copy_from_slice(&b.to_be_bytes());
        }
    }
    fn h16(&mut self, at: u32, hs: &[i16]) {
        for (i, h) in hs.iter().enumerate() {
            let p = at as usize + i * 2;
            self.0[p..p + 2].copy_from_slice(&h.to_be_bytes());
        }
    }
    /// One vertex: position, texture coordinates (s10.5), color.
    fn vtx(&mut self, at: u32, i: u32, x: i16, y: i16, z: i16, s: i16, t: i16, rgba: [u8; 4]) {
        let p = at + i * 16;
        self.h16(p, &[x, y, z, 0, s, t]);
        self.0[(p + 12) as usize..(p + 16) as usize].copy_from_slice(&rgba);
    }
    fn identity(&mut self, at: u32) {
        let mut h = [0i16; 32];
        for d in 0..4 {
            h[d * 5] = 1;
        }
        self.h16(at, &h);
    }
    fn run(&mut self, st: &mut GfxState) -> DrawList {
        let task = OsTask { kind: 1, data_ptr: 0x1000, data_size: 0x800, ..Default::default() };
        run_task(&mut self.0, &task, Ucode::F3dlx121Non, st)
    }
}

const ENDDL: (u32, u32) = (0xB800_0000, 0);
fn mtx(addr: u32, flags: u32) -> (u32, u32) {
    (0x0100_0000 | (flags << 16) | 64, addr)
}
fn viewport(addr: u32) -> (u32, u32) {
    (0x0380_0010, addr)
}
fn vtx(addr: u32, n: u32, v0: u32) -> (u32, u32) {
    (0x0400_0000 | ((v0 * 2) << 16) | (n << 10) | (16 * n - 1), addr)
}
fn tri1(a: u32, b: u32, c: u32) -> (u32, u32) {
    (0xBF00_0000, ((a * 2) << 16) | ((b * 2) << 8) | (c * 2))
}
fn tri2(a: u32, b: u32, c: u32, d: u32, e: u32, f: u32) -> (u32, u32) {
    (0xB100_0000 | ((a * 2) << 16) | ((b * 2) << 8) | (c * 2), ((d * 2) << 16) | ((e * 2) << 8) | (f * 2))
}
fn segment(seg: u32, addr: u32) -> (u32, u32) {
    (0xBC00_0006 | ((seg * 4) << 8), addr)
}
fn set_geom(bits: u32) -> (u32, u32) {
    (0xB700_0000, bits)
}
fn fill_color(c: u32) -> (u32, u32) {
    (0xF700_0000, c)
}
fn fill_rect(ulx: u32, uly: u32, lrx: u32, lry: u32) -> (u32, u32) {
    (0xF600_0000 | ((lrx << 2) << 12) | (lry << 2), ((ulx << 2) << 12) | (uly << 2))
}
fn set_cimg(addr: u32, width: u32) -> (u32, u32) {
    (0xFF10_0000 | (width - 1), addr) // RGBA 16-bit
}
const G_CULL_BACK: u32 = 0x2000;

/// Identity matrices and a 320x240 viewport centred on (160,120).
fn camera(m: &mut Mem) -> Vec<(u32, u32)> {
    m.identity(0x8000);
    m.h16(0x8100, &[640, 480, 511, 0, 640, 480, 511, 0]);
    vec![mtx(0x8000, 0x03), mtx(0x8000, 0x02), viewport(0x8100)]
}

fn tris(l: &DrawList) -> Vec<&rsp_gfx::Vertex> {
    l.cmds
        .iter()
        .flat_map(|c| match c {
            DrawCmd::Tris { verts, .. } => verts.iter().collect::<Vec<_>>(),
            _ => vec![],
        })
        .collect()
}

#[test]
fn enddl_stops() {
    let mut m = Mem::new();
    m.words(0x1000, &[ENDDL, fill_rect(0, 0, 10, 10)]);
    assert!(m.run(&mut GfxState::default()).cmds.is_empty());
}

#[test]
fn dl_call_and_return() {
    let mut m = Mem::new();
    m.words(0x1000, &[(0x0600_0000, 0x2000), fill_color(2), fill_rect(0, 0, 5, 5), ENDDL]);
    m.words(0x2000, &[fill_color(1), fill_rect(1, 1, 2, 2), ENDDL]);
    let l = m.run(&mut GfxState::default());
    let colors: Vec<u32> = l
        .cmds
        .iter()
        .filter_map(|c| match c {
            DrawCmd::FillRect { color, .. } => Some(*color),
            _ => None,
        })
        .collect();
    assert_eq!(colors, vec![1, 2]);
}

#[test]
fn dl_branch_does_not_return() {
    let mut m = Mem::new();
    m.words(0x1000, &[(0x0601_0000, 0x2000), fill_rect(0, 0, 5, 5), ENDDL]);
    m.words(0x2000, &[fill_rect(1, 1, 2, 2), ENDDL]);
    assert_eq!(m.run(&mut GfxState::default()).cmds.len(), 1);
}

#[test]
fn identity_mtx_vertex_lands_at_viewport() {
    let mut m = Mem::new();
    let mut dl = camera(&mut m);
    m.vtx(0x9000, 0, 0, 0, 0, 0, 0, [255; 4]);
    m.vtx(0x9000, 1, 1, 0, 0, 0, 0, [255; 4]);
    m.vtx(0x9000, 2, 0, 1, 0, 0, 0, [255; 4]);
    dl.extend([vtx(0x9000, 3, 0), tri1(0, 1, 2), ENDDL]);
    m.words(0x1000, &dl);
    let l = m.run(&mut GfxState::default());
    let v = tris(&l);
    assert_eq!(v.len(), 3);
    assert_eq!((v[0].x, v[0].y), (160.0, 120.0));
    // +x goes right, +y goes up the screen.
    assert_eq!((v[1].x, v[1].y), (320.0, 120.0));
    assert_eq!((v[2].x, v[2].y), (160.0, 0.0));
}

#[test]
fn segment_addresses_resolve() {
    let mut m = Mem::new();
    let mut dl = camera(&mut m);
    m.vtx(0x3000, 0, 0, 0, 0, 0, 0, [10, 20, 30, 40]);
    m.vtx(0x3000, 1, 1, 0, 0, 0, 0, [10, 20, 30, 40]);
    m.vtx(0x3000, 2, 0, 1, 0, 0, 0, [10, 20, 30, 40]);
    dl.extend([segment(6, 0x3000), vtx(0x0600_0000, 3, 0), tri1(0, 1, 2), ENDDL]);
    m.words(0x1000, &dl);
    let v = m.run(&mut GfxState::default());
    assert_eq!(tris(&v)[0].rgba, [10, 20, 30, 40]);
}

#[test]
fn tri2_emits_two_triangles() {
    let mut m = Mem::new();
    let mut dl = camera(&mut m);
    for i in 0..4 {
        m.vtx(0x9000, i, (i & 1) as i16, (i >> 1) as i16, 0, 0, 0, [255; 4]);
    }
    dl.extend([vtx(0x9000, 4, 0), tri2(0, 1, 2, 2, 1, 3), ENDDL]);
    m.words(0x1000, &dl);
    assert_eq!(tris(&m.run(&mut GfxState::default())).len(), 6);
}

#[test]
fn backface_culled_when_cull_back() {
    let mut m = Mem::new();
    let mut dl = camera(&mut m);
    m.vtx(0x9000, 0, 0, 0, 0, 0, 0, [255; 4]);
    m.vtx(0x9000, 1, 1, 0, 0, 0, 0, [255; 4]);
    m.vtx(0x9000, 2, 0, 1, 0, 0, 0, [255; 4]);
    // (0,0),(1,0),(0,1) counter-clockwise in object space: front-facing.
    dl.extend([set_geom(G_CULL_BACK), vtx(0x9000, 3, 0), tri1(0, 1, 2), tri1(0, 2, 1), ENDDL]);
    m.words(0x1000, &dl);
    assert_eq!(tris(&m.run(&mut GfxState::default())).len(), 3, "only the front face is drawn");
}

#[test]
fn vertex_behind_the_camera_is_clipped() {
    let mut m = Mem::new();
    m.identity(0x8000);
    // Perspective-like projection: w = -z.
    let mut p = [0i16; 32];
    p[0] = 1;
    p[5] = 1;
    p[10] = 1;
    p[11] = -1;
    m.h16(0x8040, &p);
    m.h16(0x8100, &[640, 480, 511, 0, 640, 480, 511, 0]);
    m.vtx(0x9000, 0, 0, 0, -10, 0, 0, [255; 4]);
    m.vtx(0x9000, 1, 5, 0, -10, 0, 0, [255; 4]);
    m.vtx(0x9000, 2, 0, 5, 10, 0, 0, [255; 4]); // behind
    m.words(0x1000, &[mtx(0x8040, 0x03), mtx(0x8000, 0x02), viewport(0x8100), vtx(0x9000, 3, 0), tri1(0, 1, 2), ENDDL]);
    let l = m.run(&mut GfxState::default());
    let v = tris(&l);
    assert!(!v.is_empty() && v.len() % 3 == 0);
    assert!(v.iter().all(|v| v.w > 0.0), "every emitted vertex is in front");
}

#[test]
fn matrix_push_and_pop() {
    let mut m = Mem::new();
    let mut dl = camera(&mut m);
    // A translation by (1,0,0): row 3 holds the translation.
    let mut t = [0i16; 32];
    for d in 0..4 {
        t[d * 5] = 1;
    }
    t[12] = 1;
    m.h16(0x8200, &t);
    m.vtx(0x9000, 0, 0, 0, 0, 0, 0, [255; 4]);
    m.vtx(0x9000, 1, 1, 0, 0, 0, 0, [255; 4]);
    m.vtx(0x9000, 2, 0, 1, 0, 0, 0, [255; 4]);
    dl.extend([
        mtx(0x8200, 0x04), // modelview, multiply, push
        vtx(0x9000, 3, 0),
        tri1(0, 1, 2),
        (0xBD00_0000, 0), // pop
        vtx(0x9000, 3, 0),
        tri1(0, 1, 2),
        ENDDL,
    ]);
    m.words(0x1000, &dl);
    let l = m.run(&mut GfxState::default());
    let v = tris(&l);
    assert_eq!(v[0].x, 320.0, "translated");
    assert_eq!(v[3].x, 160.0, "popped back");
}

#[test]
fn texrect_coordinates_10_2_fixed() {
    let mut m = Mem::new();
    m.words(
        0x1000,
        &[
            (0xE400_0000 | ((80 << 2) << 12) | (60 << 2), ((40 << 2) << 12) | (20 << 2)),
            (0xB400_0000, (3 << 5 << 16) | (4 << 5)),
            (0xB300_0000, (1 << 10 << 16) | (1 << 10)),
            ENDDL,
        ],
    );
    let l = m.run(&mut GfxState::default());
    match &l.cmds[0] {
        DrawCmd::TexRect { x0, y0, x1, y1, s, t, dsdx, dtdy, flip, .. } => {
            assert_eq!((*x0, *y0, *x1, *y1), (40.0, 20.0, 80.0, 60.0));
            assert_eq!((*s, *t, *dsdx, *dtdy), (3.0, 4.0, 1.0, 1.0));
            assert!(!flip);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn fill_rect_uses_fill_color() {
    let mut m = Mem::new();
    m.words(0x1000, &[fill_color(0xF801_F801), fill_rect(0, 0, 319, 239), ENDDL]);
    let l = m.run(&mut GfxState::default());
    assert!(matches!(
        l.cmds[0],
        DrawCmd::FillRect { x0: 0, y0: 0, x1: 319, y1: 239, color: 0xF801_F801, .. }
    ));
}

#[test]
fn set_color_image_starts_new_list_entry() {
    let mut m = Mem::new();
    m.words(0x1000, &[set_cimg(0x10_0000, 320), fill_rect(0, 0, 1, 1), set_cimg(0x20_0000, 320), ENDDL]);
    let l = m.run(&mut GfxState::default());
    let images: Vec<u32> = l
        .cmds
        .iter()
        .filter_map(|c| match c {
            DrawCmd::SetColorImage { addr, .. } => Some(*addr),
            _ => None,
        })
        .collect();
    assert_eq!(images, vec![0x10_0000, 0x20_0000]);
}

#[test]
fn rdp_state_survives_between_tasks() {
    let mut m = Mem::new();
    let mut st = GfxState::default();
    m.words(0x1000, &[set_cimg(0x10_0000, 320), fill_color(7), ENDDL]);
    m.run(&mut st);
    m.words(0x1000, &[fill_rect(0, 0, 1, 1), ENDDL]);
    let l = m.run(&mut st);
    assert_eq!(l.color_image, 0x10_0000);
    assert!(matches!(l.cmds[0], DrawCmd::FillRect { color: 7, .. }));
}

#[test]
fn unknown_command_logged_and_skipped() {
    let mut m = Mem::new();
    m.words(0x1000, &[(0xC300_0000, 0), fill_rect(0, 0, 1, 1), ENDDL]);
    assert_eq!(m.run(&mut GfxState::default()).cmds.len(), 1);
}

#[test]
fn full_sync_is_reported() {
    let mut m = Mem::new();
    m.words(0x1000, &[ENDDL]);
    assert!(!m.run(&mut GfxState::default()).full_sync);
    m.words(0x1000, &[(0xE900_0000, 0), ENDDL]);
    assert!(m.run(&mut GfxState::default()).full_sync);
}

#[test]
fn runaway_list_stops() {
    let mut m = Mem::new();
    m.words(0x1000, &[(0x0601_0000, 0x1000)]); // branches to itself forever
    m.run(&mut GfxState::default());
}

#[test]
fn other_mode_with_wide_shift_or_length_does_not_panic() {
    let mut m = Mem::new();
    m.words(0x1000, &[(0xB900_0000 | 64, u32::MAX), (0xBA00_0000 | (200 << 8) | 8, 0), (0xB900_0000 | (40 << 8) | 40, 1), ENDDL]);
    m.run(&mut GfxState::default());
}

#[test]
fn load_tlut_with_a_reversed_range_does_not_panic() {
    let mut m = Mem::new();
    m.words(0x1000, &[(0xF000_0000 | (10 << 14), (7 << 24) | (2 << 14)), ENDDL]);
    m.run(&mut GfxState::default());
}

/// A triangle reaching behind the camera is clipped to a guard band around
/// the screen: no corner is drawn more than eight screens away (corners near
/// the eye used to land around 1e10 pixels out, and the GPU dropped those
/// triangles on some frames: the flickering sky).
#[test]
fn a_triangle_behind_the_camera_stays_near_the_screen() {
    let mut m = Mem::new();
    m.identity(0x8000);
    let mut p = [0i16; 32];
    p[0] = 1;
    p[5] = 1;
    p[10] = 1;
    p[11] = -1;
    m.h16(0x8040, &p);
    m.h16(0x8100, &[640, 480, 511, 0, 640, 480, 511, 0]);
    m.vtx(0x9000, 0, -50, -20, -10, 0, 0, [255; 4]);
    m.vtx(0x9000, 1, 50, -20, -10, 0, 0, [255; 4]);
    m.vtx(0x9000, 2, 0, 30, 1, 0, 0, [255; 4]); // just behind the eye
    m.words(0x1000, &[mtx(0x8040, 0x03), mtx(0x8000, 0x02), viewport(0x8100), vtx(0x9000, 3, 0), tri1(0, 1, 2), ENDDL]);
    let l = m.run(&mut GfxState::default());
    let v = tris(&l);
    assert!(!v.is_empty());
    for v in &v {
        assert!(v.x.abs() < 3000.0 && v.y.abs() < 3000.0, "a corner far off screen: {},{} w {}", v.x, v.y, v.w);
    }
}

/// Back faces are culled even when the triangle reaches behind the camera
/// and is clipped: the walls of a room behind the viewer face away, and
/// drawing them painted over the floor (the intro lab's grey floor).
#[test]
fn a_back_face_reaching_behind_the_camera_is_culled() {
    let drawn = |order: [u32; 3]| {
        let mut m = Mem::new();
        m.identity(0x8000);
        let mut p = [0i16; 32];
        p[0] = 1;
        p[5] = 1;
        p[10] = 1;
        p[11] = -1;
        m.h16(0x8040, &p);
        m.h16(0x8100, &[640, 480, 511, 0, 640, 480, 511, 0]);
        m.vtx(0x9000, 0, -50, -20, -10, 0, 0, [255; 4]);
        m.vtx(0x9000, 1, 50, -20, -10, 0, 0, [255; 4]);
        m.vtx(0x9000, 2, 0, 30, 1, 0, 0, [255; 4]); // behind the eye
        let [a, b, c] = order;
        m.words(0x1000, &[mtx(0x8040, 0x03), mtx(0x8000, 0x02), viewport(0x8100), set_geom(G_CULL_BACK), vtx(0x9000, 3, 0), tri1(a, b, c), ENDDL]);
        !tris(&m.run(&mut GfxState::default())).is_empty()
    };
    let (one, other) = (drawn([0, 1, 2]), drawn([0, 2, 1]));
    assert!(one != other, "exactly one winding is drawn: {one} {other}");
}

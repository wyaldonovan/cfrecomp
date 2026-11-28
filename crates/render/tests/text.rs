//! Game text redrawn from a vector font. Our own synthetic glyph here,
//! never the game's.

use n64types::ViSnapshot;
use render::text::GlyphTable;
use rsp_gfx::{DrawCmd, DrawList, RenderState, TextureRef, Vertex};
use std::collections::BTreeSet;
use std::sync::Arc;

/// An 8x8 white `A` on transparent, our own drawing.
const A: [&str; 8] = ["...##...", "..#..#..", ".#....#.", ".#....#.", ".######.", ".#....#.", ".#....#.", "........"];

fn glyph_texture(key: u64) -> TextureRef {
    let rgba = A.iter().flat_map(|row| row.bytes().flat_map(|b| if b == b'#' { [255, 255, 255, 255] } else { [0, 0, 0, 0] })).collect();
    TextureRef {
        key,
        width: 8,
        height: 8,
        rgba: Arc::new(rgba),
        clamp_s: true,
        clamp_t: true,
        mirror_s: false,
        mirror_t: false,
        s_offset: 0.0,
        t_offset: 0.0,
        s_scale: 1.0,
        t_scale: 1.0,
    }
}

/// (TEXEL0 - 0) * SHADE + 0 for color, TEXEL0 * SHADE for alpha, alpha
/// blended, the way the game draws its letters.
fn glyph_state(key: u64) -> RenderState {
    RenderState {
        combine: 0x0012_1824_FF33_FFFF,
        other_h: 0x0008_0C40,
        other_l: 0x0040_4241,
        geometry: 0,
        prim: 0,
        env: 0,
        fog: 0,
        blend: 0,
        fill: 0,
        tex: Some(glyph_texture(key)),
        scissor: [0, 0, 320, 240],
        z_image: 0,
        persp: false,
    }
}

/// The letter as the game draws it: two triangles over 8x8 pixels at (x, y).
fn quad(key: u64, x: f32, y: f32) -> DrawCmd {
    let v = |dx: f32, dy: f32| Vertex { x: x + dx, y: y + dy, z: 0.0, w: 1.0, s: dx, t: dy, rgba: [255; 4] };
    DrawCmd::Tris { verts: vec![v(0.0, 0.0), v(8.0, 8.0), v(8.0, 0.0), v(0.0, 0.0), v(0.0, 8.0), v(8.0, 8.0)], state: glyph_state(key) }
}

const TABLE: &str = r#"
[[glyph]]
texture = "00000000000000A1"
s = 0
t = 0
w = 8
h = 8
char = "A"
"#;

fn render(cmd: DrawCmd, replace: bool) -> (u32, u32, Vec<u8>) {
    let mut h = render::Headless::new(8).unwrap();
    h.renderer.set_glyph_table(GlyphTable::parse(TABLE).unwrap());
    h.renderer.set_text_replacement(replace);
    let list = DrawList { cmds: vec![DrawCmd::SetColorImage { addr: 0x10_0000, width: 320, format: 0, size: 2 }, cmd], ..Default::default() };
    h.frame(&[list], &ViSnapshot { origin: 0x10_0000, width: 320, format: 2, ..Default::default() }, &[]);
    h.capture()
}

/// The distinct x positions inside the glyph's box where a row turns from
/// dark to light or back: an 8x-upscaled bitmap changes only every 8 pixels.
fn edge_columns(img: &(u32, u32, Vec<u8>)) -> BTreeSet<u32> {
    let mut cols = BTreeSet::new();
    for y in 160..224 {
        let mut prev = false;
        for x in 80..144 {
            let i = ((y * img.0 + x) * 4) as usize;
            let light = img.2[i] as u32 + img.2[i + 1] as u32 + img.2[i + 2] as u32 > 3 * 128;
            if light != prev {
                cols.insert(x);
            }
            prev = light;
        }
    }
    cols
}

#[test]
fn table_parses_and_looks_up() {
    let t = GlyphTable::parse(&format!("not_text = [\"00000000000000C3\"]\n{TABLE}\n[[glyph]]\ntexture = \"00000000000000B2\"\ns = 16\nt = 0\nw = 8\nh = 8\nchar = \"b\"\n")).unwrap();
    assert_eq!(t.lookup(0xA1, 0.0, 0.0).map(|g| g.ch), Some('A'));
    assert_eq!(t.lookup(0xA1, 0.4, -0.4).map(|g| g.ch), Some('A'), "within half a texel");
    assert_eq!(t.lookup(0xA1, 1.0, 0.0).map(|g| g.ch), None);
    assert_eq!(t.lookup(0xB2, 16.0, 0.0).map(|g| (g.ch, g.w, g.h)), Some(('b', 8, 8)));
    assert_eq!(t.lookup(0xB2, 0.0, 0.0).map(|g| g.ch), None, "another glyph's origin");
    assert_eq!(t.lookup(0xFF, 0.0, 0.0).map(|g| g.ch), None);
    assert!(t.is_not_text(0xC3));
    assert!(GlyphTable::parse("[[glyph]]\ntexture = \"xyz\"\n").is_err());
}

#[test]
fn replaced_glyph_is_sharp_at_8x() {
    let bitmap = edge_columns(&render(quad(0xA1, 10.0, 20.0), false));
    assert!(bitmap.len() <= 9, "the bitmap changes only at texel edges: {bitmap:?}");
    let sharp = edge_columns(&render(quad(0xA1, 10.0, 20.0), true));
    assert!(sharp.len() > 16, "the font's A has smooth diagonals: {sharp:?}");
}

#[test]
fn unknown_glyph_draws_the_bitmap() {
    let a = render(quad(0x77, 10.0, 20.0), true);
    let b = render(quad(0x77, 10.0, 20.0), false);
    assert!(a.2 == b.2, "a texture not in the table draws as it always did");
}

#[test]
fn replacement_off_draws_the_bitmap() {
    let off = render(quad(0xA1, 10.0, 20.0), false);
    assert!(edge_columns(&off).iter().all(|x| (x - 80) % 8 == 0), "texel-aligned edges only");
}

#[test]
fn glyph_boxes_finds_quads_and_runs_of_them() {
    let mut two = quad(0xA1, 10.0, 20.0);
    if let (DrawCmd::Tris { verts, .. }, DrawCmd::Tris { verts: more, .. }) = (&mut two, quad(0xA1, 18.0, 20.0)) {
        verts.extend(more);
    }
    let boxes = render::text::glyph_boxes(&two);
    assert_eq!(boxes.len(), 2);
    assert_eq!(boxes[1].screen, [18.0, 20.0, 26.0, 28.0]);
    assert_eq!((boxes[0].s, boxes[0].t), (0.0, 0.0));
    // A triangle that is not half of a screen-aligned rectangle is not a glyph.
    let mut slanted = quad(0xA1, 10.0, 20.0);
    if let DrawCmd::Tris { verts, .. } = &mut slanted {
        verts[1].x += 3.0;
    }
    assert!(render::text::glyph_boxes(&slanted).is_empty());
}

#[test]
fn replaced_letters_are_recorded_by_texture() {
    let mut h = render::Headless::new(2).unwrap();
    h.renderer.set_glyph_table(GlyphTable::parse(TABLE).unwrap());
    h.renderer.set_text_replacement(true);
    let list = DrawList { cmds: vec![DrawCmd::SetColorImage { addr: 0x10_0000, width: 320, format: 0, size: 2 }, quad(0xA1, 10.0, 20.0), quad(0x77, 30.0, 20.0)], ..Default::default() };
    h.frame(&[list], &ViSnapshot { origin: 0x10_0000, width: 320, format: 2, ..Default::default() }, &[]);
    let stats = h.renderer.take_text_stats();
    assert_eq!(stats.replaced, 1);
    assert_eq!(stats.drawn.iter().copied().collect::<Vec<_>>(), vec![0xA1]);
    assert_eq!(stats.unknown.iter().copied().collect::<Vec<_>>(), vec![0x77]);
}

/// A glyph drawn huge (300x300 native pixels at 8x) is rasterised at a
/// bounded size, quickly; the sampler scales it up.
#[test]
fn a_huge_glyph_box_is_rasterised_at_a_bounded_size() {
    let mut t = render::text::TextRenderer::new(GlyphTable::parse(TABLE).unwrap());
    let v = |x: f32, y: f32, s: f32, tt: f32| Vertex { x, y, z: 0.0, w: 1.0, s, t: tt, rgba: [255; 4] };
    let (a, b) = (10.0, 310.0);
    let cmd = DrawCmd::Tris {
        verts: vec![v(a, a, 0.0, 0.0), v(b, b, 8.0, 8.0), v(b, a, 8.0, 0.0), v(a, a, 0.0, 0.0), v(a, b, 0.0, 8.0), v(b, b, 8.0, 8.0)],
        state: glyph_state(0xA1),
    };
    let started = std::time::Instant::now();
    let out = t.replace(&cmd, 8).expect("replaced");
    let elapsed = started.elapsed();
    let DrawCmd::Tris { state, .. } = &out[0] else { panic!() };
    let tex = state.tex.as_ref().unwrap();
    assert!(tex.width <= render::text::GLYPH_RASTER_MAX && tex.height <= render::text::GLYPH_RASTER_MAX, "{}x{}", tex.width, tex.height);
    assert!(elapsed.as_millis() < 100, "took {elapsed:?}");
}

/// Tiny boxes and empty glyphs never panic: they draw something or the bitmap.
#[test]
fn tiny_and_empty_glyphs_do_not_panic() {
    let table = format!("{TABLE}\n[[glyph]]\ntexture = \"00000000000000E0\"\nw = 0\nh = 0\nchar = \"B\"\n");
    let mut t = render::text::TextRenderer::new(GlyphTable::parse(&table).unwrap());
    let v = |x: f32, y: f32, s: f32, tt: f32| Vertex { x, y, z: 0.0, w: 1.0, s, t: tt, rgba: [255; 4] };
    let quad_at = |key: u64, size: f32| DrawCmd::Tris {
        verts: vec![v(0.0, 0.0, 0.0, 0.0), v(size, size, 8.0, 8.0), v(size, 0.0, 8.0, 0.0), v(0.0, 0.0, 0.0, 0.0), v(0.0, size, 0.0, 8.0), v(size, size, 8.0, 8.0)],
        state: glyph_state(key),
    };
    let _ = t.replace(&quad_at(0xA1, 0.01), 1);
    let _ = t.replace(&quad_at(0xA1, 1.0), 1);
    let _ = t.replace(&quad_at(0xE0, 8.0), 8);
}

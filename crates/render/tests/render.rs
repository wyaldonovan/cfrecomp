use n64types::ViSnapshot;
use render::render_offscreen;
use rsp_gfx::{DrawCmd, DrawList, RenderState, TextureRef, Vertex};
use std::sync::Arc;

const FILL: u32 = 3 << 20;
const COPY: u32 = 2 << 20;
const ONE_CYCLE: u32 = 0;

fn state(other_h: u32, combine: u64) -> RenderState {
    RenderState {
        combine,
        other_h,
        other_l: 0,
        geometry: 0,
        prim: 0,
        env: 0,
        fog: 0,
        blend: 0,
        fill: 0,
        tex: None,
        scissor: [0, 0, 320, 240],
        z_image: 0,
        persp: false,
    }
}

fn cimg(addr: u32) -> DrawCmd {
    DrawCmd::SetColorImage { addr, width: 320, format: 0, size: 2 }
}

fn fill(color: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> DrawCmd {
    DrawCmd::FillRect { x0, y0, x1, y1, color, state: state(FILL, 0) }
}

fn vi(origin: u32) -> ViSnapshot {
    ViSnapshot { origin, width: 320, format: 2, ..Default::default() }
}

fn list(cmds: Vec<DrawCmd>) -> DrawList {
    DrawList { cmds, ..Default::default() }
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.0 + x) * 4) as usize;
    img.2[i..i + 4].try_into().unwrap()
}

#[test]
fn fill_rect_fills_pixels() {
    let l = list(vec![cimg(0x10_0000), fill(0xF801_F801, 0, 0, 319, 239)]);
    let img = render_offscreen(&[l], &vi(0x10_0000), &[], 1);
    assert_eq!((img.0, img.1), (320, 240));
    assert_eq!(px(&img, 10, 10), [255, 0, 0, 255]);
    assert_eq!(px(&img, 319, 239), [255, 0, 0, 255], "fill rectangles include their last pixel");
}

#[test]
fn scale_2_doubles_size() {
    let l = list(vec![cimg(0x10_0000), fill(0x07C1_07C1, 0, 0, 159, 119)]);
    let img = render_offscreen(&[l], &vi(0x10_0000), &[], 2);
    assert_eq!((img.0, img.1), (640, 480));
    assert_eq!(px(&img, 318, 238), [0, 255, 0, 255]);
    assert_eq!(px(&img, 322, 242), [0, 0, 0, 255]);
}

fn texture_2x2() -> TextureRef {
    let rgba = vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255];
    TextureRef {
        key: 42,
        width: 2,
        height: 2,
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

#[test]
fn texrect_in_copy_mode_copies_texels() {
    let mut st = state(COPY, 0);
    st.tex = Some(texture_2x2());
    let r = DrawCmd::TexRect { x0: 10.0, y0: 20.0, x1: 11.0, y1: 21.0, s: 0.0, t: 0.0, dsdx: 4.0, dtdy: 1.0, flip: false, state: st };
    let img = render_offscreen(&[list(vec![cimg(0x10_0000), r])], &vi(0x10_0000), &[], 1);
    assert_eq!(px(&img, 10, 20), [255, 0, 0, 255]);
    assert_eq!(px(&img, 11, 20), [0, 255, 0, 255]);
    assert_eq!(px(&img, 10, 21), [0, 0, 255, 255]);
    assert_eq!(px(&img, 11, 21), [255, 255, 255, 255]);
    assert_eq!(px(&img, 12, 20), [0, 0, 0, 255]);
}

#[test]
fn texrect_scales_with_the_resolution() {
    let mut st = state(COPY, 0);
    st.tex = Some(texture_2x2());
    let r = DrawCmd::TexRect { x0: 10.0, y0: 20.0, x1: 11.0, y1: 21.0, s: 0.0, t: 0.0, dsdx: 4.0, dtdy: 1.0, flip: false, state: st };
    let img = render_offscreen(&[list(vec![cimg(0x10_0000), r])], &vi(0x10_0000), &[], 3);
    for (x, y) in [(30, 60), (32, 62)] {
        assert_eq!(px(&img, x, y), [255, 0, 0, 255], "({x},{y})");
    }
    assert_eq!(px(&img, 33, 60), [0, 255, 0, 255]);
}

/// Combine word with color and alpha of both cycles set to (0 - 0) * 0 + D,
/// D = `d`, the way games set both cycles alike in 1-cycle mode.
fn combine_d(d: u64) -> u64 {
    let (a, b, c) = (15u64, 15u64, 31u64); // zeros
    let (aa, ab, ac) = (7u64, 7u64, 7u64);
    (a << 52) | (c << 47) | (aa << 44) | (ac << 41) | (a << 37) | (c << 32) | (b << 28) | (b << 24)
        | (aa << 21) | (ac << 18) | (d << 15) | (ab << 12) | (d << 9) | (d << 6) | (ab << 3) | d
}

#[test]
fn shaded_triangle_takes_the_vertex_color() {
    let v = |x: f32, y: f32| Vertex { x, y, z: 0.0, w: 1.0, s: 0.0, t: 0.0, rgba: [40, 80, 120, 255] };
    let t = DrawCmd::Tris { verts: vec![v(0.0, 0.0), v(100.0, 0.0), v(0.0, 100.0)], state: state(ONE_CYCLE, combine_d(4)) };
    let img = render_offscreen(&[list(vec![cimg(0x10_0000), t])], &vi(0x10_0000), &[], 1);
    assert_eq!(px(&img, 20, 20), [40, 80, 120, 255]);
    assert_eq!(px(&img, 90, 90), [0, 0, 0, 255], "outside the triangle");
}

#[test]
fn prim_color_through_the_combiner() {
    let v = |x: f32, y: f32| Vertex { x, y, z: 0.0, w: 1.0, s: 0.0, t: 0.0, rgba: [0; 4] };
    let mut st = state(ONE_CYCLE, combine_d(3));
    st.prim = 0x1020_30FF;
    let t = DrawCmd::Tris { verts: vec![v(0.0, 0.0), v(100.0, 0.0), v(0.0, 100.0)], state: st };
    let img = render_offscreen(&[list(vec![cimg(0x10_0000), t])], &vi(0x10_0000), &[], 1);
    assert_eq!(px(&img, 10, 10), [0x10, 0x20, 0x30, 255]);
}

#[test]
fn blank_vi_is_black() {
    let l = list(vec![cimg(0x10_0000), fill(0xF801_F801, 0, 0, 319, 239)]);
    let mut v = vi(0x10_0000);
    v.format = 0;
    let img = render_offscreen(&[l], &v, &[], 1);
    assert_eq!(px(&img, 10, 10), [0, 0, 0, 255]);
}

#[test]
fn presents_the_vi_origin_image() {
    let a = list(vec![cimg(0x10_0000), fill(0xF801_F801, 0, 0, 319, 239)]);
    let b = list(vec![cimg(0x20_0000), fill(0x07C1_07C1, 0, 0, 319, 239)]);
    let img = render_offscreen(&[a.clone(), b.clone()], &vi(0x20_0000), &[], 1);
    assert_eq!(px(&img, 5, 5), [0, 255, 0, 255]);
    let img = render_offscreen(&[a, b], &vi(0x10_0000), &[], 1);
    assert_eq!(px(&img, 5, 5), [255, 0, 0, 255]);
}

#[test]
fn origin_inside_a_buffer_starts_at_that_line() {
    // Line 0 red, line 1 onward green; VI starts one line (640 bytes) in.
    let l = list(vec![cimg(0x10_0000), fill(0x07C1_07C1, 0, 0, 319, 239), fill(0xF801_F801, 0, 0, 319, 0)]);
    let img = render_offscreen(&[l], &vi(0x10_0000 + 640), &[], 1);
    assert_eq!(px(&img, 5, 0), [0, 255, 0, 255]);
}

#[test]
fn unknown_origin_shows_the_framebuffer_in_ram() {
    // No list drew there: the VI scans out RDRAM, here all blue RGBA5551.
    let fb: Vec<u8> = (0..320 * 240).flat_map(|_| [0x00, 0x3F]).collect();
    let img = render_offscreen(&[], &vi(0x30_0000), &fb, 1);
    assert_eq!(px(&img, 100, 100), [0, 0, 255, 255]);
}

/// A fill whose bottom row is above its top row covers nothing: the attract
/// mode's blind wipe starts with fills like rows 10 to 8.
#[test]
fn an_upside_down_fill_draws_nothing() {
    let l = list(vec![cimg(0x10_0000), fill(0xF801_F801, 0, 10, 319, 8), fill(0xF801_F801, 20, 50, 10, 60)]);
    let img = render_offscreen(&[l], &vi(0x10_0000), &[], 1);
    for y in 0..240 {
        for x in [0, 15, 160, 319] {
            assert_eq!(px(&img, x, y), [0, 0, 0, 255], "pixel {x},{y}");
        }
    }
}

#[test]
fn viewport_cases() {
    use render::viewport;
    assert_eq!(viewport((1280, 720), false), Some((160, 0, 960, 720)));
    assert_eq!(viewport((800, 1000), false), Some((0, 200, 800, 600)));
    assert_eq!(viewport((640, 480), false), Some((0, 0, 640, 480)));
    assert_eq!(viewport((1280, 720), true), Some((0, 0, 1280, 720)));
    assert_eq!(viewport((0, 0), false), None);
    assert_eq!(viewport((0, 720), false), None);
    assert_eq!(viewport((1, 4000), false), None, "4:3 height rounds to 0");
    assert_eq!(viewport((0, 720), true), None);
}

#[test]
fn match_window_scale() {
    use render::internal_scale;
    assert_eq!(internal_scale(None, (960, 720)), 3);
    assert_eq!(internal_scale(None, (1280, 720)), 3, "covers the 960x720 picture");
    assert_eq!(internal_scale(None, (1920, 1080)), 5, "1440x1080 needs 4.5");
    assert_eq!(internal_scale(None, (3840, 2160)), 8, "9 is capped at 8");
    assert_eq!(internal_scale(None, (100, 100)), 1);
    assert_eq!(internal_scale(None, (0, 0)), 1, "a minimised window");
    assert_eq!(internal_scale(Some(4), (100, 100)), 4);
    assert_eq!(internal_scale(Some(0), (100, 100)), 1);
    assert_eq!(internal_scale(Some(99), (100, 100)), 8);
}

/// Two texels stretched over 8 output pixels per row with the game's
/// bilinear filter: smooth by default, hard-edged with `Filter::Sharp`.
fn filtered_row(filter: render::Filter) -> std::collections::HashSet<[u8; 4]> {
    let mut st = state(ONE_CYCLE | (2 << 12), combine_d(1));
    st.tex = Some(texture_2x2());
    let r = DrawCmd::TexRect { x0: 10.0, y0: 20.0, x1: 14.0, y1: 21.0, s: 0.0, t: 0.0, dsdx: 0.5, dtdy: 0.5, flip: false, state: st };
    let mut h = render::Headless::new(4).unwrap();
    h.renderer.set_filter(filter);
    h.frame(&[list(vec![cimg(0x10_0000), r])], &vi(0x10_0000), &[]);
    let img = h.capture();
    (40..56).map(|x| px(&img, x, 81)).collect()
}

#[test]
fn sharp_filter_overrides_a_linear_texture() {
    assert!(filtered_row(render::Filter::Game).len() > 2, "the game asks for bilinear here");
    let sharp = filtered_row(render::Filter::Sharp);
    assert_eq!(sharp.len(), 2, "hard texel edges: {sharp:?}");
}

#[test]
fn stretch_fills_the_window() {
    // A 4:3 picture in a 2:1 output: bars by default, none when stretched.
    let l = list(vec![cimg(0x10_0000), fill(0xF801_F801, 0, 0, 319, 239)]);
    let mut h = render::Headless::with_output(1, (640, 240)).unwrap();
    h.frame(&[l.clone()], &vi(0x10_0000), &[]);
    let img = h.capture();
    assert_eq!(px(&img, 5, 100), [0, 0, 0, 255], "bar");
    assert_eq!(px(&img, 320, 100), [255, 0, 0, 255]);
    h.renderer.set_stretch(true);
    h.frame(&[l], &vi(0x10_0000), &[]);
    let img = h.capture();
    assert_eq!(px(&img, 5, 100), [255, 0, 0, 255], "stretched");
}

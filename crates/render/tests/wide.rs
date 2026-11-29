//! The 16:9 picture (`Aspect::Wide`): where each kind of drawing lands.
//! At scale 1 the wide picture is 426x240; the game's 4:3 columns 0..320
//! sit at 53.3..373.3.

use n64types::ViSnapshot;
use render::{Aspect, Headless, Hud};
use rsp_gfx::{DrawCmd, DrawList, RenderState, TextureRef, Vertex};
use std::sync::Arc;

const FILL: u32 = 3 << 20;
const ONE_CYCLE: u32 = 0;
const RED: [u8; 4] = [255, 0, 0, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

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

/// Both cycles (0 - 0) * 0 + D: D = 4 is the shade (vertex) colour.
fn combine_d(d: u64) -> u64 {
    let (a, b, c) = (15u64, 15u64, 31u64);
    let (aa, ab, ac) = (7u64, 7u64, 7u64);
    (a << 52) | (c << 47) | (aa << 44) | (ac << 41) | (a << 37) | (c << 32) | (b << 28) | (b << 24)
        | (aa << 21) | (ac << 18) | (d << 15) | (ab << 12) | (d << 9) | (d << 6) | (ab << 3) | d
}

fn cimg() -> DrawCmd {
    DrawCmd::SetColorImage { addr: 0x10_0000, width: 320, format: 0, size: 2 }
}

fn fill(x0: u32, y0: u32, x1: u32, y1: u32) -> DrawCmd {
    DrawCmd::FillRect { x0, y0, x1, y1, color: 0xF801_F801, state: state(FILL, 0) }
}

/// A red quad (two triangles) over columns x0..x1, rows y0..y1.
fn quad(x0: f32, y0: f32, x1: f32, y1: f32, persp: bool) -> DrawCmd {
    let v = |x: f32, y: f32| Vertex { x, y, z: 0.5, w: 1.0, s: 0.0, t: 0.0, rgba: RED };
    let mut st = state(ONE_CYCLE, combine_d(4));
    st.persp = persp;
    DrawCmd::Tris { verts: vec![v(x0, y0), v(x1, y0), v(x0, y1), v(x0, y1), v(x1, y0), v(x1, y1)], state: st }
}

fn draw(cmds: Vec<DrawCmd>, aspect: Aspect, hud: Hud) -> (u32, u32, Vec<u8>) {
    let mut h = Headless::with_aspect(1, aspect).expect("a GPU");
    h.renderer.set_hud(hud);
    let mut all = vec![cimg()];
    all.extend(cmds);
    let l = DrawList { cmds: all, ..Default::default() };
    let vi = ViSnapshot { origin: 0x10_0000, width: 320, format: 2, ..Default::default() };
    h.frame(&[l], &vi, &[]);
    h.capture()
}

fn wide(cmds: Vec<DrawCmd>) -> (u32, u32, Vec<u8>) {
    draw(cmds, Aspect::Wide, Hud::Centre)
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.0 + x) * 4) as usize;
    img.2[i..i + 4].try_into().unwrap()
}

#[test]
fn the_wide_picture_is_16_9() {
    let img = wide(vec![]);
    assert_eq!((img.0, img.1), (426, 240));
    assert_eq!(Aspect::Wide.output(3), (1280, 720));
    assert_eq!(Aspect::Native.output(2), (640, 480));
}

#[test]
fn a_whole_screen_fill_reaches_the_wide_edges() {
    let img = wide(vec![fill(0, 0, 319, 239)]);
    for x in [0, 10, 213, 416, 425] {
        assert_eq!(px(&img, x, 120), RED, "column {x}");
    }
}

#[test]
fn a_small_fill_stays_at_its_place_in_the_middle() {
    let img = wide(vec![fill(10, 10, 19, 19)]);
    assert_eq!(px(&img, 53 + 15, 15), RED, "4:3 column 15 is wide column 68");
    assert_eq!(px(&img, 15, 15), BLACK);
}

#[test]
fn perspective_geometry_past_the_4_3_edges_shows_in_the_wide_sides() {
    // Columns -40..-10 and 330..360: outside the 4:3 picture, inside 16:9.
    let img = wide(vec![quad(-40.0, 100.0, -10.0, 140.0, true), quad(330.0, 100.0, 360.0, 140.0, true)]);
    assert_eq!(px(&img, 53 - 25, 120), RED, "left of the 4:3 picture");
    assert_eq!(px(&img, 53 + 345, 120), RED, "right of the 4:3 picture");
    assert_eq!(px(&img, 53 + 100, 120), BLACK);
}

#[test]
fn perspective_geometry_keeps_its_4_3_place_and_size() {
    let img = wide(vec![quad(100.0, 100.0, 140.0, 140.0, true)]);
    assert_eq!(px(&img, 154, 101), RED, "4:3 column 101");
    assert_eq!(px(&img, 192, 139), RED, "4:3 column 139");
    assert_eq!(px(&img, 151, 120), BLACK, "4:3 column 98");
    assert_eq!(px(&img, 195, 120), BLACK, "4:3 column 142");
}

#[test]
fn screen_space_2d_is_cut_at_the_4_3_edges() {
    // What the game parks just off screen (a sprite waiting to slide in)
    // stays hidden.
    let img = wide(vec![quad(-40.0, 100.0, -10.0, 140.0, false), quad(330.0, 100.0, 360.0, 140.0, false)]);
    assert_eq!(px(&img, 53 - 25, 120), BLACK);
    assert_eq!(px(&img, 53 + 345, 120), BLACK);
}

#[test]
fn a_whole_screen_2d_mask_keeps_its_hole() {
    // An iris wipe: a frame from the 4:3 edges in to a hole at 100..220.
    // Its outside reaches the wide edges; the hole keeps its 4:3 size.
    let mut cmds = vec![quad(0.0, 0.0, 100.0, 240.0, false), quad(220.0, 0.0, 320.0, 240.0, false)];
    // One batch, as the game draws it: the outer corners touch both edges.
    if let (DrawCmd::Tris { verts: a, .. }, DrawCmd::Tris { verts: b, .. }) = (&cmds[0].clone(), &cmds[1].clone()) {
        if let DrawCmd::Tris { verts, .. } = &mut cmds[0] {
            *verts = a.iter().chain(b).copied().collect();
        }
    }
    cmds.truncate(1);
    let img = wide(cmds);
    assert_eq!(px(&img, 2, 120), RED, "the mask reaches the left edge");
    assert_eq!(px(&img, 423, 120), RED, "and the right");
    assert_eq!(px(&img, 53 + 160, 120), BLACK, "the hole");
    assert_eq!(px(&img, 53 + 105, 120), BLACK, "the hole keeps its edge");
    assert_eq!(px(&img, 53 + 95, 120), RED);
}

#[test]
fn a_tiled_backdrop_draws_more_tiles() {
    let rgba = [RED, [0, 0, 255, 255]].concat();
    let tex = TextureRef {
        key: 7,
        width: 2,
        height: 1,
        rgba: Arc::new(rgba),
        clamp_s: false,
        clamp_t: false,
        mirror_s: false,
        mirror_t: false,
        s_offset: 0.0,
        t_offset: 0.0,
        s_scale: 1.0,
        t_scale: 1.0,
    };
    let mut st = state(ONE_CYCLE, 0);
    st.combine = combine_d(1); // texel colour
    st.tex = Some(tex);
    let r = DrawCmd::TexRect { x0: 0.0, y0: 0.0, x1: 320.0, y1: 240.0, s: 0.0, t: 0.0, dsdx: 1.0, dtdy: 1.0, flip: false, state: st };
    let img = wide(vec![r]);
    assert_ne!(px(&img, 5, 120), BLACK, "tiles past the left 4:3 edge");
    assert_ne!(px(&img, 421, 120), BLACK, "and the right");
}

/// The fight HUD's shape: mirrored pieces in the top strip.
fn hud() -> Vec<DrawCmd> {
    vec![quad(6.0, 15.0, 54.0, 60.0, false), quad(266.0, 15.0, 314.0, 60.0, false), quad(150.0, 20.0, 170.0, 34.0, false)]
}

#[test]
fn hud_edges_moves_a_mirrored_fight_hud_to_the_corners() {
    let mut cmds = vec![quad(100.0, 100.0, 140.0, 140.0, true)];
    cmds.extend(hud());
    let img = draw(cmds, Aspect::Wide, Hud::Edges);
    assert_eq!(px(&img, 10, 30), RED, "left portrait at the left edge");
    assert_eq!(px(&img, 415, 30), RED, "right portrait at the right edge");
    assert_eq!(px(&img, 53 + 160, 25), RED, "the timer stays in the middle");
    assert_eq!(px(&img, 53 + 50, 30), BLACK, "no longer at its 4:3 place");
}

#[test]
fn hud_edges_leaves_2d_alone_without_3d_in_the_frame() {
    // A menu: 2D only, nothing moves.
    let img = draw(hud(), Aspect::Wide, Hud::Edges);
    assert_eq!(px(&img, 53 + 30, 30), RED);
    assert_eq!(px(&img, 10, 30), BLACK);
}

#[test]
fn hud_centre_keeps_the_hud_where_the_game_put_it() {
    let mut cmds = vec![quad(100.0, 100.0, 140.0, 140.0, true)];
    cmds.extend(hud());
    let img = draw(cmds, Aspect::Wide, Hud::Centre);
    assert_eq!(px(&img, 53 + 30, 30), RED);
    assert_eq!(px(&img, 10, 30), BLACK);
}

#[test]
fn native_is_the_game_s_own_picture() {
    let img = draw(vec![quad(-40.0, 100.0, -10.0, 140.0, true), fill(10, 10, 19, 19)], Aspect::Native, Hud::Edges);
    assert_eq!((img.0, img.1), (320, 240));
    assert_eq!(px(&img, 15, 15), RED);
    assert_eq!(px(&img, 2, 120), BLACK, "nothing past the edge shows");
}


fn arena_tex(key: u64) -> TextureRef {
    TextureRef {
        key,
        width: 1,
        height: 1,
        rgba: Arc::new(vec![255, 255, 255, 255]),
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

/// A whole-screen fill, then a perspective quad in the middle wearing `key`.
fn arena(key: u64) -> Vec<DrawCmd> {
    let mut q = quad(150.0, 100.0, 170.0, 120.0, true);
    if let DrawCmd::Tris { state, .. } = &mut q {
        state.tex = Some(arena_tex(key));
    }
    vec![fill(0, 0, 319, 239), q]
}

#[test]
fn an_arena_whose_scenery_ends_early_fades_its_sides_to_black() {
    let img = wide(arena(render::EDGE_LIMITED[0]));
    assert_eq!(px(&img, 213, 200), RED, "the 4:3 middle is untouched");
    assert_eq!(px(&img, 53 + 2, 200), RED, "and so are its edges");
    assert_eq!(px(&img, 0, 200), BLACK, "the picture's edges are black");
    let mid = px(&img, 26, 200);
    assert!(mid[0] > 40 && mid[0] < 215, "half way out, half faded: {mid:?}");
}

#[test]
fn other_arenas_keep_their_sides() {
    let img = wide(arena(0x1234));
    assert_eq!(px(&img, 0, 200), RED);
    assert_eq!(px(&img, 26, 200), RED);
}

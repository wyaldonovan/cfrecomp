//! Sharp text: the game's letters, recognised by texture, redrawn from a
//! vector font at the output resolution.
//!
//! The game draws each letter as a textured rectangle (a texture rectangle
//! or two screen-aligned triangles). `glyphs.toml` names the letter each
//! glyph texture shows, by the texture's content hash and the glyph's texel
//! box; matching draws get a texture rasterised from the font at the size
//! they cover on screen, coloured like the original letter, and draw
//! through the game's own combiner and blender as before.

use rsp_gfx::{DrawCmd, TextureRef};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

/// A letter the table knows.
#[derive(Debug, Clone, PartialEq)]
pub struct Glyph {
    pub ch: char,
    /// The glyph's texel box size.
    pub w: u32,
    pub h: u32,
    /// Index into the table's fonts.
    pub font: usize,
}

#[derive(Debug, Clone)]
struct Entry {
    s: f32,
    t: f32,
    glyph: Glyph,
}

/// Texture hash and texel origin to letter.
#[derive(Debug, Clone, Default)]
pub struct GlyphTable {
    entries: HashMap<u64, Vec<Entry>>,
    not_text: HashSet<u64>,
    /// Font names in index order; the first is the default.
    fonts: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    #[serde(default)]
    not_text: Vec<String>,
    #[serde(default)]
    glyph: Vec<RawGlyph>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGlyph {
    texture: String,
    #[serde(default)]
    s: f32,
    #[serde(default)]
    t: f32,
    w: u32,
    h: u32,
    char: String,
    font: Option<String>,
}

fn key(hex: &str) -> Result<u64, String> {
    if hex.len() != 16 {
        return Err(format!("texture {hex:?} is not 16 hex digits"));
    }
    u64::from_str_radix(hex, 16).map_err(|_| format!("texture {hex:?} is not 16 hex digits"))
}

impl GlyphTable {
    pub fn parse(text: &str) -> Result<GlyphTable, String> {
        let raw: RawTable = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut t = GlyphTable { fonts: vec![String::new()], ..Default::default() };
        for k in &raw.not_text {
            t.not_text.insert(key(k)?);
        }
        for g in raw.glyph {
            let mut chars = g.char.chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else {
                return Err(format!("glyph {}: char {:?} is not one character", g.texture, g.char));
            };
            let font = match g.font {
                None => 0,
                Some(f) => match t.fonts.iter().position(|x| *x == f) {
                    Some(i) => i,
                    None => {
                        t.fonts.push(f);
                        t.fonts.len() - 1
                    }
                },
            };
            t.entries.entry(key(&g.texture)?).or_default().push(Entry { s: g.s, t: g.t, glyph: Glyph { ch, w: g.w, h: g.h, font } });
        }
        Ok(t)
    }

    /// The letter drawn from texture `key` with its box at texel (s, t),
    /// within half a texel.
    pub fn lookup(&self, key: u64, s: f32, t: f32) -> Option<&Glyph> {
        self.entries.get(&key)?.iter().find(|e| (e.s - s).abs() < 0.5 && (e.t - t).abs() < 0.5).map(|e| &e.glyph)
    }

    /// A small texture someone looked at and found is not text.
    pub fn is_not_text(&self, key: u64) -> bool {
        self.not_text.contains(&key)
    }

    pub fn knows(&self, key: u64) -> bool {
        self.entries.contains_key(&key) || self.not_text.contains(&key)
    }

    /// Font names by index ("" is the default font).
    pub fn fonts(&self) -> &[String] {
        &self.fonts
    }

    pub fn len(&self) -> usize {
        self.entries.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// One textured rectangle a draw puts on screen: where (native pixels,
/// x0 y0 x1 y1, lower-right exclusive) and the texel at its top-left.
#[derive(Debug, Clone, PartialEq)]
pub struct GlyphBox {
    pub screen: [f32; 4],
    pub s: f32,
    pub t: f32,
}

/// The largest texture, in texels, that counts as a letter.
pub const GLYPH_MAX: u32 = 32;

/// The largest letter texture rasterised, in pixels per side: a bigger
/// letter is drawn from this size, scaled up by the sampler.
pub const GLYPH_RASTER_MAX: u32 = 192;

/// Rasterised letters kept before the cache starts over.
const CACHE_MAX: usize = 2048;

const COPY: u32 = 2;

fn texel(tex: &TextureRef, s: f32, t: f32) -> (f32, f32) {
    (s * tex.s_scale - tex.s_offset, t * tex.t_scale - tex.t_offset)
}

/// The textured, screen-aligned rectangles a draw is made of: a texture
/// rectangle, or triangles that pair up into upright rectangles with the
/// texture unrotated. Anything else gives none.
pub fn glyph_boxes(cmd: &DrawCmd) -> Vec<GlyphBox> {
    match cmd {
        DrawCmd::TexRect { x0, y0, x1, y1, s, t, flip: false, state, .. } => {
            let Some(tex) = &state.tex else { return Vec::new() };
            let copy = (state.other_h >> 20) & 3 == COPY;
            let (x1, y1) = if copy { (x1 + 1.0, y1 + 1.0) } else { (*x1, *y1) };
            if x1 <= *x0 || y1 <= *y0 {
                return Vec::new();
            }
            let (s, t) = texel(tex, *s, *t);
            vec![GlyphBox { screen: [*x0, *y0, x1, y1], s, t }]
        }
        DrawCmd::Tris { verts, state } => {
            let Some(tex) = &state.tex else { return Vec::new() };
            if verts.is_empty() || verts.len() % 6 != 0 {
                return Vec::new();
            }
            let mut out = Vec::new();
            for q in verts.chunks(6) {
                let xs = [q.iter().map(|v| v.x).fold(f32::MAX, f32::min), q.iter().map(|v| v.x).fold(f32::MIN, f32::max)];
                let ys = [q.iter().map(|v| v.y).fold(f32::MAX, f32::min), q.iter().map(|v| v.y).fold(f32::MIN, f32::max)];
                if xs[1] <= xs[0] || ys[1] <= ys[0] {
                    return Vec::new();
                }
                let mut s0 = None;
                let mut t0 = None;
                for v in q {
                    let on_x = (v.x - xs[0]).abs() < 1e-3 || (v.x - xs[1]).abs() < 1e-3;
                    let on_y = (v.y - ys[0]).abs() < 1e-3 || (v.y - ys[1]).abs() < 1e-3;
                    if !on_x || !on_y || (v.w - 1.0).abs() > 1e-3 {
                        return Vec::new();
                    }
                    if (v.x - xs[0]).abs() < 1e-3 {
                        if s0.is_some_and(|s| s != v.s) {
                            return Vec::new();
                        }
                        s0 = Some(v.s);
                    }
                    if (v.y - ys[0]).abs() < 1e-3 {
                        if t0.is_some_and(|t| t != v.t) {
                            return Vec::new();
                        }
                        t0 = Some(v.t);
                    }
                }
                // Texture coordinates follow the edges: the right edge has
                // one s, larger than the left's; the same for t.
                let right: Vec<f32> = q.iter().filter(|v| (v.x - xs[1]).abs() < 1e-3).map(|v| v.s).collect();
                let bottom: Vec<f32> = q.iter().filter(|v| (v.y - ys[1]).abs() < 1e-3).map(|v| v.t).collect();
                let (Some(s0), Some(t0)) = (s0, t0) else { return Vec::new() };
                if right.iter().any(|s| *s != right[0] || *s <= s0) || bottom.iter().any(|t| *t != bottom[0] || *t <= t0) {
                    return Vec::new();
                }
                let (s, t) = texel(tex, s0, t0);
                out.push(GlyphBox { screen: [xs[0], ys[0], xs[1], ys[1]], s, t });
            }
            out
        }
        _ => Vec::new(),
    }
}

/// The fonts the table can name ("" is the default), and how much each is
/// thickened, as a share of the letter height, to match the game's weight.
const FONTS: [(&str, &[u8], f32); 2] = [
    ("", include_bytes!("../fonts/ArchivoBlack-Regular.ttf"), 0.0),
    ("script", include_bytes!("../fonts/Almendra-BoldItalic.ttf"), 0.0),
];

/// What replacement did, for tests and for authoring the table.
#[derive(Debug, Clone, Default)]
pub struct TextStats {
    /// Glyph draws redrawn from the font.
    pub replaced: u64,
    /// Small textures drawn as rectangles that the table neither names nor
    /// lists as not text.
    pub unknown: std::collections::BTreeSet<u64>,
    /// The glyph textures redrawn.
    pub drawn: std::collections::BTreeSet<u64>,
}

/// Redraws known glyphs from the fonts, caching each rasterised letter by
/// texture, texel box and output size.
pub struct TextRenderer {
    table: GlyphTable,
    fonts: Vec<Option<(fontdue::Font, f32)>>,
    cache: HashMap<(u64, i32, i32, u32, u32), Option<TextureRef>>,
    pub stats: TextStats,
}

/// The table shipped with the game.
pub fn default_table() -> GlyphTable {
    GlyphTable::parse(include_str!("../glyphs.toml")).expect("render/glyphs.toml parses")
}

type Rgb = [f32; 3];

fn average(v: &mut dyn Iterator<Item = [u8; 4]>) -> Option<Rgb> {
    let (mut s, mut n) = ([0f32; 3], 0f32);
    for p in v {
        for k in 0..3 {
            s[k] += p[k] as f32;
        }
        n += 1.0;
    }
    (n > 0.0).then(|| s.map(|c| c / n))
}

fn luminance(p: [u8; 4]) -> f32 {
    p[0] as f32 * 0.3 + p[1] as f32 * 0.59 + p[2] as f32 * 0.11
}

impl TextRenderer {
    pub fn new(table: GlyphTable) -> TextRenderer {
        let fonts = table
            .fonts()
            .iter()
            .map(|name| {
                let (_, bytes, bold) = FONTS.iter().find(|(n, _, _)| n == name)?;
                Some((fontdue::Font::from_bytes(*bytes, fontdue::FontSettings::default()).ok()?, *bold))
            })
            .collect();
        TextRenderer { table, fonts, cache: HashMap::new(), stats: TextStats::default() }
    }

    /// The draw with its letters redrawn, one command per letter, or `None`
    /// to draw it as it is.
    pub fn replace(&mut self, cmd: &DrawCmd, scale: u32) -> Option<Vec<DrawCmd>> {
        let state = match cmd {
            DrawCmd::Tris { state, .. } | DrawCmd::TexRect { state, .. } => state,
            _ => return None,
        };
        let tex = state.tex.as_ref()?;
        let boxes = glyph_boxes(cmd);
        if boxes.is_empty() {
            return None;
        }
        let small = tex.width <= GLYPH_MAX && tex.height <= GLYPH_MAX;
        let mut glyphs = Vec::with_capacity(boxes.len());
        for b in &boxes {
            match self.table.lookup(tex.key, b.s, b.t) {
                Some(g) => glyphs.push(g.clone()),
                None => {
                    if small && !self.table.knows(tex.key) {
                        self.stats.unknown.insert(tex.key);
                    }
                    return None;
                }
            }
        }
        let scale = scale.max(1) as f32;
        let mut out = Vec::with_capacity(boxes.len());
        for (i, (b, g)) in boxes.iter().zip(&glyphs).enumerate() {
            let [x0, y0, x1, y1] = b.screen;
            let (mut bw, mut bh) = ((x1 - x0) * scale, (y1 - y0) * scale);
            let big = bw.max(bh) / GLYPH_RASTER_MAX as f32;
            if big > 1.0 {
                (bw, bh) = (bw / big, bh / big);
            }
            let (bw, bh) = (bw.round().max(1.0) as u32, bh.round().max(1.0) as u32);
            let (s0, t0) = (b.s.round() as i32, b.t.round() as i32);
            let key = (tex.key, s0, t0, bw, bh);
            if !self.cache.contains_key(&key) {
                if self.cache.len() >= CACHE_MAX {
                    self.cache.clear();
                }
                let made = self.make(tex, s0, t0, g, bw, bh);
                self.cache.insert(key, made);
            }
            let new_tex = self.cache[&key].clone()?;
            let mut st = state.clone();
            st.tex = Some(new_tex);
            out.push(match cmd {
                DrawCmd::Tris { verts, .. } => {
                    let mut q = verts[i * 6..i * 6 + 6].to_vec();
                    for v in &mut q {
                        v.s = (v.x - x0) / (x1 - x0) * bw as f32;
                        v.t = (v.y - y0) / (y1 - y0) * bh as f32;
                    }
                    DrawCmd::Tris { verts: q, state: st }
                }
                DrawCmd::TexRect { x0: rx0, y0: ry0, x1: rx1, y1: ry1, .. } => {
                    let copy = (state.other_h >> 20) & 3 == COPY;
                    let dsdx = bw as f32 / (x1 - x0) * if copy { 4.0 } else { 1.0 };
                    let dtdy = bh as f32 / (y1 - y0);
                    DrawCmd::TexRect { x0: *rx0, y0: *ry0, x1: *rx1, y1: *ry1, s: 0.0, t: 0.0, dsdx, dtdy, flip: false, state: st }
                }
                _ => unreachable!("only rectangles have glyph boxes"),
            });
        }
        self.stats.replaced += out.len() as u64;
        self.stats.drawn.insert(tex.key);
        Some(out)
    }

    /// Rasterises glyph `g` (texel box at s0, t0 of `orig`) into a bw x bh
    /// texture: the font's letter fitted over the original's ink, coloured
    /// row by row like the original, and outlined when the original is.
    fn make(&self, orig: &TextureRef, s0: i32, t0: i32, g: &Glyph, bw: u32, bh: u32) -> Option<TextureRef> {
        let (font, bold) = self.fonts.get(g.font)?.as_ref()?;
        let (gw, gh) = (g.w as i32, g.h as i32);
        let px = |x: i32, y: i32| -> Option<[u8; 4]> {
            let (tx, ty) = (s0 + x, t0 + y);
            let inside = x >= 0 && y >= 0 && x < gw && y < gh && tx >= 0 && ty >= 0 && tx < orig.width as i32 && ty < orig.height as i32;
            if !inside {
                return None;
            }
            let i = ((ty as u32 * orig.width + tx as u32) * 4) as usize;
            let p = [orig.rgba[i], orig.rgba[i + 1], orig.rgba[i + 2], orig.rgba[i + 3]];
            (p[3] >= 128).then_some(p)
        };
        // The ink, split into its edge and its inside.
        let (mut ix0, mut iy0, mut ix1, mut iy1) = (gw, gh, -1, -1);
        let (mut edge, mut inner) = (Vec::new(), Vec::new());
        for y in 0..gh {
            for x in 0..gw {
                let Some(p) = px(x, y) else { continue };
                (ix0, iy0, ix1, iy1) = (ix0.min(x), iy0.min(y), ix1.max(x), iy1.max(y));
                let on_edge = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| px(x + dx, y + dy).is_none());
                if on_edge {
                    edge.push((y, p));
                } else {
                    inner.push((y, p));
                }
            }
        }
        if ix1 < 0 {
            return None;
        }
        let mean = |v: &[(i32, [u8; 4])]| v.iter().map(|(_, p)| luminance(*p)).sum::<f32>() / v.len().max(1) as f32;
        let outline = !inner.is_empty() && mean(&edge) < 0.6 * mean(&inner);
        let fill_px: Vec<(i32, [u8; 4])> = if outline { inner.clone() } else { edge.iter().chain(&inner).copied().collect() };
        let line_color = average(&mut edge.iter().map(|(_, p)| *p)).unwrap_or([0.0; 3]);
        let any = average(&mut fill_px.iter().map(|(_, p)| *p)).unwrap_or([255.0; 3]);
        let found: Vec<Option<Rgb>> = (0..gh).map(|y| average(&mut fill_px.iter().filter(|(r, _)| *r == y).map(|(_, p)| *p))).collect();
        // Rows without fill take the nearest row that has some.
        let rows: Vec<Rgb> = (0..found.len())
            .map(|y| {
                (0..found.len())
                    .flat_map(|d| [y.checked_add(d), y.checked_sub(d)])
                    .flatten()
                    .find_map(|r| found.get(r).copied().flatten())
                    .unwrap_or(any)
            })
            .collect();
        // Where the ink goes at the output size; an outline takes one texel.
        let (sx, sy) = (bw as f32 / gw as f32, bh as f32 / gh as f32);
        let r = if outline { sx.min(sy).max(1.0) } else { 0.0 };
        let fx0 = ix0 as f32 * sx + r;
        let fy0 = iy0 as f32 * sy + r;
        let fw = ((ix1 + 1 - ix0) as f32 * sx - 2.0 * r).max(1.0);
        let fh = ((iy1 + 1 - iy0) as f32 * sy - 2.0 * r).max(1.0);
        let probe = font.metrics(g.ch, fh);
        if probe.height == 0 || probe.width == 0 {
            return None;
        }
        let (m, cov) = font.rasterize(g.ch, fh * fh / probe.height as f32);
        if m.width == 0 || m.height == 0 {
            return None;
        }
        // The letter stretched over the fill box, bilinear.
        let sample = |u: f32, v: f32| -> f32 {
            let x = (u * m.width as f32 - 0.5).clamp(0.0, (m.width - 1) as f32);
            let y = (v * m.height as f32 - 0.5).clamp(0.0, (m.height - 1) as f32);
            let (xi, yi) = (x as usize, y as usize);
            let (xn, yn) = ((xi + 1).min(m.width - 1), (yi + 1).min(m.height - 1));
            let (fx, fy) = (x - xi as f32, y - yi as f32);
            let c = |a: usize, b: usize| cov[b * m.width + a] as f32 / 255.0;
            (c(xi, yi) * (1.0 - fx) + c(xn, yi) * fx) * (1.0 - fy) + (c(xi, yn) * (1.0 - fx) + c(xn, yn) * fx) * fy
        };
        let (w, h) = (bw as usize, bh as usize);
        let mut fill = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let (u, v) = ((x as f32 + 0.5 - fx0) / fw, (y as f32 + 0.5 - fy0) / fh);
                if (0.0..1.0).contains(&u) && (0.0..1.0).contains(&v) {
                    fill[y * w + x] = sample(u, v);
                }
            }
        }
        if *bold > 0.0 {
            fill = dilate(&fill, w, h, bold * fh);
        }
        let line = if outline { dilate(&fill, w, h, r) } else { fill.clone() };
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            let ty = ((y as f32 + 0.5) / sy - 0.5).clamp(0.0, (gh - 1) as f32);
            let (a, b) = (ty.floor() as usize, (ty.ceil() as usize).min(gh as usize - 1));
            let f = ty - a as f32;
            let row = [0, 1, 2].map(|k| rows[a][k] * (1.0 - f) + rows[b][k] * f);
            for x in 0..w {
                let (fa, la) = (fill[y * w + x], line[y * w + x]);
                let alpha = fa.max(la);
                if alpha <= 0.0 {
                    continue;
                }
                let t = fa / alpha;
                let i = (y * w + x) * 4;
                for k in 0..3 {
                    rgba[i + k] = (line_color[k] * (1.0 - t) + row[k] * t).round() as u8;
                }
                rgba[i + 3] = (alpha * 255.0).round() as u8;
            }
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&(orig.key, s0, t0, bw, bh, g.ch), &mut hasher);
        Some(TextureRef {
            key: std::hash::Hasher::finish(&hasher) | 1 << 63,
            width: bw,
            height: bh,
            rgba: std::sync::Arc::new(rgba),
            clamp_s: true,
            clamp_t: true,
            mirror_s: false,
            mirror_t: false,
            s_offset: 0.0,
            t_offset: 0.0,
            s_scale: 1.0,
            t_scale: 1.0,
        })
    }
}

/// The coverage grown by `r` pixels in every direction (the outline): a
/// maximum over a square, in two passes.
fn dilate(src: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
    let ri = r.round().max(0.0) as usize;
    let mut rows = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (x.saturating_sub(ri), (x + ri).min(w - 1));
            rows[y * w + x] = src[y * w + a..=y * w + b].iter().copied().fold(0.0, f32::max);
        }
    }
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        let (a, b) = (y.saturating_sub(ri), (y + ri).min(h - 1));
        for x in 0..w {
            out[y * w + x] = (a..=b).map(|yy| rows[yy * w + x]).fold(0.0, f32::max);
        }
    }
    out
}

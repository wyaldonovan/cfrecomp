// N64 RDP color combiner, one or two cycles, plus copy and fill modes.

struct Params {
    csel0: vec4<u32>,
    asel0: vec4<u32>,
    csel1: vec4<u32>,
    asel1: vec4<u32>,
    prim: vec4<f32>,
    env: vec4<f32>,
    fill: vec4<f32>,
    blend: vec4<f32>,
    mode: vec4<u32>,
    misc: vec4<f32>,
};

@group(0) @binding(0) var<uniform> p: Params;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var smp: sampler;

struct VIn {
    @location(0) pos: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs(v: VIn) -> VOut {
    var o: VOut;
    o.pos = v.pos;
    o.uv = v.uv;
    o.color = v.color;
    return o;
}

// Color inputs. `k` is which slot (a, b, c or d) the selector is for.
fn color_in(k: u32, i: u32, comb: vec4<f32>, t: vec4<f32>, sh: vec4<f32>) -> vec3<f32> {
    if (i == 0u) { return comb.rgb; }
    if (i == 1u || i == 2u) { return t.rgb; }
    if (i == 3u) { return p.prim.rgb; }
    if (i == 4u) { return sh.rgb; }
    if (i == 5u) { return p.env.rgb; }
    if (k == 0u && i == 6u) { return vec3<f32>(1.0); }
    if (k == 3u && i == 6u) { return vec3<f32>(1.0); }
    if (k == 2u) {
        if (i == 7u) { return vec3<f32>(comb.a); }
        if (i == 8u || i == 9u) { return vec3<f32>(t.a); }
        if (i == 10u) { return vec3<f32>(p.prim.a); }
        if (i == 11u) { return vec3<f32>(sh.a); }
        if (i == 12u) { return vec3<f32>(p.env.a); }
        if (i == 14u) { return vec3<f32>(p.misc.x); }
    }
    return vec3<f32>(0.0);
}

fn alpha_in(k: u32, i: u32, comb: vec4<f32>, t: vec4<f32>, sh: vec4<f32>) -> f32 {
    if (k == 2u) {
        if (i == 0u) { return 0.0; } // LOD fraction
        if (i == 6u) { return p.misc.x; }
    } else {
        if (i == 0u) { return comb.a; }
        if (i == 6u) { return 1.0; }
    }
    if (i == 1u || i == 2u) { return t.a; }
    if (i == 3u) { return p.prim.a; }
    if (i == 4u) { return sh.a; }
    if (i == 5u) { return p.env.a; }
    return 0.0;
}

fn cycle(cs: vec4<u32>, as_: vec4<u32>, comb: vec4<f32>, t: vec4<f32>, sh: vec4<f32>) -> vec4<f32> {
    let rgb = (color_in(0u, cs.x, comb, t, sh) - color_in(1u, cs.y, comb, t, sh)) * color_in(2u, cs.z, comb, t, sh)
        + color_in(3u, cs.w, comb, t, sh);
    let a = (alpha_in(0u, as_.x, comb, t, sh) - alpha_in(1u, as_.y, comb, t, sh)) * alpha_in(2u, as_.z, comb, t, sh)
        + alpha_in(3u, as_.w, comb, t, sh);
    return clamp(vec4<f32>(rgb, a), vec4<f32>(0.0), vec4<f32>(1.0));
}

@fragment
fn fs(i: VOut) -> @location(0) vec4<f32> {
    var t = vec4<f32>(0.0);
    if (p.mode.z == 1u) {
        t = textureSampleLevel(tex, smp, i.uv, 0.0);
    }
    var c: vec4<f32>;
    if (p.mode.w == 1u) {
        c = p.fill;
    } else if (p.mode.x == 2u) {
        c = t;
    } else {
        c = cycle(p.csel0, p.asel0, vec4<f32>(0.0), t, i.color);
        if (p.mode.x == 1u) {
            c = cycle(p.csel1, p.asel1, c, t, i.color);
        }
    }
    if (p.mode.y == 1u && c.a < p.blend.a) {
        discard;
    }
    if (p.mode.y == 2u && c.a < 0.5) {
        discard;
    }
    return c;
}

// Presenting: a full-screen triangle sampling a rectangle of the source.
struct Blit {
    rect: vec4<f32>, // u0, v0, u1, v1
    // x: the width (in u) of each side band faded towards black at the
    // picture's edges; 0 for none.
    fade: vec4<f32>,
};

@group(0) @binding(0) var<uniform> b: Blit;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var src_smp: sampler;

struct BOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn blit_vs(@builtin(vertex_index) idx: u32) -> BOut {
    let xy = vec2<f32>(f32((idx << 1u) & 2u), f32(idx & 2u));
    var o: BOut;
    o.pos = vec4<f32>(xy.x * 2.0 - 1.0, 1.0 - xy.y * 2.0, 0.0, 1.0);
    // xy runs 0..2, so the screen edge (xy = 1) lands on the rectangle's far edge.
    o.uv = vec2<f32>(b.rect.x + (b.rect.z - b.rect.x) * xy.x, b.rect.y + (b.rect.w - b.rect.y) * xy.y);
    return o;
}

@fragment
fn blit_fs(i: BOut) -> @location(0) vec4<f32> {
    let c = textureSampleLevel(src, src_smp, i.uv, 0.0).rgb;
    var k = 1.0;
    if (b.fade.x > 0.0) {
        k = smoothstep(0.0, b.fade.x, min(i.uv.x, 1.0 - i.uv.x));
    }
    return vec4<f32>(c * k, 1.0);
}

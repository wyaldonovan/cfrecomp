//! Draws the RSP replacement's draw lists with wgpu, at any internal
//! resolution, and presents the framebuffer the VI shows.
//!
//! Each color image address the game draws into gets its own render target
//! at `scale` times native size. The target the VI origin points into is
//! presented; when none does, the framebuffer bytes from RDRAM are shown,
//! as the VI would scan them out.

mod combiner;

pub mod text;

use bytemuck::{Pod, Zeroable};
use combiner::*;
use n64types::ViSnapshot;
use rsp_gfx::{DrawCmd, DrawList, RenderState, TextureRef};
use std::collections::HashMap;
use std::num::NonZeroU64;

const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const PARAM_STRIDE: u64 = 256;
const MAX_TEXTURES: usize = 1024;
/// The size the VI shows: the game draws 320x240.
pub const NATIVE: (u32, u32) = (320, 240);

/// Arenas whose scenery ends inside the wide view when the camera is at one
/// end (the game's own 4:3 picture already shows black there, the wide one
/// more of it), known by textures only their scenery uses: the cave, the
/// Fiery Furnace and Santa's Toy Factory. In these the wide picture's side
/// bands fade to black towards its edges, so the void reads as shadow.
/// Keys are [`rsp_gfx::TextureRef::key`]: hashes of decoded texels, the
/// same on every machine.
pub const EDGE_LIMITED: &[u64] = &[
    // The cave.
    0x220340FF511D5509,
    0x226E25085BE21BBF,
    0x42D86E7043AA2A87,
    0xA3E38CD0D108CE7C,
    0xDCFEC80620AA2AC2,
    0xF7F79912ECE971B7,
    // The Fiery Furnace.
    0x0BB16869A40300F8,
    0x0C9433C9BD9294E4,
    0x3A07B1CFBC702D7B,
    0x3C8F8749C482FE07,
    0x4976B181374800FF,
    0x66384489F789926C,
    // Santa's Toy Factory.
    0x08D5AABC0B6260D3,
    0x18D264E044893317,
    0x19A0168CD05A84C3,
    0x1A9C49348A0A92A4,
    0x22935C9D7C32B7E4,
    0x28F891D414BA5BB1,
];

/// The HUD strip [`Hud::Edges`] moves: the top part of the picture, as a
/// share of its height (the fight HUD ends at row 63 of 240, "YOU WIN!"
/// reaches row 90).
const HUD_STRIP: f32 = 0.3;

/// Most internal resolution the renderer uses: 8x is 2560x1920.
pub const MAX_SCALE: u32 = 8;

/// How textures are sampled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Filter {
    /// The game's own choice per texture.
    #[default]
    Game,
    /// Always nearest texel: hard edges at any resolution.
    Sharp,
    /// Always bilinear.
    Smooth,
}

/// The shape of the picture the renderer makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Aspect {
    /// The game's own 4:3.
    #[default]
    Native,
    /// 16:9: perspective geometry is drawn through a wider view (the same
    /// height, more of each side: "Hor+"), screen-space 2D stays at its 4:3
    /// place in the centre, full-width fills and tiled backdrops reach the
    /// edges. Rendering only: the game runs exactly as it does in 4:3.
    Wide,
}

/// Where corner HUD pieces go in a wide picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Hud {
    /// Where the game put them, in the 4:3 middle.
    #[default]
    Centre,
    /// In frames with 3D in them, 2D wholly in the left (right) part of the
    /// 4:3 picture moves to the left (right) edge.
    Edges,
}

impl Aspect {
    /// Width over height.
    pub fn ratio(self) -> f32 {
        match self {
            Aspect::Native => 4.0 / 3.0,
            Aspect::Wide => 16.0 / 9.0,
        }
    }

    /// The picture size at `scale` times native height (the width rounded
    /// down, as [`viewport_for`] fits it).
    pub fn output(self, scale: u32) -> (u32, u32) {
        let h = NATIVE.1 * scale.max(1);
        let (n, d) = match self {
            Aspect::Native => (4, 3),
            Aspect::Wide => (16, 9),
        };
        (h * n / d, h)
    }
}

/// Where the picture goes in a window: x, y, width, height. 4:3 and centred
/// unless `stretch`; `None` when nothing fits (a minimised or sliver window).
pub fn viewport(window: (u32, u32), stretch: bool) -> Option<(u32, u32, u32, u32)> {
    viewport_for(window, stretch, Aspect::Native)
}

/// [`viewport`] for a picture of `aspect`.
pub fn viewport_for(window: (u32, u32), stretch: bool, aspect: Aspect) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = window;
    let (n, d) = match aspect {
        Aspect::Native => (4u64, 3u64),
        Aspect::Wide => (16, 9),
    };
    let (vw, vh) = if stretch {
        (w, h)
    } else if h as u64 * n / d <= w as u64 {
        // Full height when its width (rounded down) fits.
        ((h as u64 * n / d) as u32, h)
    } else {
        (w, (w as u64 * d / n) as u32)
    };
    if vw == 0 || vh == 0 {
        return None;
    }
    Some(((w - vw) / 2, (h - vh) / 2, vw, vh))
}

/// The internal scale: `fixed` (clamped to 1..=8), or with `None` the
/// smallest scale whose picture covers the window's 4:3 viewport.
pub fn internal_scale(fixed: Option<u32>, window: (u32, u32)) -> u32 {
    match fixed {
        Some(k) => k.clamp(1, MAX_SCALE),
        None => match viewport(window, false) {
            None => 1,
            Some((_, _, vw, vh)) => vw.div_ceil(NATIVE.0).max(vh.div_ceil(NATIVE.1)).clamp(1, MAX_SCALE),
        },
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vert {
    pos: [f32; 4],
    uv: [f32; 2],
    color: [f32; 4],
}

struct Target {
    addr: u32,
    /// Native size and bytes per pixel.
    width: u32,
    height: u32,
    bpp: u32,
    size: u8,
    /// Extra native columns on each side (0 unless wide), and the whole
    /// width with them.
    margin: f32,
    full_w: f32,
    view: wgpu::TextureView,
    depth: wgpu::TextureView,
    fresh: bool,
    clear_depth: bool,
}

struct CachedTex {
    bind: wgpu::BindGroup,
    used: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PipeKey {
    blend: bool,
    z_test: bool,
    z_write: bool,
}

/// How a command's x coordinates map into a (possibly wider) target.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    /// Moved right by this many native columns.
    Shift(f32),
    /// Corners on the 4:3 picture's left and right edges move out to the
    /// wide target's edges; everything else is centred. A whole-screen fill
    /// or fade fills the target, and a mask with a hole (an iris wipe) keeps
    /// its hole round while its outside reaches the edges.
    Stretch,
}

impl Place {
    fn x(self, t: &Target, x: f32) -> f32 {
        match self {
            Place::Shift(d) => x + d,
            Place::Stretch => {
                if x <= 0.5 {
                    0.0
                } else if x >= t.width as f32 - 0.5 {
                    t.full_w
                } else {
                    x + t.margin
                }
            }
        }
    }
}

enum Op {
    /// `scissor` in target columns and rows at native scale.
    Draw { target: usize, pipe: PipeKey, param: u32, tex: Option<(u64, u8)>, first: u32, count: u32, scissor: [f32; 4] },
    ClearDepth,
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    scale: u32,
    shader: wgpu::ShaderModule,
    tex_layout: wgpu::BindGroupLayout,
    blit_layout: wgpu::BindGroupLayout,
    pipe_layout: wgpu::PipelineLayout,
    blit_pipe_layout: wgpu::PipelineLayout,
    pipelines: HashMap<PipeKey, wgpu::RenderPipeline>,
    blit_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    targets: Vec<Target>,
    textures: HashMap<(u64, u8), CachedTex>,
    samplers: HashMap<u8, wgpu::Sampler>,
    blit_sampler: wgpu::Sampler,
    white: Option<wgpu::BindGroup>,
    param_layout: wgpu::BindGroupLayout,
    param_buf: wgpu::Buffer,
    param_bind: wgpu::BindGroup,
    vbuf: wgpu::Buffer,
    blit_buf: wgpu::Buffer,
    fb_tex: Option<(wgpu::Texture, wgpu::TextureView, u32, u32)>,
    frame_no: u64,
    filter: Filter,
    stretch: bool,
    aspect: Aspect,
    hud: Hud,
    /// This frame drew perspective geometry (for [`Hud::Edges`]).
    frame_has_3d: bool,
    /// This frame is in an arena whose scenery ends inside the wide view
    /// (see [`EDGE_LIMITED`]): the side bands fade to black.
    fade_sides: bool,
    text: text::TextRenderer,
    text_on: bool,
}

fn sampler_flags(t: &TextureRef, linear: bool) -> u8 {
    let mode = |clamp: bool, mirror: bool| if clamp { 0 } else if mirror { 2 } else { 1 };
    (linear as u8) | (mode(t.clamp_s, t.mirror_s) << 1) | (mode(t.clamp_t, t.mirror_t) << 3)
}

fn texture_desc(label: &str, w: u32, h: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::TextureDescriptor<'_> {
    wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    }
}

impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, scale: u32) -> Renderer {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("n64 combiner"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let param_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("params"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: NonZeroU64::new(std::mem::size_of::<Params>() as u64),
                },
                count: None,
            }],
        });
        let tex_entries = |first: u32| {
            [
                wgpu::BindGroupLayoutEntry {
                    binding: first,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: first + 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ]
        };
        let tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture"),
            entries: &tex_entries(0),
        });
        let [t1, t2] = tex_entries(1);
        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blit"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(32),
                    },
                    count: None,
                },
                t1,
                t2,
            ],
        });
        let pipe_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("draw"),
            bind_group_layouts: &[&param_layout, &tex_layout],
            push_constant_ranges: &[],
        });
        let blit_pipe_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("blit"),
            bind_group_layouts: &[&blit_layout],
            push_constant_ranges: &[],
        });
        let blit_sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
        let param_buf = Self::make_param_buf(device, 1024);
        let param_bind = Self::make_param_bind(device, &param_layout, &param_buf);
        let vbuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vertices"),
            size: 1 << 20,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let blit_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("blit rect"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut r = Renderer {
            device: device.clone(),
            queue: queue.clone(),
            scale: scale.max(1),
            shader,
            tex_layout,
            blit_layout,
            pipe_layout,
            blit_pipe_layout,
            pipelines: HashMap::new(),
            blit_pipelines: HashMap::new(),
            targets: Vec::new(),
            textures: HashMap::new(),
            samplers: HashMap::new(),
            blit_sampler,
            white: None,
            param_layout,
            param_buf,
            param_bind,
            vbuf,
            blit_buf,
            fb_tex: None,
            frame_no: 0,
            filter: Filter::Game,
            stretch: false,
            aspect: Aspect::Native,
            hud: Hud::Centre,
            frame_has_3d: false,
            fade_sides: false,
            text: text::TextRenderer::new(text::default_table()),
            text_on: false,
        };
        r.white = Some(r.upload_bind(&[255, 255, 255, 255], 1, 1, 0));
        r
    }

    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// Overrides the game's texture filtering.
    pub fn set_filter(&mut self, f: Filter) {
        self.filter = f;
    }

    /// Redraws the game's letters from a vector font (see `text`).
    pub fn set_text_replacement(&mut self, on: bool) {
        self.text_on = on;
    }

    /// Uses another glyph table than the shipped one.
    pub fn set_glyph_table(&mut self, table: text::GlyphTable) {
        self.text = text::TextRenderer::new(table);
    }

    /// What text replacement has done since the last `take_text_stats`.
    pub fn take_text_stats(&mut self) -> text::TextStats {
        std::mem::take(&mut self.text.stats)
    }

    /// Fills the whole output instead of a centred 4:3 picture.
    pub fn set_stretch(&mut self, stretch: bool) {
        self.stretch = stretch;
    }

    /// Changes the picture's shape; render targets are rebuilt.
    pub fn set_aspect(&mut self, aspect: Aspect) {
        if aspect != self.aspect {
            self.aspect = aspect;
            self.targets.clear();
        }
    }

    pub fn aspect(&self) -> Aspect {
        self.aspect
    }

    /// Where corner HUD goes in a wide picture.
    pub fn set_hud(&mut self, hud: Hud) {
        self.hud = hud;
    }

    /// Changes the internal resolution; render targets are rebuilt.
    pub fn set_scale(&mut self, scale: u32) {
        if scale.max(1) != self.scale {
            self.scale = scale.max(1);
            self.targets.clear();
        }
    }

    fn make_param_buf(device: &wgpu::Device, count: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("params"),
            size: count * PARAM_STRIDE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn make_param_bind(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, buf: &wgpu::Buffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("params"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: buf,
                    offset: 0,
                    size: NonZeroU64::new(std::mem::size_of::<Params>() as u64),
                }),
            }],
        })
    }

    fn sampler(&mut self, flags: u8) -> wgpu::Sampler {
        let device = &self.device;
        self.samplers
            .entry(flags)
            .or_insert_with(|| {
                let addr = |m: u8| match m {
                    0 => wgpu::AddressMode::ClampToEdge,
                    2 => wgpu::AddressMode::MirrorRepeat,
                    _ => wgpu::AddressMode::Repeat,
                };
                let filter = if flags & 1 != 0 { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest };
                device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("n64 tile"),
                    address_mode_u: addr((flags >> 1) & 3),
                    address_mode_v: addr((flags >> 3) & 3),
                    mag_filter: filter,
                    min_filter: filter,
                    ..Default::default()
                })
            })
            .clone()
    }

    fn upload_bind(&mut self, rgba: &[u8], w: u32, h: u32, flags: u8) -> wgpu::BindGroup {
        let tex = self.device.create_texture(&texture_desc(
            "n64 texture",
            w,
            h,
            TARGET_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        ));
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            rgba,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let view = tex.create_view(&Default::default());
        let sampler = self.sampler(flags);
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("n64 texture"),
            layout: &self.tex_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        })
    }

    /// Makes sure a texture is on the GPU; returns its cache key.
    fn texture(&mut self, t: &TextureRef, linear: bool) -> (u64, u8) {
        let k = (t.key, sampler_flags(t, linear));
        let now = self.frame_no;
        if let Some(c) = self.textures.get_mut(&k) {
            c.used = now;
            return k;
        }
        if self.textures.len() >= MAX_TEXTURES {
            if let Some(oldest) = self.textures.iter().min_by_key(|(_, c)| c.used).map(|(k, _)| *k) {
                self.textures.remove(&oldest);
            }
        }
        let bind = self.upload_bind(&t.rgba, t.width.max(1), t.height.max(1), k.1);
        self.textures.insert(k, CachedTex { bind, used: now });
        k
    }

    fn target_for(&mut self, addr: u32, width: u32, size: u8) -> usize {
        let width = width.clamp(1, 1024);
        if let Some(i) = self.targets.iter().position(|t| t.addr == addr && t.width == width && t.size == size) {
            return i;
        }
        self.targets.retain(|t| t.addr != addr);
        let height = (width * 3 / 4).max(1);
        // Only the screen-sized images widen; anything smaller is drawn
        // as the game drew it.
        // The wide target is exactly the wide picture's pixels, so presenting
        // it does not resample.
        let pw = if self.aspect == Aspect::Wide && width >= NATIVE.0 {
            height * self.scale * 16 / 9
        } else {
            width * self.scale
        };
        let full_w = pw as f32 / self.scale as f32;
        let margin = (full_w - width as f32) / 2.0;
        let ph = height * self.scale;
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let color = self.device.create_texture(&texture_desc("framebuffer", pw, ph, TARGET_FORMAT, usage));
        let depth = self.device.create_texture(&texture_desc("depth", pw, ph, DEPTH_FORMAT, usage));
        self.targets.push(Target {
            addr,
            width,
            height,
            bpp: if size == 3 { 4 } else { 2 },
            size,
            margin,
            full_w,
            view: color.create_view(&Default::default()),
            depth: depth.create_view(&Default::default()),
            fresh: true,
            clear_depth: true,
        });
        self.targets.len() - 1
    }

    fn pipeline(&mut self, k: PipeKey) {
        if self.pipelines.contains_key(&k) {
            return;
        }
        let p = self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("n64 draw"),
            layout: Some(&self.pipe_layout),
            vertex: wgpu::VertexState {
                module: &self.shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vert>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x2, 2 => Float32x4],
                }],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: k.z_write,
                depth_compare: if k.z_test { wgpu::CompareFunction::LessEqual } else { wgpu::CompareFunction::Always },
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &self.shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: k.blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache: None,
        });
        self.pipelines.insert(k, p);
    }

    fn blit_pipeline(&mut self, format: wgpu::TextureFormat) {
        if self.blit_pipelines.contains_key(&format) {
            return;
        }
        let p = self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("present"),
            layout: Some(&self.blit_pipe_layout),
            vertex: wgpu::VertexState {
                module: &self.shader,
                entry_point: Some("blit_vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &self.shader,
                entry_point: Some("blit_fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview: None,
            cache: None,
        });
        self.blit_pipelines.insert(format, p);
    }

    /// `x` in target columns (after [`Place`]).
    fn vert(t: &Target, x: f32, y: f32, z: f32, w: f32, uv: [f32; 2], color: [f32; 4]) -> Vert {
        let nx = x / t.full_w * 2.0 - 1.0;
        let ny = 1.0 - y / t.height as f32 * 2.0;
        Vert { pos: [nx * w, ny * w, z * w, w], uv, color }
    }

    fn uv(tex: Option<&TextureRef>, s: f32, t: f32) -> [f32; 2] {
        match tex {
            Some(x) => [
                (s * x.s_scale - x.s_offset) / x.width.max(1) as f32,
                (t * x.t_scale - x.t_offset) / x.height.max(1) as f32,
            ],
            None => [0.0, 0.0],
        }
    }

    fn quad(out: &mut Vec<Vert>, t: &Target, (x0, y0, x1, y1): (f32, f32, f32, f32), z: f32, uvs: [[f32; 2]; 4]) {
        let c = [0.0; 4];
        let v = [
            Self::vert(t, x0, y0, z, 1.0, uvs[0], c),
            Self::vert(t, x1, y0, z, 1.0, uvs[1], c),
            Self::vert(t, x0, y1, z, 1.0, uvs[2], c),
            Self::vert(t, x1, y1, z, 1.0, uvs[3], c),
        ];
        out.extend([v[0], v[1], v[2], v[2], v[1], v[3]]);
    }

    /// Draws every list into its framebuffers, then presents what the VI
    /// shows into `out`, letterboxed 4:3 into `out_size`. `fb` is the RDRAM
    /// framebuffer at the VI origin, shown when no list drew there.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_frame(
        &mut self,
        lists: &[DrawList],
        vi: &ViSnapshot,
        fb: &[u8],
        encoder: &mut wgpu::CommandEncoder,
        out: &wgpu::TextureView,
        out_format: wgpu::TextureFormat,
        out_size: (u32, u32),
    ) {
        self.frame_no += 1;
        self.frame_has_3d = lists
            .iter()
            .flat_map(|l| &l.cmds)
            .any(|c| matches!(c, DrawCmd::Tris { state, .. } if state.persp));
        self.fade_sides = self.aspect == Aspect::Wide
            && lists.iter().flat_map(|l| &l.cmds).any(|c| {
                matches!(c, DrawCmd::Tris { state, .. }
                    if state.persp && state.tex.as_ref().is_some_and(|t| EDGE_LIMITED.contains(&t.key)))
            });
        let mut verts: Vec<Vert> = Vec::new();
        let mut params: Vec<Params> = Vec::new();
        let mut ops: Vec<Op> = Vec::new();
        let mut cur: Option<usize> = None;
        // Where the sides fade, the HUD stays in the middle, clear of them.
        let anchors = if self.aspect == Aspect::Wide && self.hud == Hud::Edges && self.frame_has_3d && !self.fade_sides {
            hud_anchors(lists)
        } else {
            Vec::new()
        };
        for (li, l) in lists.iter().enumerate() {
            if cur.is_none() && l.color_image != 0 {
                cur = Some(self.target_for(l.color_image, l.width.max(1), 2));
            }
            for (ci, c) in l.cmds.iter().enumerate() {
                if let DrawCmd::SetColorImage { addr, width, size, .. } = c {
                    cur = Some(self.target_for(*addr, *width, *size));
                    continue;
                }
                let Some(ti) = cur else { continue };
                let a: &[Anchor] = anchors.get(li).and_then(|l| l.get(ci)).map(Vec::as_slice).unwrap_or(&[]);
                if self.text_on {
                    if let Some(letters) = self.text.replace(c, self.scale) {
                        for l in &letters {
                            self.build(l, ti, &a[..a.len().min(1)], &mut verts, &mut params, &mut ops);
                        }
                        continue;
                    }
                }
                self.build(c, ti, a, &mut verts, &mut params, &mut ops);
            }
        }
        self.encode(encoder, &verts, &params, &ops);
        self.present(vi, fb, encoder, out, out_format, out_size);
    }

    /// `anchors`: where [`Hud::Edges`] puts each triangle (or the rectangle)
    /// of `c`; empty when it stays where [`Self::place`] puts it.
    fn build(&mut self, c: &DrawCmd, ti: usize, anchors: &[Anchor], verts: &mut Vec<Vert>, params: &mut Vec<Params>, ops: &mut Vec<Op>) {
        let state: &RenderState = match c {
            DrawCmd::Tris { state, .. } | DrawCmd::TexRect { state, .. } | DrawCmd::FillRect { state, .. } => state,
            DrawCmd::SetColorImage { .. } => return,
        };
        let m = mode(state);
        if let DrawCmd::FillRect { .. } = c {
            if state.z_image != 0 && self.targets[ti].addr == state.z_image {
                ops.push(Op::ClearDepth);
                return;
            }
        }
        let tex = match c {
            DrawCmd::FillRect { .. } => None,
            _ => state.tex.as_ref(),
        };
        let linear = match self.filter {
            Filter::Game => m.linear,
            Filter::Sharp => false,
            Filter::Smooth => true,
        };
        let tex_key = tex.map(|t| self.texture(t, linear));
        let first = verts.len() as u32;
        let base = self.place(c, ti);
        let t = &self.targets[ti];
        let anchored = t.margin > 0.0 && !anchors.is_empty() && base != Place::Stretch;
        let to_place = |a: Anchor| match a {
            Anchor::Left => Place::Shift(0.0),
            Anchor::Centre => Place::Shift(t.margin),
            Anchor::Right => Place::Shift(2.0 * t.margin),
        };
        let place = if anchored { to_place(anchors[0]) } else { base };
        let prim_z = if m.z_prim { ((state.prim >> 16) & 0x7FFF) as f32 / 32767.0 } else { 0.0 };
        let mut solid = None;
        match c {
            DrawCmd::Tris { verts: vs, .. } => {
                // A batch of 2D triangles can hold both players' HUD:
                // each triangle has its own anchor.
                for (i, tri) in vs.chunks(3).enumerate() {
                    let place = if anchored { anchors.get(i).map(|a| to_place(*a)).unwrap_or(place) } else { place };
                    for v in tri {
                        let rgba = v.rgba.map(|c| c as f32 / 255.0);
                        let z = if m.z_prim { prim_z } else { v.z };
                        verts.push(Self::vert(t, place.x(t, v.x), v.y, z, v.w.max(1e-5), Self::uv(tex, v.s, v.t), rgba));
                    }
                }
            }
            DrawCmd::TexRect { x0, y0, x1, y1, s, t: tt, dsdx, dtdy, flip, .. } => {
                let (mut x1, mut y1, mut dsdx) = (*x1, *y1, *dsdx);
                if m.cycle >= CYCLE_COPY {
                    x1 += 1.0;
                    y1 += 1.0;
                }
                if m.cycle == CYCLE_COPY {
                    dsdx /= 4.0;
                }
                let (w, h) = (x1 - x0, y1 - y0);
                let (mut s0, t0) = (*s, *tt);
                let (mut x0, mut x1) = (place.x(t, *x0), place.x(t, x1));
                // A tiled backdrop across the whole picture: draw more tiles.
                if place == Place::Stretch {
                    s0 -= t.margin * dsdx;
                    x0 = 0.0;
                    x1 = t.full_w;
                }
                let w = if place == Place::Stretch { x1 - x0 } else { w };
                let uvs = if *flip {
                    [
                        Self::uv(tex, s0, t0),
                        Self::uv(tex, s0, t0 + w * dtdy),
                        Self::uv(tex, s0 + h * dsdx, t0),
                        Self::uv(tex, s0 + h * dsdx, t0 + w * dtdy),
                    ]
                } else {
                    [
                        Self::uv(tex, s0, t0),
                        Self::uv(tex, s0 + w * dsdx, t0),
                        Self::uv(tex, s0, t0 + h * dtdy),
                        Self::uv(tex, s0 + w * dsdx, t0 + h * dtdy),
                    ]
                };
                Self::quad(verts, t, (x0, *y0, x1, y1), prim_z, uvs);
            }
            DrawCmd::FillRect { x0, y0, x1, y1, color, .. } => {
                let (mut x1, mut y1) = (*x1 as f32, *y1 as f32);
                if m.cycle >= CYCLE_COPY {
                    x1 += 1.0;
                    y1 += 1.0;
                }
                if x1 <= *x0 as f32 || y1 <= *y0 as f32 {
                    return; // upside down or empty: the RDP draws nothing
                }
                if m.cycle == CYCLE_FILL {
                    solid = Some(fill_color(*color, t.size));
                }
                let (x0, x1) = (place.x(t, *x0 as f32), place.x(t, x1));
                Self::quad(verts, t, (x0, *y0 as f32, x1, y1), prim_z, [[0.0; 2]; 4]);
            }
            DrawCmd::SetColorImage { .. } => {}
        }
        let count = verts.len() as u32 - first;
        if count == 0 {
            return;
        }
        let pipe = PipeKey { blend: m.blend, z_test: m.z_test, z_write: m.z_write };
        self.pipeline(pipe);
        params.push(combiner::params(state, &m, tex.is_some(), solid));
        let t = &self.targets[ti];
        let sc = state.scissor.map(|v| v as f32);
        let world = matches!(c, DrawCmd::Tris { state, .. } if state.persp) || place == Place::Stretch;
        let scissor = if t.margin > 0.0 && ((world && sc[0] <= 0.0 && sc[2] >= t.width as f32) || anchored) {
            // The game's whole-screen scissor, for the world and the
            // backdrops: the whole wide target. 2D stays cut at the 4:3
            // edges, so things the game parks or slides in just off screen
            // stay hidden.
            [0.0, sc[1], t.full_w, sc[3]]
        } else {
            [place.x(t, sc[0]), sc[1], place.x(t, sc[2]), sc[3]]
        };
        ops.push(Op::Draw { target: ti, pipe, param: params.len() as u32 - 1, tex: tex_key, first, count, scissor });
    }

    /// How command `c` lands in target `ti`.
    fn place(&self, c: &DrawCmd, ti: usize) -> Place {
        let t = &self.targets[ti];
        if t.margin <= 0.0 {
            return Place::Shift(0.0);
        }
        let centre = Place::Shift(t.margin);
        let w = t.width as f32;
        let full = |x0: f32, x1: f32| x0 <= 0.5 && x1 >= w - 1.5;
        match c {
            // World geometry: the wider view shows what lies past the 4:3
            // edges (the clipper keeps a guard band of several screens).
            DrawCmd::Tris { state, .. } if state.persp => centre,
            DrawCmd::Tris { verts, state } => {
                let (lo, hi) = verts.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v.x), hi.max(v.x)));
                // A whole-screen backdrop: a flat or gradient fill, or a tiny
                // texture blown up over it (a colour ramp), stretches to the
                // edges; a picture keeps its shape in the middle.
                let blown_up = state.tex.as_ref().is_none_or(|t| hi - lo >= 8.0 * t.width as f32);
                if full(lo, hi) && blown_up {
                    Place::Stretch
                } else {
                    centre
                }
            }
            DrawCmd::FillRect { x0, x1, .. } => {
                if full(*x0 as f32, *x1 as f32) {
                    Place::Stretch
                } else {
                    centre
                }
            }
            DrawCmd::TexRect { x0, x1, flip, state, .. } => {
                let tiles = state.tex.as_ref().is_some_and(|x| !x.clamp_s);
                if full(*x0, *x1) && tiles && !*flip {
                    Place::Stretch
                } else {
                    centre
                }
            }
            DrawCmd::SetColorImage { .. } => centre,
        }
    }

    fn encode(&mut self, encoder: &mut wgpu::CommandEncoder, verts: &[Vert], params: &[Params], ops: &[Op]) {
        if !verts.is_empty() {
            let bytes: &[u8] = bytemuck::cast_slice(verts);
            if bytes.len() as u64 > self.vbuf.size() {
                self.vbuf = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("vertices"),
                    size: (bytes.len() as u64).next_power_of_two(),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            }
            self.queue.write_buffer(&self.vbuf, 0, bytes);
        }
        if !params.is_empty() {
            let need = params.len() as u64 * PARAM_STRIDE;
            if need > self.param_buf.size() {
                self.param_buf = Self::make_param_buf(&self.device, (params.len() as u64).next_power_of_two());
                self.param_bind = Self::make_param_bind(&self.device, &self.param_layout, &self.param_buf);
            }
            let mut data = vec![0u8; need as usize];
            for (i, p) in params.iter().enumerate() {
                let b = bytemuck::bytes_of(p);
                let at = i * PARAM_STRIDE as usize;
                data[at..at + b.len()].copy_from_slice(b);
            }
            self.queue.write_buffer(&self.param_buf, 0, &data);
        }
        let scale = self.scale;
        let mut i = 0;
        while i < ops.len() {
            let ti = match ops[i] {
                Op::ClearDepth => {
                    for t in &mut self.targets {
                        t.clear_depth = true;
                    }
                    i += 1;
                    continue;
                }
                Op::Draw { target, .. } => target,
            };
            let t = &mut self.targets[ti];
            let color_load = if t.fresh { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) } else { wgpu::LoadOp::Load };
            let depth_load = if t.fresh || t.clear_depth { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load };
            t.fresh = false;
            t.clear_depth = false;
            let (tw, th) = ((t.full_w * scale as f32).round() as u32, t.height * scale); // exact: full_w is pw / scale
            let t = &self.targets[ti];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("n64 draw"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: color_load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth,
                    depth_ops: Some(wgpu::Operations { load: depth_load, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_vertex_buffer(0, self.vbuf.slice(..));
            while i < ops.len() {
                let Op::Draw { target, pipe, param, tex, first, count, scissor } = &ops[i] else { break };
                if *target != ti {
                    break;
                }
                i += 1;
                let px = |v: f32| (v.max(0.0) * scale as f32).round() as u32;
                let x0 = px(scissor[0]).min(tw);
                let y0 = px(scissor[1]).min(th);
                let x1 = px(scissor[2]).min(tw);
                let y1 = px(scissor[3]).min(th);
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
                pass.set_pipeline(&self.pipelines[pipe]);
                pass.set_bind_group(0, &self.param_bind, &[(*param as u64 * PARAM_STRIDE) as u32]);
                let bind = match tex {
                    Some(k) => &self.textures[k].bind,
                    None => self.white.as_ref().expect("made in new"),
                };
                pass.set_bind_group(1, bind, &[]);
                pass.draw(*first..*first + *count, 0..1);
            }
        }
    }

    fn present(
        &mut self,
        vi: &ViSnapshot,
        fb: &[u8],
        encoder: &mut wgpu::CommandEncoder,
        out: &wgpu::TextureView,
        out_format: wgpu::TextureFormat,
        out_size: (u32, u32),
    ) {
        // The source, its rectangle, and whether it is wide.
        let src: Option<(wgpu::TextureView, [f32; 8], bool)> = if vi.format == 0 {
            None
        } else if let Some(t) = self.targets.iter().find(|t| vi.origin >= t.addr && vi.origin < t.addr + t.width * t.height * t.bpp) {
            let row = ((vi.origin - t.addr) / (t.width * t.bpp)) as f32;
            let w = if vi.width == 0 { t.width } else { vi.width.min(t.width) };
            let right = if t.margin > 0.0 { 1.0 } else { w as f32 / t.width as f32 };
            let fade = if t.margin > 0.0 && self.fade_sides { t.margin / t.full_w } else { 0.0 };
            Some((t.view.clone(), [0.0, row / t.height as f32, right, 1.0, fade, 0.0, 0.0, 0.0], t.margin > 0.0))
        } else if !fb.is_empty() {
            self.fb_view(vi, fb).map(|v| (v, [0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0], false))
        } else {
            None
        };
        let clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("present clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: out,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        drop(clear);
        let Some((view, rect, wide)) = src else { return };
        let Some((mut vx, vy, mut vw, vh)) = viewport_for(out_size, self.stretch, self.aspect) else { return };
        if self.aspect == Aspect::Wide && !wide && !self.stretch {
            // A 4:3 picture (from RDRAM) in the middle of the wide one.
            let nw = vh * 4 / 3;
            vx += vw.saturating_sub(nw) / 2;
            vw = nw.min(vw);
        }
        self.blit_pipeline(out_format);
        self.queue.write_buffer(&self.blit_buf, 0, bytemuck::cast_slice(&rect));
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("present"),
            layout: &self.blit_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.blit_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.blit_sampler) },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("present"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: out,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_viewport(vx as f32, vy as f32, vw as f32, vh as f32, 0.0, 1.0);
        pass.set_pipeline(&self.blit_pipelines[&out_format]);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The framebuffer as the VI would scan it out of RDRAM.
    fn fb_view(&mut self, vi: &ViSnapshot, fb: &[u8]) -> Option<wgpu::TextureView> {
        let w = if vi.width == 0 { NATIVE.0 } else { vi.width.min(1024) };
        let h = NATIVE.1;
        let bpp = if vi.format == 3 { 4 } else { 2 };
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for i in 0..(w * h) as usize {
            let a = i * bpp;
            if a + bpp > fb.len() {
                break;
            }
            let px: [u8; 4] = if bpp == 4 {
                [fb[a], fb[a + 1], fb[a + 2], 255]
            } else {
                let c = rgba5551(u16::from_be_bytes([fb[a], fb[a + 1]]));
                [(c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8, 255]
            };
            rgba[i * 4..i * 4 + 4].copy_from_slice(&px);
        }
        let same = matches!(&self.fb_tex, Some((_, _, fw, fh)) if *fw == w && *fh == h);
        if !same {
            let tex = self.device.create_texture(&texture_desc(
                "vi framebuffer",
                w,
                h,
                TARGET_FORMAT,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            ));
            let view = tex.create_view(&Default::default());
            self.fb_tex = Some((tex, view, w, h));
        }
        let (tex, view, _, _) = self.fb_tex.as_ref()?;
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &rgba,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        Some(view.clone())
    }
}

/// Which side of a wide picture a 2D piece belongs to under [`Hud::Edges`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    Left,
    Centre,
    Right,
}

/// Where [`Hud::Edges`] puts every 2D piece of a frame, by list and command:
/// one anchor per triangle of a 2D triangle batch, one for a rectangle, none
/// for anything else (3D, full-width fills and backdrops). Pieces that touch
/// are grouped (a portrait and its frame, a bar and its fills), and a group
/// moves as one: in a frame whose HUD strip along the top holds a piece and
/// its mirror image (the fight HUD), to the left or right edge when it lies
/// wholly in that strip and wholly to one side of the middle; else it stays
/// (so "YOU WIN!", the arena's name and the story text stay whole).
fn hud_anchors(lists: &[DrawList]) -> Vec<Vec<Vec<Anchor>>> {
    let (w, h) = (NATIVE.0 as f32, NATIVE.1 as f32);
    // Every piece: its box and where it came from (list, command, triangle).
    let mut boxes: Vec<[f32; 4]> = Vec::new();
    let mut from: Vec<(usize, usize, usize)> = Vec::new();
    let mut out: Vec<Vec<Vec<Anchor>>> = Vec::with_capacity(lists.len());
    for (li, l) in lists.iter().enumerate() {
        let mut per = vec![Vec::new(); l.cmds.len()];
        for (ci, c) in l.cmds.iter().enumerate() {
            let full = |x0: f32, x1: f32| x0 <= 0.5 && x1 >= w - 1.5;
            match c {
                DrawCmd::Tris { verts, state } if !state.persp => {
                    for (k, tri) in verts.chunks(3).enumerate() {
                        let b = tri.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, v| {
                            [b[0].min(v.x), b[1].min(v.y), b[2].max(v.x), b[3].max(v.y)]
                        });
                        if full(b[0], b[2]) {
                            continue;
                        }
                        boxes.push(b);
                        from.push((li, ci, k));
                    }
                    per[ci] = vec![Anchor::Centre; verts.len() / 3];
                }
                DrawCmd::TexRect { x0, y0, x1, y1, .. } if !full(*x0, *x1) => {
                    boxes.push([*x0, *y0, *x1, *y1]);
                    from.push((li, ci, 0));
                    per[ci] = vec![Anchor::Centre];
                }
                DrawCmd::FillRect { x0, y0, x1, y1, .. } if !full(*x0 as f32, *x1 as f32) => {
                    boxes.push([*x0 as f32, *y0 as f32, *x1 as f32 + 1.0, *y1 as f32 + 1.0]);
                    from.push((li, ci, 0));
                    per[ci] = vec![Anchor::Centre];
                }
                _ => {}
            }
        }
        out.push(per);
    }
    // Group touching boxes (union-find).
    let n = boxes.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    const TOUCH: f32 = 1.5;
    const MIRROR: f32 = 4.0;
    for i in 0..n {
        for j in i + 1..n {
            let (a, b) = (boxes[i], boxes[j]);
            if a[0] <= b[2] + TOUCH && b[0] <= a[2] + TOUCH && a[1] <= b[3] + TOUCH && b[1] <= a[3] + TOUCH {
                let (ri, rj) = (root(&mut parent, i), root(&mut parent, j));
                if ri != rj {
                    parent[ri] = rj;
                }
            }
        }
    }
    let mut group: HashMap<usize, [f32; 4]> = HashMap::new();
    for i in 0..n {
        let r = root(&mut parent, i);
        let g = group.entry(r).or_insert([f32::MAX, f32::MAX, f32::MIN, f32::MIN]);
        let b = boxes[i];
        *g = [g[0].min(b[0]), g[1].min(b[1]), g[2].max(b[2]), g[3].max(b[3])];
    }
    // The fight HUD is symmetric: each player's portrait, bar and meters
    // mirror the other's. Only a group with a mirror image moves, so story
    // text and captions in the strip stay whole.
    let strip: Vec<[f32; 4]> = group.values().copied().filter(|g| g[3] <= h * HUD_STRIP).collect();
    let mirrored = |g: &[f32; 4]| {
        strip.iter().any(|m| {
            (m[0] - (w - g[2])).abs() <= MIRROR && (m[2] - (w - g[0])).abs() <= MIRROR
                && (m[1] - g[1]).abs() <= MIRROR && (m[3] - g[3]).abs() <= MIRROR
        })
    };
    // A fight frame: some piece in the strip and its mirror image (the
    // meters always match, whatever the portraits and health bars do).
    let fight = strip.iter().any(|g| (g[0] + g[2]) / 2.0 < w * 0.4 && mirrored(g));
    for i in 0..n {
        let g = group[&root(&mut parent, i)];
        let mid = (g[0] + g[2]) / 2.0;
        let a = if g[3] > h * HUD_STRIP || !fight {
            Anchor::Centre
        } else if mid < w * 0.4 && g[2] < w * 0.5 {
            Anchor::Left
        } else if mid > w * 0.6 && g[0] > w * 0.5 {
            Anchor::Right
        } else {
            Anchor::Centre
        };
        let (li, ci, k) = from[i];
        if let Some(slot) = out[li][ci].get_mut(k) {
            *slot = a;
        }
    }
    out
}

/// A renderer with its own GPU device and an offscreen output, for
/// headless runs and tests.
pub struct Headless {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub renderer: Renderer,
    out: wgpu::Texture,
    size: (u32, u32),
    /// The GPU's name: pixel-exact comparisons hold on one GPU and driver.
    pub adapter: String,
}

impl Headless {
    pub fn new(scale: u32) -> Result<Headless, String> {
        let scale = scale.max(1);
        Headless::with_output(scale, (NATIVE.0 * scale, NATIVE.1 * scale))
    }

    /// Renders at `scale` into a picture of `aspect`.
    pub fn with_aspect(scale: u32, aspect: Aspect) -> Result<Headless, String> {
        let mut h = Headless::with_output(scale, aspect.output(scale))?;
        h.renderer.set_aspect(aspect);
        Ok(h)
    }

    /// Renders at `scale` and presents into an output of `size`.
    pub fn with_output(scale: u32, size: (u32, u32)) -> Result<Headless, String> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).map_err(|e| format!("no GPU device: {e}"))?;
        let scale = scale.max(1);
        let out = device.create_texture(&texture_desc(
            "headless output",
            size.0,
            size.1,
            TARGET_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        ));
        let renderer = Renderer::new(&device, &queue, scale);
        let adapter = adapter.get_info().name;
        Ok(Headless { device, queue, renderer, out, size, adapter })
    }

    /// Draws one frame's lists and presents it into the output.
    pub fn frame(&mut self, lists: &[DrawList], vi: &ViSnapshot, fb: &[u8]) {
        let mut enc = self.device.create_command_encoder(&Default::default());
        let view = self.out.create_view(&Default::default());
        self.renderer.draw_frame(lists, vi, fb, &mut enc, &view, TARGET_FORMAT, self.size);
        self.queue.submit([enc.finish()]);
    }

    /// The last presented frame, as RGBA8 rows.
    pub fn capture(&mut self) -> (u32, u32, Vec<u8>) {
        let (w, h) = self.size;
        let row = (w * 4).div_ceil(256) * 256;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("capture"),
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &self.out, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.device.poll(wgpu::PollType::Wait);
        let data = slice.get_mapped_range();
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            rgba.extend_from_slice(&data[y * row as usize..y * row as usize + (w * 4) as usize]);
        }
        (w, h, rgba)
    }
}

/// Renders one frame offscreen at `scale` and returns its pixels.
pub fn render_offscreen(lists: &[DrawList], vi: &ViSnapshot, fb: &[u8], scale: u32) -> (u32, u32, Vec<u8>) {
    let mut h = Headless::new(scale).expect("a GPU to render with");
    h.frame(lists, vi, fb);
    h.capture()
}

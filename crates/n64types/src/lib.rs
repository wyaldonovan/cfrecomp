//! Types shared by the N64 runtime, the RSP replacements and the renderer.

/// One controller's state, in the N64's own button bit order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PadState {
    pub buttons: u16,
    pub x: i8,
    pub y: i8,
}

/// What the Video Interface shows this frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ViSnapshot {
    /// RDRAM address of the framebuffer shown.
    pub origin: u32,
    /// Framebuffer width in pixels.
    pub width: u32,
    /// 0 blank, 2 RGBA5551, 3 RGBA8888.
    pub format: u8,
    pub x_scale: u32,
    pub y_scale: u32,
    pub h_start: u32,
    pub v_start: u32,
}

pub mod buttons {
    pub const A: u16 = 0x8000;
    pub const B: u16 = 0x4000;
    pub const Z: u16 = 0x2000;
    pub const START: u16 = 0x1000;
    pub const D_UP: u16 = 0x0800;
    pub const D_DOWN: u16 = 0x0400;
    pub const D_LEFT: u16 = 0x0200;
    pub const D_RIGHT: u16 = 0x0100;
    pub const L: u16 = 0x0020;
    pub const R: u16 = 0x0010;
    pub const C_UP: u16 = 0x0008;
    pub const C_DOWN: u16 = 0x0004;
    pub const C_LEFT: u16 = 0x0002;
    pub const C_RIGHT: u16 = 0x0001;
}

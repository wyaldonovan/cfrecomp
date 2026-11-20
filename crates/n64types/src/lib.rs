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

/// The task header libultra leaves at DMEM 0xFC0 before starting the RSP.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OsTask {
    /// 1 graphics, 2 audio.
    pub kind: u32,
    pub flags: u32,
    pub ucode_boot: u32,
    pub ucode_boot_size: u32,
    pub ucode: u32,
    pub ucode_size: u32,
    pub ucode_data: u32,
    pub ucode_data_size: u32,
    pub dram_stack: u32,
    pub dram_stack_size: u32,
    pub output_buff: u32,
    pub output_buff_size: u32,
    pub data_ptr: u32,
    pub data_size: u32,
    pub yield_data_ptr: u32,
    pub yield_data_size: u32,
}

impl OsTask {
    pub fn from_dmem(dmem: &[u8; 0x1000]) -> OsTask {
        let w = |i: usize| u32::from_be_bytes(dmem[0xFC0 + i * 4..0xFC4 + i * 4].try_into().unwrap());
        OsTask {
            kind: w(0),
            flags: w(1),
            ucode_boot: w(2),
            ucode_boot_size: w(3),
            ucode: w(4),
            ucode_size: w(5),
            ucode_data: w(6),
            ucode_data_size: w(7),
            dram_stack: w(8),
            dram_stack_size: w(9),
            output_buff: w(10),
            output_buff_size: w(11),
            data_ptr: w(12),
            data_size: w(13),
            yield_data_ptr: w(14),
            yield_data_size: w(15),
        }
    }
}

/// Which microcode a task runs, as far as we replace it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ucode {
    F3dex121,
    F3dlx121Non,
    F3dlx121Rej,
    F3dlp121Rej,
    Audio,
    /// Not one we know: the first 32 bytes of its ID text (or zeros).
    Unknown([u8; 32]),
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

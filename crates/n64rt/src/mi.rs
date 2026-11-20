//! MIPS Interface: interrupt sources and mask.

pub const MI_MODE: u32 = 0x0430_0000;
pub const MI_VERSION: u32 = 0x0430_0004;
pub const MI_INTR: u32 = 0x0430_0008;
pub const MI_MASK: u32 = 0x0430_000C;

pub const MI_INTR_SP: u32 = 1 << 0;
pub const MI_INTR_SI: u32 = 1 << 1;
pub const MI_INTR_AI: u32 = 1 << 2;
pub const MI_INTR_VI: u32 = 1 << 3;
pub const MI_INTR_PI: u32 = 1 << 4;
pub const MI_INTR_DP: u32 = 1 << 5;

#[derive(Debug, Clone, Default)]
pub struct Mi {
    pub mode: u32,
    pub intr: u32,
    pub mask: u32,
}

impl Mi {
    pub fn read(&self, pa: u32) -> u32 {
        match pa & 0xF {
            0x0 => self.mode,
            0x4 => 0x0202_0102,
            0x8 => self.intr,
            _ => self.mask,
        }
    }

    pub fn write(&mut self, pa: u32, v: u32) {
        match pa & 0xF {
            0x0 => {
                self.mode = (self.mode & !0x7F) | (v & 0x7F);
                if v & (1 << 7) != 0 {
                    self.mode &= !(1 << 7);
                }
                if v & (1 << 8) != 0 {
                    self.mode |= 1 << 7;
                }
                if v & (1 << 11) != 0 {
                    self.intr &= !MI_INTR_DP;
                }
            }
            0xC => {
                // Pairs of clear/set bits, one pair per source.
                for src in 0..6 {
                    if v & (1 << (2 * src)) != 0 {
                        self.mask &= !(1 << src);
                    }
                    if v & (1 << (2 * src + 1)) != 0 {
                        self.mask |= 1 << src;
                    }
                }
            }
            _ => {}
        }
    }
}

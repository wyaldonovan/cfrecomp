//! Peripheral Interface: DMA from the cartridge.

pub const PI_DRAM_ADDR: u32 = 0x0460_0000;
pub const PI_CART_ADDR: u32 = 0x0460_0004;
pub const PI_RD_LEN: u32 = 0x0460_0008;
pub const PI_WR_LEN: u32 = 0x0460_000C;
pub const PI_STATUS: u32 = 0x0460_0010;

#[derive(Debug, Clone, Default)]
pub struct Pi {
    pub dram_addr: u32,
    pub cart_addr: u32,
    pub busy: bool,
    /// BSD_DOM1/2 latency, pulse width, page size, release.
    pub timing: [u32; 8],
}

impl Pi {
    pub fn read(&self, pa: u32) -> u32 {
        match pa & 0x3F {
            0x00 => self.dram_addr,
            0x04 => self.cart_addr,
            0x08 | 0x0C => 0x7F,
            0x10 => self.busy as u32,
            off => self.timing[((off - 0x14) / 4) as usize],
        }
    }
}

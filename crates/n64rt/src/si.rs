//! Serial Interface: DMA to and from the PIF, which talks to the controllers.

use crate::mi::{Mi, MI_INTR_SI};

pub const SI_DRAM_ADDR: u32 = 0x0480_0000;
pub const SI_PIF_ADDR_RD64B: u32 = 0x0480_0004;
pub const SI_PIF_ADDR_WR64B: u32 = 0x0480_0010;
pub const SI_STATUS: u32 = 0x0480_0018;

/// Fixed SI DMA time, so it is the same on every machine.
pub const SI_DMA_CYCLES: u64 = 8000;

#[derive(Debug, Clone, Default)]
pub struct Si {
    pub dram_addr: u32,
    pub busy: bool,
}

impl Si {
    pub fn read(&self, pa: u32, mi: &Mi) -> u32 {
        match pa & 0x1F {
            0x00 => self.dram_addr,
            0x18 => {
                let irq = if mi.intr & MI_INTR_SI != 0 { 1 << 12 } else { 0 };
                irq | self.busy as u32
            }
            _ => 0,
        }
    }
}

//! RDP command interface registers.

pub const DPC_START: u32 = 0x0410_0000;
pub const DPC_END: u32 = 0x0410_0004;
pub const DPC_STATUS: u32 = 0x0410_000C;

#[derive(Debug, Clone, Default)]
pub struct Dp {
    pub start: u32,
    pub end: u32,
    pub current: u32,
    pub status: u32,
}

impl Dp {
    pub fn read(&self, pa: u32) -> u32 {
        match pa & 0x1F {
            0x00 => self.start,
            0x04 => self.end,
            0x08 => self.current,
            // Command buffer ready, pipe and DMA idle.
            0x0C => self.status | 0x80,
            _ => 0,
        }
    }

    pub fn write(&mut self, pa: u32, v: u32) {
        match pa & 0x1F {
            0x00 => {
                self.start = v & 0x00FF_FFF8;
                self.current = self.start;
            }
            0x04 => {
                self.end = v & 0x00FF_FFF8;
                self.current = self.end;
            }
            0x0C => {
                // clear/set pairs: xbus (0,1), freeze (2,3), flush (4,5)
                for (i, bit) in [(0u32, 0u32), (2, 1), (4, 2)] {
                    if v & (1 << i) != 0 {
                        self.status &= !(1 << bit);
                    }
                    if v & (1 << (i + 1)) != 0 {
                        self.status |= 1 << bit;
                    }
                }
            }
            _ => {}
        }
    }
}

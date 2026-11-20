//! Signal Processor (RSP) registers and DMA. Tasks themselves run in Rust
//! (see `rsp.rs`); this is only the register interface the game drives.

pub const SP_MEM_ADDR: u32 = 0x0404_0000;
pub const SP_DRAM_ADDR: u32 = 0x0404_0004;
pub const SP_RD_LEN: u32 = 0x0404_0008;
pub const SP_WR_LEN: u32 = 0x0404_000C;
pub const SP_STATUS: u32 = 0x0404_0010;
pub const SP_SEMAPHORE: u32 = 0x0404_001C;

pub const SP_STATUS_HALT: u32 = 1 << 0;
pub const SP_STATUS_BROKE: u32 = 1 << 1;
pub const SP_STATUS_INTR_BREAK: u32 = 1 << 6;
/// Signal n is bit `SP_STATUS_SIG0 << n`.
pub const SP_STATUS_SIG0: u32 = 1 << 7;

#[derive(Debug, Clone)]
pub struct Sp {
    pub mem_addr: u32,
    pub dram_addr: u32,
    pub status: u32,
    pub semaphore: bool,
    pub pc: u32,
    /// The game cleared HALT: the machine should run the task in DMEM.
    pub start_requested: bool,
}

impl Default for Sp {
    fn default() -> Self {
        Sp {
            mem_addr: 0,
            dram_addr: 0,
            status: SP_STATUS_HALT,
            semaphore: false,
            pc: 0,
            start_requested: false,
        }
    }
}

impl Sp {
    pub fn read(&mut self, pa: u32) -> u32 {
        match pa & 0x1F {
            0x00 => self.mem_addr,
            0x04 => self.dram_addr,
            0x08 | 0x0C => 0xFF8,
            0x10 => self.status,
            0x14 | 0x18 => 0,
            _ => {
                let v = self.semaphore as u32;
                self.semaphore = true;
                v
            }
        }
    }

    /// Returns (raise SP interrupt, clear SP interrupt).
    pub fn write(
        &mut self,
        pa: u32,
        v: u32,
        rdram: &mut [u8],
        dmem: &mut [u8; 0x1000],
        imem: &mut [u8; 0x1000],
    ) -> (bool, bool) {
        match pa & 0x1F {
            0x00 => self.mem_addr = v & 0x1FF8,
            0x04 => self.dram_addr = v & 0x00FF_FFF8,
            0x08 => self.dma(v, rdram, dmem, imem, true),
            0x0C => self.dma(v, rdram, dmem, imem, false),
            0x10 => return self.write_status(v),
            0x1C => self.semaphore = false,
            _ => {}
        }
        (false, false)
    }

    fn write_status(&mut self, v: u32) -> (bool, bool) {
        let set_clear = |clear: u32, set: u32, bit: u32, s: &mut u32| {
            if v & (1 << clear) != 0 {
                *s &= !bit;
            }
            if v & (1 << set) != 0 {
                *s |= bit;
            }
        };
        let mut s = self.status;
        if v & 1 != 0 && s & SP_STATUS_HALT != 0 {
            self.start_requested = true;
        }
        set_clear(0, 1, SP_STATUS_HALT, &mut s);
        if v & (1 << 2) != 0 {
            s &= !SP_STATUS_BROKE;
        }
        set_clear(5, 6, 1 << 5, &mut s);
        set_clear(7, 8, SP_STATUS_INTR_BREAK, &mut s);
        for n in 0..8 {
            set_clear(9 + 2 * n, 10 + 2 * n, SP_STATUS_SIG0 << n, &mut s);
        }
        self.status = s;
        (v & (1 << 4) != 0, v & (1 << 3) != 0)
    }

    /// `to_sp`: RDRAM -> DMEM/IMEM. Length word: len-1 (12 bits), count-1 (8), skip (12).
    fn dma(
        &mut self,
        v: u32,
        rdram: &mut [u8],
        dmem: &mut [u8; 0x1000],
        imem: &mut [u8; 0x1000],
        to_sp: bool,
    ) {
        let len = ((v & 0xFFF) | 7) as usize + 1;
        let count = ((v >> 12) & 0xFF) as usize + 1;
        let skip = ((v >> 20) & 0xFFF) as usize;
        let mem = if self.mem_addr & 0x1000 != 0 { imem } else { dmem };
        let mut m = (self.mem_addr & 0xFF8) as usize;
        let mut d = self.dram_addr as usize;
        for _ in 0..count {
            for i in 0..len {
                let mi = (m + i) & 0xFFF;
                let di = (d + i) & 0x7F_FFFF;
                if to_sp {
                    mem[mi] = rdram[di];
                } else {
                    rdram[di] = mem[mi];
                }
            }
            m += len;
            d += len + skip;
        }
        self.mem_addr = (self.mem_addr & 0x1000) | (m as u32 & 0xFF8);
        self.dram_addr = d as u32 & 0x00FF_FFF8;
    }
}

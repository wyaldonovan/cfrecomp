//! Video Interface: which framebuffer is shown, and the line counter.

pub const VI_STATUS: u32 = 0x0440_0000;
pub const VI_ORIGIN: u32 = 0x0440_0004;
pub const VI_WIDTH: u32 = 0x0440_0008;
pub const VI_V_INTR: u32 = 0x0440_000C;
pub const VI_V_CURRENT: u32 = 0x0440_0010;
pub const VI_V_SYNC: u32 = 0x0440_0018;
pub const VI_H_START: u32 = 0x0440_0024;
pub const VI_V_START: u32 = 0x0440_0028;
pub const VI_X_SCALE: u32 = 0x0440_0030;
pub const VI_Y_SCALE: u32 = 0x0440_0034;

/// CPU cycles per video field (93.75 MHz / 60).
pub const CYCLES_PER_FIELD: u64 = 1_562_500;

#[derive(Debug, Clone, Default)]
pub struct Vi {
    /// The 14 registers, by index (offset / 4).
    pub regs: [u32; 14],
    /// Emulated time at which the current field began.
    pub field_start: u64,
    pub field: u32,
}

impl Vi {
    pub fn reg(&self, pa: u32) -> u32 {
        self.regs[((pa & 0x3F) / 4) as usize]
    }

    /// Half-lines per field, from V_SYNC (NTSC 525 when unset).
    pub fn lines(&self) -> u64 {
        let v = self.regs[6] & 0x3FF;
        if v == 0 {
            525
        } else {
            v as u64 + 1
        }
    }

    /// The half-line the beam is on at time `now`.
    pub fn current(&self, now: u64) -> u32 {
        let into = now.saturating_sub(self.field_start).min(CYCLES_PER_FIELD - 1);
        let line = (into * self.lines() / CYCLES_PER_FIELD) as u32;
        (line & !1) | (self.field & 1)
    }

    /// The half-line VI_V_INTR asks for, as a cycle offset into the field.
    pub fn intr_offset(&self) -> u64 {
        let line = (self.regs[3] & 0x3FF) as u64;
        (line.min(self.lines() - 1)) * CYCLES_PER_FIELD / self.lines()
    }

    pub fn read(&self, pa: u32, now: u64) -> u32 {
        if pa == VI_V_CURRENT {
            self.current(now)
        } else {
            self.reg(pa)
        }
    }

    /// Returns true when the write acknowledges the VI interrupt.
    pub fn write(&mut self, pa: u32, v: u32) -> bool {
        if pa == VI_V_CURRENT {
            return true;
        }
        self.regs[((pa & 0x3F) / 4) as usize] = v;
        false
    }
}

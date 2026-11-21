//! Audio Interface: a two-buffer queue of 16-bit stereo samples in RDRAM.

use std::collections::VecDeque;

pub const AI_DRAM_ADDR: u32 = 0x0450_0000;
pub const AI_LEN: u32 = 0x0450_0004;
pub const AI_CONTROL: u32 = 0x0450_0008;
pub const AI_STATUS: u32 = 0x0450_000C;
pub const AI_DACRATE: u32 = 0x0450_0010;
pub const AI_BITRATE: u32 = 0x0450_0014;

/// NTSC video clock the DAC rate divides.
pub const AI_CLOCK: u32 = 48_681_812;
const CPU_HZ: u64 = 93_750_000;

#[derive(Debug, Clone, Default)]
pub struct Ai {
    pub dram_addr: u32,
    pub control: u32,
    pub dacrate: u32,
    pub bitrate: u32,
    /// (address, length) of the playing buffer and the one queued after it.
    pub queue: VecDeque<(u32, u32)>,
    /// The cycle the playing buffer started.
    pub started: u64,
    out: Vec<i16>,
}

impl Ai {
    pub fn sample_rate(&self) -> u32 {
        AI_CLOCK / (self.dacrate + 1)
    }

    /// Emulated cycles a buffer of `len` bytes takes to play.
    pub fn duration(&self, len: u32) -> u64 {
        let frames = (len / 4) as u64;
        (frames * CPU_HZ / self.sample_rate().max(1) as u64).max(1)
    }

    /// Copies a buffer's samples out when the game queues it.
    pub fn capture(&mut self, rdram: &[u8], addr: usize, len: usize) {
        for i in (0..len).step_by(2) {
            let a = (addr + i) & 0x7F_FFFF;
            self.out.push(i16::from_be_bytes([rdram[a], rdram[(a + 1) & 0x7F_FFFF]]));
        }
    }

    /// Interleaved L/R samples queued since the last call.
    pub fn take_samples(&mut self) -> Vec<i16> {
        std::mem::take(&mut self.out)
    }

    /// Bytes of the playing buffer not yet played, in whole 8-byte steps.
    fn remaining(&self, now: u64) -> u32 {
        let Some(&(_, len)) = self.queue.front() else { return 0 };
        let played = now.saturating_sub(self.started) * self.sample_rate().max(1) as u64 / CPU_HZ * 4;
        (len as u64).saturating_sub(played) as u32 & !7
    }

    pub fn read(&self, pa: u32, now: u64) -> u32 {
        match pa & 0x1F {
            0x04 => self.remaining(now),
            0x0C => {
                let full = if self.queue.len() >= 2 { (1 << 31) | 1 } else { 0 };
                let busy = if !self.queue.is_empty() { 1 << 30 } else { 0 };
                full | busy | (1 << 20) | (1 << 24)
            }
            _ => 0,
        }
    }
}

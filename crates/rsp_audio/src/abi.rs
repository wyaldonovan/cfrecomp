//! The libultra audio command list (the "ABI" of the aspMain microcode).
//!
//! Results land in DMEM and, through SAVEBUFF and the state blocks, in
//! RDRAM, which is game state: everything here is integer or fixed-table
//! arithmetic, identical on every machine. The resampler uses our own
//! Catmull-Rom table, not the microcode's, so it sounds alike rather than
//! matching a real N64 bit for bit.

use crate::AudioState;

const DMEM_BASE: usize = 0x5C0;
const A_INIT: u8 = 0x01;
const A_LOOP: u8 = 0x02;
const A_LEFT: u8 = 0x02;
const A_VOL: u8 = 0x04;
const A_AUX: u8 = 0x08;

fn clamp16(v: i32) -> i16 {
    v.clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

/// One order-2 prediction step (VADPCM and the pole filter), in a 64-bit
/// accumulator like the RSP's wide one, saturated to 16 bits.
fn predict(j: usize, ix: &[i32; 8], book1: &[i32; 8], book2: &[i32; 8], l1: i16, l2: i16) -> i16 {
    let mut acc = ((ix[j] as i64) << 11) + book1[j] as i64 * l1 as i64 + book2[j] as i64 * l2 as i64;
    for k in 0..j {
        acc += book2[j - 1 - k] as i64 * ix[k] as i64;
    }
    (acc >> 11).clamp(i16::MIN as i64, i16::MAX as i64) as i16
}

/// 64 phases x 4 taps of Catmull-Rom weights in Q15, each phase summing to
/// exactly 32768 so a constant signal stays constant.
fn resample_table() -> [[i32; 4]; 64] {
    let mut t = [[0i32; 4]; 64];
    for (p, row) in t.iter_mut().enumerate() {
        let x = p as f64 / 64.0;
        let w = [
            (-x * x * x + 2.0 * x * x - x) / 2.0,
            (3.0 * x * x * x - 5.0 * x * x + 2.0) / 2.0,
            (-3.0 * x * x * x + 4.0 * x * x + x) / 2.0,
            (x * x * x - x * x) / 2.0,
        ];
        for k in 0..4 {
            row[k] = (w[k] * 32768.0).round() as i32;
        }
        row[1] += 32768 - row.iter().sum::<i32>();
    }
    t
}

impl AudioState {
    fn d(&self, a: usize) -> usize {
        (DMEM_BASE + a) & 0xFFF
    }

    fn get(&self, a: usize) -> i16 {
        let a = self.d(a) & !1;
        i16::from_be_bytes([self.dmem[a], self.dmem[(a + 1) & 0xFFF]])
    }

    fn set(&mut self, a: usize, v: i16) {
        let a = self.d(a) & !1;
        let b = v.to_be_bytes();
        self.dmem[a] = b[0];
        self.dmem[(a + 1) & 0xFFF] = b[1];
    }

    fn seg(&self, a: u32) -> usize {
        ((self.segments[((a >> 24) & 0xF) as usize] + (a & 0x00FF_FFFF)) & 0x7F_FFFF) as usize
    }

    fn rd16(rdram: &[u8], a: usize) -> i16 {
        i16::from_be_bytes([rdram.get(a).copied().unwrap_or(0), rdram.get(a + 1).copied().unwrap_or(0)])
    }

    fn wr16(rdram: &mut [u8], a: usize, v: i16) {
        let b = v.to_be_bytes();
        if a + 1 < rdram.len() {
            rdram[a] = b[0];
            rdram[a + 1] = b[1];
        }
    }

    pub(crate) fn command(&mut self, rdram: &mut [u8], w0: u32, w1: u32) {
        let flags = (w0 >> 16) as u8;
        match w0 >> 24 {
            0 => {}
            1 => self.adpcm(rdram, flags, w1),
            2 => {
                let (a, n) = ((w0 & 0xFFFF) as usize, ((w1 & 0xFFFF) as usize + 15) & !15);
                for i in 0..n {
                    let x = self.d(a + i);
                    self.dmem[x] = 0;
                }
            }
            3 => self.envmixer(rdram, flags, w1),
            4 => {
                let src = self.seg(w1);
                for i in 0..(self.count + 3) & !3 {
                    let x = self.d(self.input + i);
                    self.dmem[x] = rdram.get(src + i).copied().unwrap_or(0);
                }
            }
            5 => self.resample(rdram, flags, (w0 & 0xFFFF) as u32, w1),
            6 => {
                let dst = self.seg(w1);
                for i in 0..(self.count + 3) & !3 {
                    let x = self.d(self.output + i);
                    if let Some(b) = rdram.get_mut(dst + i) {
                        *b = self.dmem[x];
                    }
                }
            }
            7 => self.segments[((w1 >> 24) & 0xF) as usize] = w1 & 0x00FF_FFFF,
            8 => {
                let (a, b, c) = ((w0 & 0xFFFF) as usize, (w1 >> 16) as usize, (w1 & 0xFFFF) as usize);
                if flags & A_AUX != 0 {
                    (self.dry_right, self.wet_left, self.wet_right) = (a, b, c);
                } else {
                    (self.input, self.output, self.count) = (a, b, c);
                }
            }
            9 => {
                let v = w0 as u16 as i16;
                if flags & A_AUX != 0 {
                    self.dry = v;
                    self.wet = w1 as u16 as i16;
                } else {
                    let lr = if flags & A_LEFT != 0 { 0 } else { 1 };
                    if flags & A_VOL != 0 {
                        self.vol[lr] = v;
                    } else {
                        self.target[lr] = v;
                        self.rate[lr] = w1 as i32;
                    }
                }
            }
            10 => {
                let (src, dst) = ((w0 & 0xFFFF) as usize, (w1 >> 16) as usize);
                let n = ((w1 & 0xFFFF) as usize + 15) & !15;
                let tmp: Vec<u8> = (0..n).map(|i| self.dmem[self.d(src + i)]).collect();
                for (i, b) in tmp.into_iter().enumerate() {
                    let x = self.d(dst + i);
                    self.dmem[x] = b;
                }
            }
            11 => {
                let src = self.seg(w1);
                let n = ((w0 & 0xFFFF) as usize / 2).min(self.book.len());
                for i in 0..n {
                    self.book[i] = Self::rd16(rdram, src + i * 2);
                }
            }
            12 => {
                let gain = w0 as u16 as i16 as i32;
                let (src, dst) = ((w1 >> 16) as usize, (w1 & 0xFFFF) as usize);
                for i in 0..self.count / 2 {
                    let v = self.get(dst + i * 2) as i32 + ((self.get(src + i * 2) as i32 * gain) >> 15);
                    self.set(dst + i * 2, clamp16(v));
                }
            }
            13 => {
                let (l, r) = ((w1 >> 16) as usize, (w1 & 0xFFFF) as usize);
                let n = self.count / 2;
                let (ls, rs): (Vec<i16>, Vec<i16>) = (0..n).map(|i| (self.get(l + i * 2), self.get(r + i * 2))).unzip();
                for i in 0..n {
                    self.set(self.output + i * 4, ls[i]);
                    self.set(self.output + i * 4 + 2, rs[i]);
                }
            }
            14 => self.polef(rdram, flags, w0 as u16, w1),
            15 => self.loop_addr = self.seg(w1),
            _ => {
                if !self.logged.contains(&((w0 >> 24) as u8)) {
                    self.logged.push((w0 >> 24) as u8);
                    eprintln!("rsp_audio: command {:02X} is not handled: skipped", w0 >> 24);
                }
            }
        }
    }

    /// VADPCM: 9-byte frames (scale/predictor header, 16 nibbles) to 16
    /// samples each, order-2 prediction from the codebook. The output starts
    /// with the voice's last frame (16 samples, from the state or the loop),
    /// then the new frames: libultra reads back into that last frame for
    /// the samples a voice left unused.
    fn adpcm(&mut self, rdram: &mut [u8], flags: u8, w1: u32) {
        let state = self.seg(w1);
        let mut hist = [0i16; 16];
        if flags & A_INIT == 0 {
            let from = if flags & A_LOOP != 0 { self.loop_addr } else { state };
            for (i, h) in hist.iter_mut().enumerate() {
                *h = Self::rd16(rdram, from + i * 2);
            }
        }
        let mut src = self.input;
        let mut dst = self.output;
        for (i, h) in hist.iter().enumerate() {
            self.set(dst + i * 2, *h);
        }
        dst += 32;
        let frames = self.count.div_ceil(32);
        let (mut l1, mut l2) = (hist[14], hist[15]);
        let mut last = hist;
        for _ in 0..frames {
            let header = self.dmem[self.d(src)];
            // Scales above 12 shift by 12, as the microcode does.
            let scale = ((header >> 4) as u32).min(12);
            let pred = (header & 0xF) as usize;
            let book1: [i32; 8] = std::array::from_fn(|i| self.book[(pred * 16 + i) % 128] as i32);
            let book2: [i32; 8] = std::array::from_fn(|i| self.book[(pred * 16 + 8 + i) % 128] as i32);
            for half in 0..2 {
                let mut ix = [0i32; 8];
                for (j, x) in ix.iter_mut().enumerate() {
                    let b = self.dmem[self.d(src + 1 + half * 4 + j / 2)];
                    let n = if j % 2 == 0 { b >> 4 } else { b & 0xF };
                    *x = (((n as i32) << 28) >> 28) << scale;
                }
                for j in 0..8 {
                    let s = predict(j, &ix, &book1, &book2, l1, l2);
                    self.set(dst + (half * 8 + j) * 2, s);
                    last[half * 8 + j] = s;
                }
                l1 = last[half * 8 + 6];
                l2 = last[half * 8 + 7];
            }
            src += 9;
            dst += 32;
        }
        for (i, s) in last.iter().enumerate() {
            Self::wr16(rdram, state + i * 2, *s);
        }
    }

    /// Resampling by `pitch` (1.15 fixed), 4-tap Catmull-Rom. As in the
    /// microcode, 4 samples of history precede the input and the window
    /// starts at the oldest (3 samples of delay); the state (the 4 samples
    /// where the next window starts, and the phase) lives at `w1`.
    fn resample(&mut self, rdram: &mut [u8], flags: u8, pitch: u32, w1: u32) {
        let state = self.seg(w1);
        let mut hist = [0i16; 4];
        let mut phase: u32 = 0;
        if flags & A_INIT == 0 {
            for (i, h) in hist.iter_mut().enumerate() {
                *h = Self::rd16(rdram, state + i * 2);
            }
            phase = Self::rd16(rdram, state + 8) as u16 as u32;
        }
        let step = pitch << 1; // 16.16
        let n_out = self.count / 2;
        let n_in = ((phase as u64 + step as u64 * n_out as u64) >> 16) as usize + 4;
        let input: Vec<i16> = hist.iter().copied().chain((0..n_in).map(|i| self.get(self.input + i * 2))).collect();
        let table = resample_table();
        let mut pos = 0usize;
        let mut acc = phase;
        for i in 0..n_out {
            let w = table[((acc >> 10) & 63) as usize];
            let x = |k: usize| input.get(pos + k).copied().unwrap_or(0) as i32;
            let v = (w[0] * x(0) + w[1] * x(1) + w[2] * x(2) + w[3] * x(3) + 16384) >> 15;
            self.set(self.output + i * 2, clamp16(v));
            acc += step;
            pos += (acc >> 16) as usize;
            acc &= 0xFFFF;
        }
        for k in 0..4 {
            Self::wr16(rdram, state + k * 2, input.get(pos + k).copied().unwrap_or(0));
        }
        Self::wr16(rdram, state + 8, acc as u16 as i16);
    }

    /// Envelope mixer: input times a volume per side, into dry left/right
    /// and, with the aux flag, wet left/right. Each side's volume follows an
    /// exponential curve toward its target: every 8 samples the curve takes
    /// one step (times the rate), and the volume moves an eighth of the way
    /// to it on every sample, so it glides rather than stepping. The state
    /// (volume, target, rate, the curve, dry and wet) lives at `w1`.
    fn envmixer(&mut self, rdram: &mut [u8], flags: u8, w1: u32) {
        let state = self.seg(w1);
        let (mut value, target, rate, mut curve, dry, wet): ([i64; 2], [i64; 2], [i64; 2], [i64; 2], i32, i32);
        let r32 = |rd: &[u8], o: usize| ((Self::rd16(rd, state + o) as u16 as u32) << 16 | Self::rd16(rd, state + o + 2) as u16 as u32) as i32;
        if flags & A_INIT != 0 {
            value = [(self.vol[0] as i64) << 16, (self.vol[1] as i64) << 16];
            target = [(self.target[0] as i64) << 16, (self.target[1] as i64) << 16];
            rate = [self.rate[0] as i64, self.rate[1] as i64];
            curve = [(self.vol[0] as i32).wrapping_mul(self.rate[0]) as i64, (self.vol[1] as i32).wrapping_mul(self.rate[1]) as i64];
            dry = self.dry as i32;
            wet = self.wet as i32;
        } else {
            value = [r32(rdram, 0) as i64, r32(rdram, 4) as i64];
            target = [r32(rdram, 8) as i64, r32(rdram, 12) as i64];
            rate = [r32(rdram, 16) as i64, r32(rdram, 20) as i64];
            curve = [r32(rdram, 28) as i64, r32(rdram, 32) as i64];
            dry = Self::rd16(rdram, state + 24) as i32;
            wet = Self::rd16(rdram, state + 26) as i32;
        }
        // A side still moving has a non-zero step until it reaches its target.
        let mut step = [target[0] - value[0], target[1] - value[1]];
        let outs = [self.output, self.dry_right, self.wet_left, self.wet_right];
        let n_outs = if flags & A_AUX != 0 { 4 } else { 2 };
        for i in 0..self.count / 2 {
            if i % 8 == 0 {
                for s in 0..2 {
                    if step[s] != 0 {
                        curve[s] = ((curve[s] as i32 as i64 * rate[s] as i32 as i64) >> 16) as i32 as i64;
                        step[s] = (curve[s] - value[s]) >> 3;
                    }
                }
            }
            let mut vol = [0i32; 2];
            for s in 0..2 {
                value[s] += step[s];
                let reached = if step[s] <= 0 { value[s] <= target[s] } else { value[s] >= target[s] };
                if reached {
                    value[s] = target[s];
                    step[s] = 0;
                }
                vol[s] = (value[s] >> 16) as i16 as i32;
            }
            let gains = [
                clamp16((vol[0] * dry + 0x4000) >> 15) as i32,
                clamp16((vol[1] * dry + 0x4000) >> 15) as i32,
                clamp16((vol[0] * wet + 0x4000) >> 15) as i32,
                clamp16((vol[1] * wet + 0x4000) >> 15) as i32,
            ];
            let x = self.get(self.input + i * 2) as i32;
            for k in 0..n_outs {
                let a = outs[k] + i * 2;
                let mixed = self.get(a) as i32 + ((x * gains[k]) >> 15);
                self.set(a, clamp16(mixed));
            }
        }
        let w32 = |rd: &mut [u8], o: usize, val: i64| {
            let u = val as u32;
            Self::wr16(rd, state + o, (u >> 16) as u16 as i16);
            Self::wr16(rd, state + o + 2, u as u16 as i16);
        };
        w32(rdram, 0, value[0]);
        w32(rdram, 4, value[1]);
        w32(rdram, 8, target[0]);
        w32(rdram, 12, target[1]);
        w32(rdram, 16, rate[0]);
        w32(rdram, 20, rate[1]);
        Self::wr16(rdram, state + 24, dry as i16);
        Self::wr16(rdram, state + 26, wet as i16);
        w32(rdram, 28, curve[0]);
        w32(rdram, 32, curve[1]);
    }

    /// Two-pole filter in Q14 with the codebook as coefficients (h1, h2),
    /// 8 samples at a time: each output is the input times `gain`, plus h1
    /// and h2 times the previous group's last two outputs, plus the earlier
    /// inputs of the group through h2 scaled by `gain`, shifted down 14.
    /// The state at `w1` is the microcode's 8 bytes: the last four outputs
    /// (the history is the last two). The game keeps other data after it.
    fn polef(&mut self, rdram: &mut [u8], flags: u8, gain: u16, w1: u32) {
        if self.count == 0 {
            return;
        }
        let state = self.seg(w1);
        let (mut l1, mut l2): (i64, i64) = (0, 0);
        if flags & A_INIT == 0 {
            l1 = Self::rd16(rdram, state + 4) as i64;
            l2 = Self::rd16(rdram, state + 6) as i64;
        }
        let gain = gain as i64;
        let mut tail = [0i16; 4];
        let h1: [i64; 8] = std::array::from_fn(|i| self.book[i] as i64);
        let h2: [i64; 8] = std::array::from_fn(|i| self.book[8 + i] as i64);
        let h2g: [i64; 8] = std::array::from_fn(|i| ((h2[i] * gain) >> 14) as i16 as i64);
        for g in 0..self.count.div_ceil(16) {
            let x: [i64; 8] = std::array::from_fn(|j| self.get(self.input + (g * 8 + j) * 2) as i64);
            let mut out = [0i16; 8];
            for i in 0..8 {
                let mut acc = x[i] * gain + h1[i] * l1 + h2[i] * l2;
                for j in 0..i {
                    acc += h2g[j] * x[i - 1 - j];
                }
                out[i] = (acc >> 14).clamp(i16::MIN as i64, i16::MAX as i64) as i16;
                self.set(self.output + (g * 8 + i) * 2, out[i]);
            }
            (l1, l2) = (out[6] as i64, out[7] as i64);
            tail.copy_from_slice(&out[4..8]);
        }
        for (k, v) in tail.iter().enumerate() {
            Self::wr16(rdram, state + k * 2, *v);
        }
    }
}

use n64types::OsTask;
use rsp_audio::{run_task, AudioState};

/// RDRAM with a command list at 0x1000.
struct Mem(Vec<u8>);

impl Mem {
    fn new() -> Self {
        Mem(vec![0; 0x10_0000])
    }
    fn run(&mut self, st: &mut AudioState, cmds: &[(u32, u32)]) {
        for (i, (a, b)) in cmds.iter().enumerate() {
            let p = 0x1000 + i * 8;
            self.0[p..p + 4].copy_from_slice(&a.to_be_bytes());
            self.0[p + 4..p + 8].copy_from_slice(&b.to_be_bytes());
        }
        let task = OsTask { kind: 2, data_ptr: 0x1000, data_size: cmds.len() as u32 * 8, ..Default::default() };
        run_task(&mut self.0, &task, st);
    }
    fn put16(&mut self, at: usize, v: &[i16]) {
        for (i, x) in v.iter().enumerate() {
            self.0[at + i * 2..at + i * 2 + 2].copy_from_slice(&x.to_be_bytes());
        }
    }
    fn get16(&self, at: usize, n: usize) -> Vec<i16> {
        (0..n).map(|i| i16::from_be_bytes([self.0[at + i * 2], self.0[at + i * 2 + 1]])).collect()
    }
}

// Commands.
fn setbuff(dmem_in: u32, dmem_out: u32, count: u32) -> (u32, u32) {
    (0x0800_0000 | dmem_in, (dmem_out << 16) | count)
}
fn loadbuff(addr: u32) -> (u32, u32) {
    (0x0400_0000, addr)
}
fn savebuff(addr: u32) -> (u32, u32) {
    (0x0600_0000, addr)
}
fn clearbuff(dmem: u32, count: u32) -> (u32, u32) {
    (0x0200_0000 | dmem, count)
}

/// Loads `samples` into DMEM `at` (count = their bytes), staged in RDRAM
/// at an address of their own (the list runs after all staging).
fn load_to(m: &mut Mem, at: u32, samples: &[i16]) -> Vec<(u32, u32)> {
    let stage = 0x20000 + at * 16;
    m.put16(stage as usize, samples);
    vec![setbuff(at, 0, samples.len() as u32 * 2), loadbuff(stage)]
}

/// Saves `n` samples from DMEM `at` to RDRAM 0x3000 and reads them back.
fn save_from(at: u32, n: usize) -> Vec<(u32, u32)> {
    vec![setbuff(0, at, n as u32 * 2), savebuff(0x3000)]
}

#[test]
fn loadbuff_savebuff_round_trip() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let mut c = load_to(&mut m, 0x100, &[1, -2, 3, -4]);
    c.extend(save_from(0x100, 4));
    m.run(&mut st, &c);
    assert_eq!(m.get16(0x3000, 4), vec![1, -2, 3, -4]);
}

#[test]
fn clearbuff_zeroes() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let mut c = load_to(&mut m, 0x100, &[7; 16]);
    c.push(clearbuff(0x100, 16));
    c.extend(save_from(0x100, 16));
    m.run(&mut st, &c);
    assert_eq!(m.get16(0x3000, 16), [vec![0; 8], vec![7; 8]].concat());
}

#[test]
fn segment_addresses_resolve() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    m.put16(0x2000, &[5, 6]);
    let c = vec![(0x0700_0000, 0x0300_2000), setbuff(0x100, 0, 4), loadbuff(0x0300_0000)];
    let mut c2 = c.clone();
    c2.extend(save_from(0x100, 2));
    m.run(&mut st, &c2);
    assert_eq!(m.get16(0x3000, 2), vec![5, 6]);
}

#[test]
fn dmemmove_copies() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let mut c = load_to(&mut m, 0x100, &[9, 8, 7, 6, 5, 4, 3, 2]);
    c.push((0x0A00_0100, (0x200 << 16) | 16));
    c.extend(save_from(0x200, 8));
    m.run(&mut st, &c);
    assert_eq!(m.get16(0x3000, 8), vec![9, 8, 7, 6, 5, 4, 3, 2]);
}

#[test]
fn mixer_adds_scaled_input() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let mut c = load_to(&mut m, 0x100, &[0x4000; 16]);
    c.extend(load_to(&mut m, 0x200, &[100; 16]));
    // count for the mixer comes from SETBUFF; gain 0x4000 is one half.
    c.push(setbuff(0, 0, 32));
    c.push((0x0C00_4000, (0x100 << 16) | 0x200));
    c.extend(save_from(0x200, 16));
    m.run(&mut st, &c);
    assert_eq!(m.get16(0x3000, 16), vec![100 + 0x2000; 16]);
}

#[test]
fn mixer_saturates() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let mut c = load_to(&mut m, 0x100, &[0x7FFF; 16]);
    c.extend(load_to(&mut m, 0x200, &[0x7000; 16]));
    c.push(setbuff(0, 0, 32));
    c.push((0x0C00_7FFF, (0x100 << 16) | 0x200));
    c.extend(save_from(0x200, 16));
    m.run(&mut st, &c);
    assert_eq!(m.get16(0x3000, 16), vec![0x7FFF; 16]);
}

#[test]
fn interleave_merges_l_r() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let mut c = load_to(&mut m, 0x100, &[1, 2, 3, 4]);
    c.extend(load_to(&mut m, 0x200, &[-1, -2, -3, -4]));
    // count 8 bytes: 4 samples from each side, 8 out.
    c.push(setbuff(0, 0x300, 8));
    c.push((0x0D00_0000, (0x100 << 16) | 0x200));
    c.extend(save_from(0x300, 8));
    m.run(&mut st, &c);
    assert_eq!(m.get16(0x3000, 8), vec![1, -1, 2, -2, 3, -3, 4, -4]);
}

#[test]
fn adpcm_decodes_a_frame_with_a_zero_codebook() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    // A zero codebook (one predictor, 16 entries) from 0x4000.
    let book = vec![(0x0B00_0020, 0x4000)];
    // One frame: header scale 2, predictor 0; nibbles 1,2,...,7,-1 twice.
    let frame = [0x20u8, 0x12, 0x34, 0x56, 0x7F, 0x12, 0x34, 0x56, 0x7F];
    m.0[0x2000..0x2009].copy_from_slice(&frame);
    let mut c = book;
    c.push(setbuff(0x100, 0, 9));
    c.push(loadbuff(0x2000));
    c.push(setbuff(0x100, 0x200, 32));
    c.push((0x0101_0000, 0x5000)); // A_INIT, state at 0x5000
    c.extend(save_from(0x200, 32));
    m.run(&mut st, &c);
    let want: Vec<i16> = [1, 2, 3, 4, 5, 6, 7, -1, 1, 2, 3, 4, 5, 6, 7, -1].iter().map(|n| n * 4).collect();
    // The output starts with the (cleared) last frame; the decoded frame follows.
    assert_eq!(m.get16(0x3000, 16), vec![0; 16]);
    assert_eq!(m.get16(0x3020, 16), want);
    // The last 16 samples are saved as the next frame's history.
    assert_eq!(m.get16(0x5000, 16), want);
}

#[test]
fn adpcm_uses_the_predictor_history() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    // Codebook: book[0] all zero, book[1][0] = 1024 (0.5 in 4.11): the first
    // output sample adds half of the previous one.
    let mut book = vec![0i16; 16];
    book[8] = 1024;
    m.put16(0x4000, &book);
    // History (state): last sample 100.
    let mut hist = vec![0i16; 16];
    hist[15] = 100;
    m.put16(0x5000, &hist);
    m.0[0x2000..0x2009].copy_from_slice(&[0x00, 0, 0, 0, 0, 0, 0, 0, 0]);
    let c = vec![
        (0x0B00_0020, 0x4000),
        setbuff(0x100, 0, 9),
        loadbuff(0x2000),
        setbuff(0x100, 0x200, 32),
        (0x0100_0000, 0x5000), // not A_INIT: state from 0x5000
        setbuff(0, 0x220, 2),
        savebuff(0x3000),
    ];
    m.run(&mut st, &c);
    assert_eq!(m.get16(0x3000, 1), vec![50]);
}

#[test]
fn resample_ratio_1_copies_with_three_sample_delay() {
    // As the microcode: 4 samples of history, the window starting at the
    // oldest, so a sample comes out 3 samples later.
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let input: Vec<i16> = (1..=16).map(|i| i * 100).collect();
    let mut c = load_to(&mut m, 0x100, &input);
    c.push(setbuff(0x100, 0x300, 32));
    c.push((0x0501_8000, 0x5000)); // A_INIT, pitch 1.0 (0x8000 in 1.15)
    c.extend(save_from(0x300, 16));
    m.run(&mut st, &c);
    let out = m.get16(0x3000, 16);
    assert_eq!(&out[..4], &[0, 0, 0, 100]);
    assert_eq!(out[15], 1300);
}

#[test]
fn resample_half_speed_doubles_samples() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let input: Vec<i16> = vec![1000; 32];
    let mut c = load_to(&mut m, 0x100, &input);
    c.push(setbuff(0x100, 0x300, 32));
    c.push((0x0501_4000, 0x5000)); // pitch 0.5
    c.extend(save_from(0x300, 16));
    m.run(&mut st, &c);
    let out = m.get16(0x3000, 16);
    // After the delay fills, a constant input stays constant.
    assert!(out[8..].iter().all(|&s| s == 1000), "{out:?}");
}

#[test]
fn setvol_then_envmixer_scales() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let mut c = load_to(&mut m, 0x100, &[0x4000; 16]);
    c.push(clearbuff(0x200, 32));
    c.push(clearbuff(0x300, 32));
    c.push(clearbuff(0x400, 32));
    c.push(clearbuff(0x500, 32));
    // Volumes: left and right 0x4000, already at target; dry 0x7FFF, wet 0.
    c.push((0x0906_4000, 0)); // A_VOL | A_LEFT
    c.push((0x0904_4000, 0)); // A_VOL (right)
    c.push((0x0902_4000, 0x0001_0000)); // A_LEFT rate: target 0x4000, rate 1.0
    c.push((0x0900_4000, 0x0001_0000)); // right
    c.push((0x0908_7FFF, 0)); // A_AUX: dry 0x7FFF, wet 0
    c.push((0x0808_0300, (0x400 << 16) | 0x500)); // aux: dry right, wet left, wet right
    c.push(setbuff(0x100, 0x200, 32));
    c.push((0x0301_0000, 0x5000)); // A_INIT
    c.extend(save_from(0x200, 16));
    m.run(&mut st, &c);
    let out = m.get16(0x3000, 16);
    assert!(out.iter().all(|&s| (0x1FFE..=0x2000).contains(&s)), "{out:?}");
    let mut c = save_from(0x300, 16);
    c.extend([setbuff(0, 0x400, 32), savebuff(0x3100)]);
    m.run(&mut st, &c);
    assert!(m.get16(0x3000, 16).iter().all(|&s| (0x1FFE..=0x2000).contains(&s)), "dry right");
    assert!(m.get16(0x3100, 16).iter().all(|&s| s == 0), "no wet");
}

#[test]
fn unknown_command_is_skipped() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let mut c = vec![(0x1F00_0000, 0)];
    c.extend(load_to(&mut m, 0x100, &[3, 4]));
    c.extend(save_from(0x100, 2));
    m.run(&mut st, &c);
    assert_eq!(m.get16(0x3000, 2), vec![3, 4]);
}

#[test]
fn adpcm_and_polef_saturate_instead_of_overflowing() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    m.put16(0x4000, &[i16::MAX; 16]);
    let mut hist = vec![i16::MAX; 16];
    hist[14] = i16::MAX;
    m.put16(0x5000, &hist);
    // Scale 12, every nibble 7: the largest residuals with the largest book.
    m.0[0x2000..0x2009].copy_from_slice(&[0xC0, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77]);
    let c = vec![
        (0x0B00_0020, 0x4000),
        setbuff(0x100, 0, 9),
        loadbuff(0x2000),
        setbuff(0x100, 0x200, 32),
        (0x0100_0000, 0x5000),
        setbuff(0, 0x220, 32),
        savebuff(0x3000),
        // The pole filter over the decoded (saturated) samples, gain max.
        setbuff(0x220, 0x300, 32),
        (0x0E00_7FFF, 0x5100),
        setbuff(0, 0x300, 32),
        savebuff(0x3100),
    ];
    m.run(&mut st, &c);
    assert!(m.get16(0x3000, 16).iter().all(|&s| s == i16::MAX), "adpcm saturated: {:?}", m.get16(0x3000, 16));
    assert!(m.get16(0x3100, 16).iter().all(|&s| s == i16::MAX), "polef saturated: {:?}", m.get16(0x3100, 16));
}

/// Scales above 12 shift by 12, as the microcode does: they used to shift
/// by up to 15 and blow those frames up to the ceiling (crackle).
#[test]
fn adpcm_scales_above_12_shift_by_12() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let frame = [0xD0u8, 0x12, 0x34, 0x56, 0x7F, 0x12, 0x34, 0x56, 0x7F]; // scale 13
    m.0[0x2000..0x2009].copy_from_slice(&frame);
    let mut c = vec![(0x0B00_0020, 0x4000)];
    c.push(setbuff(0x100, 0, 9));
    c.push(loadbuff(0x2000));
    c.push(setbuff(0x100, 0x200, 32));
    c.push((0x0101_0000, 0x5000));
    c.extend(save_from(0x220, 16));
    m.run(&mut st, &c);
    let want: Vec<i16> = [1, 2, 3, 4, 5, 6, 7, -1, 1, 2, 3, 4, 5, 6, 7, -1].iter().map(|n| n * 4096).collect();
    assert_eq!(m.get16(0x3000, 16), want);
}

/// An envelope mixer run of `n` samples of 0x7FFF into dry left at 0x200;
/// returns dry left. `init` sets volume 0x1000 ramping toward 0x7000 at x1.125
/// per 8 samples; without it the run carries on from the state at 0x5000.
fn ramp_run(m: &mut Mem, st: &mut AudioState, init: bool, aux: bool, n: usize) -> Vec<i16> {
    let mut c = load_to(m, 0x100, &vec![0x7FFF; n]);
    for at in [0x200, 0x300, 0x400, 0x500] {
        c.push(clearbuff(at, n as u32 * 2));
    }
    c.push((0x0906_1000, 0)); // A_VOL | A_LEFT: 0x1000
    c.push((0x0904_1000, 0)); // A_VOL right
    c.push((0x0902_7000, 0x0001_2000)); // A_LEFT target 0x7000, rate 1.125
    c.push((0x0900_7000, 0x0001_2000));
    c.push((0x0908_7FFF, 0x7FFF)); // dry, wet
    c.push((0x0808_0300, (0x400 << 16) | 0x500));
    c.push(setbuff(0x100, 0x200, n as u32 * 2));
    let flags = (init as u32) | if aux { 0x08 } else { 0 };
    c.push((0x0300_0000 | (flags << 16), 0x5000));
    c.extend(save_from(0x200, n));
    m.run(st, &c);
    m.get16(0x3000, n)
}

/// The volume moves every sample, not in steps every 8 (zipper buzz), and
/// carries on smoothly into the next task.
#[test]
fn envmixer_volume_ramps_every_sample() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let first = ramp_run(&mut m, &mut st, true, true, 64);
    for i in 1..64 {
        assert!(first[i] > first[i - 1], "sample {i}: {} after {}: {first:?}", first[i], first[i - 1]);
    }
    let next = ramp_run(&mut m, &mut st, false, true, 64);
    assert!(next[0] > first[63] && next[0] - first[63] < 400, "{} then {}", first[63], next[0]);
    assert!(next[63] > next[0]);
}

/// Without the aux flag only the dry outputs are written.
#[test]
fn envmixer_without_aux_leaves_the_wet_buffers() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let dry = ramp_run(&mut m, &mut st, true, false, 16);
    assert!(dry.iter().all(|&s| s > 0));
    let c = vec![setbuff(0, 0x400, 32), savebuff(0x3100)];
    m.run(&mut st, &c);
    assert!(m.get16(0x3100, 16).iter().all(|&s| s == 0), "wet left written: {:?}", m.get16(0x3100, 16));
}

/// The pole filter works in Q14, as the microcode does: feedback of 0.5
/// (0x2000) halves the last output. It used the ADPCM predictor's Q11 and
/// fed back eight times too much, so the reverb's low-pass rang and
/// saturated (a buzz on everything).
#[test]
fn polef_feedback_is_q14() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    // Coefficients: h1 all 0x2000 (0.5), h2 all zero.
    let mut book = vec![0x2000i16; 8];
    book.extend([0i16; 8]);
    m.put16(0x4000, &book);
    let mut c = vec![(0x0B00_0020, 0x4000)];
    // First run (init), gain 1.0: the output is the input, whose 7th
    // sample (the feedback history) is 1000.
    c.extend(load_to(&mut m, 0x100, &[0, 0, 0, 0, 0, 0, 1000, 0]));
    c.push(setbuff(0x100, 0x200, 16));
    c.push((0x0E01_4000, 0x5000));
    c.extend(save_from(0x200, 8));
    m.run(&mut st, &c);
    assert_eq!(m.get16(0x3000, 8), vec![0, 0, 0, 0, 0, 0, 1000, 0]);
    // Second run over silence: every output is 0.5 x 1000.
    let mut c = load_to(&mut m, 0x100, &[0; 8]);
    c.push(setbuff(0x100, 0x200, 16));
    c.push((0x0E00_4000, 0x5000));
    c.extend(save_from(0x200, 8));
    m.run(&mut st, &c);
    assert_eq!(m.get16(0x3000, 8), vec![500; 8]);
}

/// Resampling a smooth sine in chunks, driven the way libultra's resampler
/// drives the microcode (the CPU works out how many new input samples each
/// chunk needs from a float position, and supplies exactly those): the
/// joined output stays smooth. Splices here were crackle.
#[test]
fn resampling_in_chunks_joins_seamlessly() {
    for ratio in [0.73f64, 1.0, 1.37, 1.9] {
        let mut m = Mem::new();
        let mut st = AudioState::default();
        let wave = |i: usize| (10000.0 * (i as f64 * std::f64::consts::TAU / 97.0).sin()) as i16;
        let incr = (ratio * 32768.0) as u32; // the pitch the CPU sends
        let ratio = incr as f64 / 32768.0;
        let (mut delta, mut next_in) = (0.0f64, 0usize);
        let mut out = Vec::new();
        for call in 0..40 {
            let n_out = 184;
            let fin = delta + ratio * n_out as f64;
            let n_in = fin as usize;
            delta = fin - n_in as f64;
            let input: Vec<i16> = (next_in..next_in + n_in).map(wave).collect();
            next_in += n_in;
            let mut c = load_to(&mut m, 0x200, &input);
            c.push(setbuff(0x200, 0x600, n_out as u32 * 2));
            c.push((0x0500_0000 | if call == 0 { 0x0001_0000 } else { 0 } | incr, 0x5000));
            c.extend(save_from(0x600, n_out));
            m.run(&mut st, &c);
            out.extend(m.get16(0x3000, n_out));
        }
        let worst = out.windows(2).skip(8).map(|w| (w[1] as i32 - w[0] as i32).abs()).max().unwrap();
        let smooth = (10000.0 * std::f64::consts::TAU / 97.0 * ratio * 1.2) as i32 + 50;
        assert!(worst <= smooth, "ratio {ratio}: a step of {worst} (a smooth wave steps at most {smooth})");
    }
}

/// The decoder's output starts with the voice's saved last frame (16
/// samples), then the newly decoded frames, as the microcode lays it out:
/// libultra points the resampler back into that last frame to pick up the
/// samples a voice left unused. Writing the new frames first shifted every
/// voice by 16 samples (a splice at every chunk, the crackle).
#[test]
fn adpcm_output_starts_with_the_saved_last_frame() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let last: Vec<i16> = (1..=16).map(|i| i * 100).collect();
    m.put16(0x5000, &last);
    m.0[0x2000..0x2009].copy_from_slice(&[0x00, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11]);
    let mut c = vec![(0x0B00_0020, 0x4000)];
    c.push(setbuff(0x100, 0, 9));
    c.push(loadbuff(0x2000));
    c.push(setbuff(0x100, 0x200, 32));
    c.push((0x0100_0000, 0x5000)); // continuing: the last frame from 0x5000
    c.extend(save_from(0x200, 32));
    m.run(&mut st, &c);
    assert_eq!(m.get16(0x3000, 16), last, "the saved last frame comes first");
    assert_eq!(m.get16(0x3020, 16), vec![1; 16], "then the decoded frame");
}

/// The pole filter's state is the microcode's 8 bytes (its last four
/// outputs); the game keeps other data right after it. Writing history at
/// +28 overwrote a field of the game's reverb structure every frame.
#[test]
fn polef_writes_only_its_8_byte_state() {
    let mut m = Mem::new();
    let mut st = AudioState::default();
    let after: Vec<i16> = (0..12).map(|i| 0x0101 * (i + 1)).collect();
    m.put16(0x5008, &after);
    m.put16(0x4000, &[0x2000i16; 16]);
    let mut c = vec![(0x0B00_0020, 0x4000)];
    c.extend(load_to(&mut m, 0x100, &[100, 200, 300, 400, 500, 600, 700, 800]));
    c.push(setbuff(0x100, 0x200, 16));
    c.push((0x0E01_4000, 0x5000));
    c.extend(save_from(0x200, 8));
    m.run(&mut st, &c);
    let out = m.get16(0x3000, 8);
    assert_eq!(m.get16(0x5008, 12), after, "bytes after the state untouched");
    assert_eq!(m.get16(0x5000, 4), out[4..8].to_vec(), "the state is the last four outputs");
}

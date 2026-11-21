//! The sound queue between the game and the audio device, simulated: the
//! game pushes a frame of samples at 59.94 Hz with the jitter a real window
//! has, the device pulls 10 ms blocks at 48 kHz on its own clock.

use cfgame::audio::AudioRing;

const GAME_RATE: u32 = 22047;
const DEVICE_RATE: u32 = 48000;

/// A cheap repeatable random number in 0..1.
fn rnd(seed: &mut u64) -> f64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed % 10_000) as f64 / 10_000.0
}

/// Runs `secs` seconds; returns the ring and every frame the device got
/// after the first half second.
fn simulate(secs: f64, jitter_ms: f64, hiccup_every: usize) -> (AudioRing, Vec<[f32; 2]>) {
    let mut ring = AudioRing::new(DEVICE_RATE);
    let mut seed = 0x1234_5678u64;
    let frame = 1.0 / 59.94;
    let mut next_push = 0.0f64;
    let mut next_pull = 0.0f64;
    let mut src_frac = 0.0f64;
    let mut pushes = 0usize;
    let mut heard = Vec::new();
    while next_push.min(next_pull) < secs {
        if next_push <= next_pull {
            // One game frame of a constant tone: left +0.5, right -0.5.
            src_frac += GAME_RATE as f64 * frame;
            let n = src_frac as usize;
            src_frac -= n as f64;
            let samples: Vec<i16> = (0..n).flat_map(|_| [16384i16, -16384]).collect();
            ring.push(&samples, GAME_RATE);
            pushes += 1;
            let late = if hiccup_every > 0 && pushes % hiccup_every == 0 { 0.030 } else { 0.0 };
            next_push = pushes as f64 * frame + (rnd(&mut seed) - 0.5) * jitter_ms / 1000.0 + late;
        } else {
            let mut out = vec![0f32; 480 * 2];
            ring.pull(&mut out);
            if next_pull >= 0.5 {
                heard.extend(out.chunks(2).map(|c| [c[0], c[1]]));
            }
            next_pull += 0.010;
        }
    }
    (ring, heard)
}

#[test]
fn jittery_frames_never_starve_the_device() {
    let (ring, heard) = simulate(60.0, 8.0, 0);
    let silent = heard.iter().filter(|f| f[0] == 0.0).count();
    assert_eq!(ring.underruns, 0, "the device ran dry {} times", ring.underruns);
    assert_eq!(silent, 0, "{silent} silent frames after start-up");
}

#[test]
fn a_late_frame_now_and_then_is_absorbed() {
    // A 30 ms stall every 5 seconds (a window resize, a slow frame).
    let (ring, _) = simulate(60.0, 8.0, 300);
    assert_eq!(ring.underruns, 0, "the device ran dry {} times", ring.underruns);
}

#[test]
fn left_and_right_never_swap() {
    let (_, heard) = simulate(30.0, 8.0, 300);
    let swapped = heard.iter().filter(|f| f[0] < 0.0 || f[1] > 0.0).count();
    assert_eq!(swapped, 0, "{swapped} frames with left and right swapped");
}

#[test]
fn latency_stays_bounded() {
    let (ring, _) = simulate(60.0, 8.0, 300);
    let queued_ms = ring.queued_frames() as f64 * 1000.0 / DEVICE_RATE as f64;
    assert!(queued_ms < 150.0, "{queued_ms:.0} ms queued");
}

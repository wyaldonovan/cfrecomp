//! Sound out through cpal. The game's samples go into a ring the device
//! drains; with no device, or when the device fails, the game simply runs
//! silent. Pacing never waits on audio.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The queue between the game and the device: the game's samples,
/// resampled to the device rate, interleaved stereo.
pub struct AudioRing {
    q: VecDeque<f32>,
    out_rate: u32,
    /// Fractional source position carried between pushes.
    frac: f64,
    last: [f32; 2],
    pub volume: f32,
    /// Times the device found the queue empty.
    pub underruns: u64,
    /// Waiting for the cushion to fill before playing (at start, after a
    /// run dry).
    filling: bool,
    /// The last frame the device got, held through an underrun.
    held: [f32; 2],
}

/// The cushion of queued sound the queue keeps, in milliseconds: frames
/// arrive with jitter, the device pulls on its own clock.
const CUSHION_MS: usize = 64;

impl AudioRing {
    pub fn new(out_rate: u32) -> AudioRing {
        AudioRing { q: VecDeque::new(), out_rate, frac: 0.0, last: [0.0; 2], volume: 1.0, underruns: 0, filling: true, held: [0.0; 2] }
    }

    /// The cushion in stereo frames.
    fn cushion(&self) -> usize {
        self.out_rate as usize * CUSHION_MS / 1000
    }

    /// Stereo frames waiting for the device.
    pub fn queued_frames(&self) -> usize {
        self.q.len() / 2
    }

    /// Queues interleaved stereo samples at `rate`, resampled to the device.
    pub fn push(&mut self, samples: &[i16], rate: u32) {
        if rate == 0 {
            return;
        }
        let vol = self.volume;
        // Steer the queue toward the cushion by resampling up to 0.5% faster
        // or slower: it absorbs the drift between the game's 59.94 Hz and
        // the device clock, far too little to hear.
        let target = self.cushion() as f64;
        let off = ((self.queued_frames() as f64 - target) / target).clamp(-1.0, 1.0);
        let step = rate as f64 / self.out_rate as f64 * (1.0 + 0.005 * off);
        let frames = samples.len() / 2;
        let get = |i: usize, c: usize, last: &[f32; 2]| -> f32 {
            if i == 0 {
                last[c]
            } else {
                samples[(i - 1) * 2 + c] as f32 / 32768.0
            }
        };
        // Position 0 is the last sample of the previous push.
        let mut pos = self.frac;
        while pos + 1.0 <= frames as f64 {
            let i = pos as usize;
            let t = (pos - i as f64) as f32;
            for c in 0..2 {
                let a = get(i, c, &self.last);
                let b = get(i + 1, c, &self.last);
                self.q.push_back((a + (b - a) * t) * vol);
            }
            pos += step;
        }
        self.frac = pos - frames as f64;
        if frames > 0 {
            self.last = [samples[(frames - 1) * 2] as f32 / 32768.0, samples[(frames - 1) * 2 + 1] as f32 / 32768.0];
        }
        // Keep latency bounded: drop whole frames beyond four cushions.
        let cap = self.cushion() * 4 * 2;
        if self.q.len() > cap {
            let extra = (self.q.len() - cap + 1) & !1;
            self.q.drain(..extra);
        }
    }

    /// Fills interleaved stereo `out` for the device.
    pub fn pull(&mut self, out: &mut [f32]) {
        if self.filling && self.queued_frames() >= self.cushion() {
            self.filling = false;
        }
        for frame in out.chunks_mut(2) {
            if !self.filling && self.q.len() >= 2 {
                self.held = [self.q.pop_front().unwrap_or(0.0), self.q.pop_front().unwrap_or(0.0)];
            } else {
                if !self.filling {
                    // Ran dry: hold the last sound and wait for the cushion again.
                    self.underruns += 1;
                    self.filling = true;
                }
                // Fade what is held, so a gap is soft, not a click.
                self.held = self.held.map(|v| v * 0.995);
            }
            frame[0] = self.held[0];
            if frame.len() > 1 {
                frame[1] = self.held[1];
            }
        }
    }
}

struct Sink {
    _stream: cpal::Stream,
    ring: Arc<Mutex<AudioRing>>,
    dead: Arc<AtomicBool>,
}

pub struct AudioOut {
    sink: Option<Sink>,
    pub volume: f32,
}

impl AudioOut {
    pub fn silent() -> AudioOut {
        AudioOut { sink: None, volume: 1.0 }
    }

    /// Opens the default output device; silent if there is none.
    pub fn new() -> AudioOut {
        match Self::open() {
            Ok(sink) => AudioOut { sink: Some(sink), ..Self::silent() },
            Err(e) => {
                eprintln!("cfgame: no sound: {e}");
                Self::silent()
            }
        }
    }

    pub fn is_silent(&self) -> bool {
        self.sink.as_ref().is_none_or(|s| s.dead.load(Ordering::Relaxed))
    }

    fn open() -> Result<Sink, String> {
        let device = cpal::default_host().default_output_device().ok_or("no output device")?;
        let supported = device.default_output_config().map_err(|e| e.to_string())?;
        let channels = supported.channels() as usize;
        let rate = supported.sample_rate().0;
        let config: cpal::StreamConfig = supported.config();
        let ring = Arc::new(Mutex::new(AudioRing::new(rate)));
        let dead = Arc::new(AtomicBool::new(false));
        let (r, d) = (ring.clone(), dead.clone());
        let err = move |e| {
            eprintln!("cfgame: sound device failed: {e}");
            d.store(true, Ordering::Relaxed);
        };
        let mut stereo = Vec::new();
        let fill = move |out: &mut [f32]| {
            let frames = out.len() / channels.max(1);
            stereo.resize(frames * 2, 0.0);
            r.lock().unwrap_or_else(|p| p.into_inner()).pull(&mut stereo);
            for (frame, lr) in out.chunks_mut(channels).zip(stereo.chunks(2)) {
                for (c, s) in frame.iter_mut().enumerate() {
                    *s = match c {
                        0 => lr[0],
                        1 => lr[1],
                        _ => 0.0,
                    };
                }
            }
        };
        let mut fill = fill;
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => device.build_output_stream(&config, move |o: &mut [f32], _| fill(o), err, None),
            cpal::SampleFormat::I16 => {
                let mut buf = Vec::new();
                device.build_output_stream(
                    &config,
                    move |o: &mut [i16], _| {
                        buf.resize(o.len(), 0.0);
                        fill(&mut buf);
                        for (d, s) in o.iter_mut().zip(&buf) {
                            *d = (s * 32767.0) as i16;
                        }
                    },
                    err,
                    None,
                )
            }
            other => return Err(format!("unsupported sample format {other:?}")),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Sink { _stream: stream, ring, dead })
    }

    /// Queues interleaved stereo samples at `rate`, resampled to the device.
    pub fn push(&mut self, samples: &[i16], rate: u32) {
        let Some(sink) = self.sink.as_ref() else { return };
        if sink.dead.load(Ordering::Relaxed) {
            return;
        }
        let mut ring = sink.ring.lock().unwrap_or_else(|p| p.into_inner());
        ring.volume = self.volume;
        ring.push(samples, rate);
    }

    /// How many times the device found no sound waiting.
    pub fn underruns(&self) -> u64 {
        self.sink.as_ref().map_or(0, |s| s.ring.lock().unwrap_or_else(|p| p.into_inner()).underruns)
    }
}

impl Default for AudioOut {
    fn default() -> Self {
        Self::new()
    }
}

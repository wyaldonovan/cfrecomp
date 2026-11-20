//! Sound out through cpal. The game's samples go into a ring the device
//! drains; with no device, or when the device fails, the game simply runs
//! silent. Pacing never waits on audio.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

struct Sink {
    _stream: cpal::Stream,
    ring: Arc<Mutex<VecDeque<f32>>>,
    rate: u32,
    dead: Arc<AtomicBool>,
}

pub struct AudioOut {
    sink: Option<Sink>,
    /// Fractional source position carried between pushes.
    frac: f64,
    last: [f32; 2],
    pub volume: f32,
}

impl AudioOut {
    pub fn silent() -> AudioOut {
        AudioOut { sink: None, frac: 0.0, last: [0.0; 2], volume: 1.0 }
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
        let ring: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::new()));
        let dead = Arc::new(AtomicBool::new(false));
        let (r, d) = (ring.clone(), dead.clone());
        let err = move |e| {
            eprintln!("cfgame: sound device failed: {e}");
            d.store(true, Ordering::Relaxed);
        };
        let fill = move |out: &mut [f32]| {
            let mut q = r.lock().unwrap_or_else(|p| p.into_inner());
            for frame in out.chunks_mut(channels) {
                let l = q.pop_front().unwrap_or(0.0);
                let rr = q.pop_front().unwrap_or(l);
                for (c, s) in frame.iter_mut().enumerate() {
                    *s = match c {
                        0 => l,
                        1 => rr,
                        _ => 0.0,
                    };
                }
            }
        };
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
        Ok(Sink { _stream: stream, ring, rate, dead })
    }

    /// Queues interleaved stereo samples at `rate`, resampled to the device.
    pub fn push(&mut self, samples: &[i16], rate: u32) {
        let vol = self.volume;
        let Some(sink) = self.sink.as_ref() else { return };
        if sink.dead.load(Ordering::Relaxed) || rate == 0 {
            return;
        }
        let step = rate as f64 / sink.rate as f64;
        let frames = samples.len() / 2;
        let mut out = Vec::with_capacity((frames as f64 / step) as usize * 2 + 4);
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
                out.push((a + (b - a) * t) * vol);
            }
            pos += step;
        }
        self.frac = pos - frames as f64;
        if frames > 0 {
            self.last = [samples[(frames - 1) * 2] as f32 / 32768.0, samples[(frames - 1) * 2 + 1] as f32 / 32768.0];
        }
        let mut q = sink.ring.lock().unwrap_or_else(|p| p.into_inner());
        q.extend(out);
        // Keep latency bounded: at most a quarter second queued.
        let cap = sink.rate as usize / 2;
        while q.len() > cap {
            q.pop_front();
        }
    }
}

impl Default for AudioOut {
    fn default() -> Self {
        Self::new()
    }
}

//! Co-host microphone. Stream Director records the mic itself and sends the sound to the overlay,
//! which hands it to Anam as the avatar's "ears". This way OBS needs no special start-up flag, you
//! can pick any microphone, and the mic is opened in Windows' normal *shared* mode, so OBS and
//! other apps keep using the same mic at the same time.
//!
//! Sound is sent as 16 kHz mono 16-bit PCM in 40 ms chunks (what speech recognition wants).

use serde::Serialize;

/// Sample rate sent to the overlay.
pub const RATE: u32 = 16_000;
/// Samples per chunk (40 ms).
pub const CHUNK: usize = (RATE as usize) * 40 / 1000;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct MicInfo {
    pub name: String,
    /// The microphone Windows uses by default.
    pub is_default: bool,
}

/// Messages from a running capture.
#[derive(Debug)]
pub enum MicMsg {
    Chunk(Vec<i16>),
    Error(String),
}

/// Turns interleaved samples (any rate, any number of channels) into 16 kHz mono chunks.
/// Downmixes by averaging channels, smooths with a short moving average (so higher frequencies
/// don't fold into the speech band), then resamples with linear interpolation.
pub struct Converter {
    channels: usize,
    step: f64,
    next_t: f64,
    n: u64,
    prev: f32,
    window: Vec<f32>,
    w_pos: usize,
    w_sum: f32,
    out: Vec<i16>,
}

impl Converter {
    pub fn new(in_rate: u32, channels: u16) -> Self {
        let step = in_rate.max(1) as f64 / RATE as f64;
        let len = (step.floor() as usize).max(1);
        Self {
            channels: channels.max(1) as usize,
            step,
            next_t: 0.0,
            n: 0,
            prev: 0.0,
            window: vec![0.0; len],
            w_pos: 0,
            w_sum: 0.0,
            out: Vec::with_capacity(CHUNK),
        }
    }

    /// Feeds interleaved samples in -1.0..1.0; calls `emit` for every finished 40 ms chunk.
    pub fn push(&mut self, interleaved: &[f32], emit: &mut dyn FnMut(Vec<i16>)) {
        for frame in interleaved.chunks(self.channels) {
            let mono = frame.iter().sum::<f32>() / frame.len() as f32;
            // Moving average over `window.len()` input samples.
            self.w_sum += mono - self.window[self.w_pos];
            self.window[self.w_pos] = mono;
            self.w_pos = (self.w_pos + 1) % self.window.len();
            let cur = self.w_sum / self.window.len() as f32;
            let n = self.n as f64;
            while self.next_t <= n {
                let frac = (self.next_t - (n - 1.0)).clamp(0.0, 1.0) as f32;
                let v = self.prev + (cur - self.prev) * frac;
                self.out.push((v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16);
                self.next_t += self.step;
                if self.out.len() == CHUNK {
                    emit(std::mem::replace(&mut self.out, Vec::with_capacity(CHUNK)));
                }
            }
            self.prev = cur;
            self.n += 1;
        }
    }
}

/// Loudness of a chunk for the level meter: 0.0 (silent, -60 dB or less) to 1.0 (full scale).
pub fn level(chunk: &[i16]) -> f32 {
    if chunk.is_empty() {
        return 0.0;
    }
    let sum: f64 = chunk
        .iter()
        .map(|&s| {
            let v = s as f64 / i16::MAX as f64;
            v * v
        })
        .sum();
    let rms = (sum / chunk.len() as f64).sqrt();
    if rms <= 0.0 {
        return 0.0;
    }
    let db = 20.0 * rms.log10();
    ((db + 60.0) / 60.0).clamp(0.0, 1.0) as f32
}

/// Little-endian bytes of a chunk, as sent to the overlay.
pub fn to_bytes(chunk: &[i16]) -> Vec<u8> {
    chunk.iter().flat_map(|s| s.to_le_bytes()).collect()
}

/// A running capture. Recording stops when this is dropped.
pub struct Capture {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The microphone actually used (its name).
    pub device: String,
    /// Set when the chosen microphone wasn't found and the Windows default was used instead.
    pub fell_back: bool,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

type Sink = tokio::sync::mpsc::Sender<MicMsg>;

/// Lists microphones.
pub fn list() -> anyhow::Result<Vec<MicInfo>> {
    if fake::enabled() {
        return Ok(vec![MicInfo {
            name: fake::NAME.into(),
            is_default: true,
        }]);
    }
    imp::list()
}

/// Starts recording `device` (empty = the Windows default). Chunks and errors go to `tx`; if the
/// receiver falls behind, chunks are dropped rather than piling up.
pub fn start(device: &str, tx: Sink) -> anyhow::Result<Capture> {
    if fake::enabled() {
        return Ok(fake::start(tx));
    }
    imp::start(device, tx)
}

/// A test microphone for development builds (`SD_FAKE_MIC=1`): a 220 Hz tone, 48 kHz stereo,
/// sent through the same conversion as a real mic. Lets the whole path be tested without hardware.
mod fake {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    pub const NAME: &str = "Test microphone (tone)";

    pub fn enabled() -> bool {
        cfg!(debug_assertions)
            && std::env::var("SD_FAKE_MIC")
                .map(|v| v == "1")
                .unwrap_or(false)
    }

    pub fn start(tx: Sink) -> Capture {
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        std::thread::spawn(move || {
            let mut conv = Converter::new(48_000, 2);
            let mut phase = 0.0f32;
            let step = 220.0 * std::f32::consts::TAU / 48_000.0;
            let mut buf = Vec::with_capacity(960);
            while !stop2.load(Ordering::Relaxed) {
                buf.clear();
                for _ in 0..480 {
                    let v = phase.sin() * 0.3;
                    phase = (phase + step) % std::f32::consts::TAU;
                    buf.push(v);
                    buf.push(v);
                }
                conv.push(&buf, &mut |c| {
                    let _ = tx.try_send(MicMsg::Chunk(c));
                });
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        });
        Capture {
            stop,
            device: NAME.into(),
            fell_back: false,
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use anyhow::{anyhow, Context};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    fn name(d: &cpal::Device) -> String {
        d.description()
            .map(|x| x.name().to_string())
            .unwrap_or_else(|_| d.to_string())
    }

    pub fn list() -> anyhow::Result<Vec<MicInfo>> {
        let host = cpal::default_host();
        let default = host.default_input_device().map(|d| name(&d));
        let mut out: Vec<MicInfo> = host
            .input_devices()
            .context("Windows didn't list the microphones")?
            .map(|d| {
                let n = name(&d);
                MicInfo {
                    is_default: Some(&n) == default.as_ref(),
                    name: n,
                }
            })
            .collect();
        out.dedup_by(|a, b| a.name == b.name);
        Ok(out)
    }

    fn build<T>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        tx: Sink,
    ) -> Result<cpal::Stream, cpal::Error>
    where
        T: cpal::SizedSample,
        f32: cpal::FromSample<T>,
    {
        let mut conv = Converter::new(config.sample_rate, config.channels);
        let mut buf: Vec<f32> = Vec::new();
        let err_tx = tx.clone();
        device.build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _| {
                buf.clear();
                buf.extend(data.iter().map(|s| s.to_sample::<f32>()));
                conv.push(&buf, &mut |c| {
                    let _ = tx.try_send(MicMsg::Chunk(c));
                });
            },
            move |e| {
                let _ = err_tx.try_send(MicMsg::Error(format!("Microphone problem: {e}")));
            },
            None,
        )
    }

    pub fn start(wanted: &str, tx: Sink) -> anyhow::Result<Capture> {
        let wanted = wanted.trim().to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<anyhow::Result<(String, bool)>>();
        // The audio stream lives on its own thread for as long as we record.
        std::thread::spawn(move || {
            let opened = (|| -> anyhow::Result<(cpal::Stream, String, bool)> {
                let host = cpal::default_host();
                let mut fell_back = false;
                let device = if wanted.is_empty() {
                    None
                } else {
                    let found = host
                        .input_devices()
                        .ok()
                        .and_then(|mut it| it.find(|d| name(d) == wanted));
                    fell_back = found.is_none();
                    found
                };
                let device = match device {
                    Some(d) => d,
                    None => host.default_input_device().ok_or_else(|| {
                        anyhow!(
                            "No microphone found. Plug one in or check Windows' sound settings."
                        )
                    })?,
                };
                let used = name(&device);
                let supported = device
                    .default_input_config()
                    .with_context(|| format!("Can't open the microphone \"{used}\""))?;
                let config = supported.config();
                let stream = match supported.sample_format() {
                    cpal::SampleFormat::F32 => build::<f32>(&device, config, tx),
                    cpal::SampleFormat::I16 => build::<i16>(&device, config, tx),
                    cpal::SampleFormat::I32 => build::<i32>(&device, config, tx),
                    cpal::SampleFormat::U16 => build::<u16>(&device, config, tx),
                    cpal::SampleFormat::U8 => build::<u8>(&device, config, tx),
                    cpal::SampleFormat::I8 => build::<i8>(&device, config, tx),
                    cpal::SampleFormat::F64 => build::<f64>(&device, config, tx),
                    other => {
                        return Err(anyhow!(
                            "The microphone \"{used}\" uses a sound format Stream Director can't read ({other:?})"
                        ))
                    }
                }
                .with_context(|| format!("Can't open the microphone \"{used}\""))?;
                stream
                    .play()
                    .with_context(|| format!("Can't start the microphone \"{used}\""))?;
                Ok((stream, used, fell_back))
            })();
            match opened {
                Ok((stream, used, fell_back)) => {
                    let _ = ready_tx.send(Ok((used, fell_back)));
                    while !stop2.load(Ordering::Relaxed) {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    drop(stream);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
        });
        let (device, fell_back) = ready_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .map_err(|_| anyhow!("The microphone didn't open in time"))??;
        Ok(Capture {
            stop,
            device,
            fell_back,
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn list() -> anyhow::Result<Vec<MicInfo>> {
        Ok(Vec::new())
    }

    pub fn start(_device: &str, _tx: Sink) -> anyhow::Result<Capture> {
        anyhow::bail!("Microphone capture is only available on Windows")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, channels: u16, hz: f32, secs: f32, amp: f32) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        let mut v = Vec::with_capacity(n * channels as usize);
        for i in 0..n {
            let s = (i as f32 * hz * std::f32::consts::TAU / rate as f32).sin() * amp;
            for _ in 0..channels {
                v.push(s);
            }
        }
        v
    }

    fn convert(rate: u32, channels: u16, input: &[f32], piece: usize) -> Vec<Vec<i16>> {
        let mut c = Converter::new(rate, channels);
        let mut chunks = Vec::new();
        for p in input.chunks(piece) {
            c.push(p, &mut |ch| chunks.push(ch));
        }
        chunks
    }

    #[test]
    fn one_second_becomes_25_chunks_of_40ms_at_any_rate() {
        for (rate, ch) in [
            (48_000, 2),
            (44_100, 1),
            (16_000, 1),
            (96_000, 2),
            (8_000, 1),
        ] {
            let input = tone(rate, ch, 300.0, 1.0, 0.5);
            // Odd piece sizes: the device hands over buffers of any length.
            let chunks = convert(rate, ch, &input, 333 * ch as usize);
            assert!(
                (24..=25).contains(&chunks.len()),
                "{rate} Hz x{ch}: {} chunks",
                chunks.len()
            );
            assert!(chunks.iter().all(|c| c.len() == CHUNK));
        }
    }

    #[test]
    fn speech_band_survives_and_level_is_sensible() {
        let input = tone(48_000, 2, 440.0, 1.0, 0.5);
        let chunks = convert(48_000, 2, &input, 480);
        let mid = &chunks[10];
        let peak = mid.iter().map(|s| s.unsigned_abs()).max().unwrap() as f32 / i16::MAX as f32;
        assert!(peak > 0.4 && peak < 0.55, "peak {peak}");
        let l = level(mid);
        assert!(l > 0.8 && l < 0.95, "level {l}"); // about -9 dB
        assert_eq!(level(&[0; CHUNK]), 0.0);
        assert!(level(&vec![30; CHUNK]) < 0.1); // hiss
    }

    #[test]
    fn stereo_is_averaged_to_mono() {
        // Left full, right silent -> half level.
        let mut input = Vec::new();
        for s in tone(16_000, 1, 300.0, 0.2, 0.8) {
            input.push(s);
            input.push(0.0);
        }
        let chunks = convert(16_000, 2, &input, 100);
        let peak =
            chunks[2].iter().map(|s| s.unsigned_abs()).max().unwrap() as f32 / i16::MAX as f32;
        assert!((peak - 0.4).abs() < 0.03, "peak {peak}");
    }

    #[test]
    fn bytes_are_little_endian() {
        assert_eq!(to_bytes(&[1, -2]), vec![1, 0, 0xFE, 0xFF]);
    }
}

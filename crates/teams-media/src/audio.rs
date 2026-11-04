//! Call audio: devices (cpal), the mic → Opus → RTP path and the RTP → jitter buffer →
//! Opus → speaker path. The device callbacks only mix to or from mono at the device's
//! own rate (we never change a device's rate) and move samples through two queues; the
//! media thread does the resampling, the codec and the jitter buffer every 20 ms.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::jitter::{JitterBuffer, Playout};
use crate::opus::{self, FRAME_SAMPLES};

/// Jitter buffer depth: 3 packets (60 ms) before playing, at most 15 (300 ms).
const JITTER_DEPTH: usize = 3;
const JITTER_MAX: usize = 15;
/// The speaker starts (and restarts after an underrun) with 40 ms queued, and the queue
/// is capped at 200 ms, so a drifting device clock costs at most that much delay.
const PLAYBACK_PRIME_MS: usize = 40;
const PLAYBACK_MAX_MS: usize = 200;
/// Mic RMS above which we count as talking (about -40 dBFS), and how long it holds.
const TALK_LEVEL: f32 = 0.01;
const TALK_HOLD_FRAMES: u32 = 15;

/// A device as listed in Settings; `id` is what we persist (cpal's `DeviceId` string).
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

pub fn input_devices() -> Vec<DeviceInfo> {
    list(true)
}

pub fn output_devices() -> Vec<DeviceInfo> {
    list(false)
}

fn list(input: bool) -> Vec<DeviceInfo> {
    let host = cpal::default_host();
    let default = if input { host.default_input_device() } else { host.default_output_device() }.and_then(|d| d.id().ok());
    let devices = if input { host.input_devices().map(|d| d.collect::<Vec<_>>()) } else { host.output_devices().map(|d| d.collect()) };
    devices
        .unwrap_or_default()
        .into_iter()
        .filter_map(|d| {
            let id = d.id().ok()?;
            let name = d.description().map(|n| n.name().to_string()).unwrap_or_else(|_| id.to_string());
            Some(DeviceInfo { is_default: Some(&id) == default.as_ref(), id: id.to_string(), name })
        })
        .collect()
}

/// Where our audio comes from. Automated runs use `Tone` or `Silence`, never the mic.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// The mic; `None` (or an id that is gone) is the system default.
    Mic(Option<String>),
    /// A 440 Hz tone at -20 dBFS.
    Tone,
    Silence,
}

/// Where received audio goes. `Discard` still decodes (for the level in [`AudioStats`]).
#[derive(Debug, Clone, PartialEq)]
pub enum Sink {
    Speaker(Option<String>),
    Discard,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AudioConfig {
    pub source: Source,
    pub sink: Sink,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self { source: Source::Silence, sink: Sink::Discard }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AudioStats {
    pub decoded: u64,
    pub fec: u64,
    pub concealed: u64,
    pub late: u64,
    pub overflow: u64,
    /// Playback queue underruns (the speaker had nothing to play).
    pub underruns: u64,
    /// The loudest 20 ms frame since the last stats, mic and received (RMS, 0..1).
    pub mic_peak: f32,
    pub rx_peak: f32,
}

/// What outside code can change or read while the call runs.
#[derive(Default)]
pub struct Controls {
    pub muted: AtomicBool,
}

/// A linear resampler for one mono stream, fed in chunks of any size.
pub struct Resampler {
    /// Input samples per output sample.
    step: f64,
    /// Position of the next output, in input samples, counted from `last`.
    pos: f64,
    last: f32,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Self { step: from as f64 / to as f64, pos: 1.0, last: 0.0 }
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.step == 1.0 {
            out.extend_from_slice(input);
            return;
        }
        // Index 0 is `last` (the previous chunk's final sample), 1.. is `input`.
        let at = |i: usize| if i == 0 { self.last } else { input[i - 1] };
        while self.pos < input.len() as f64 {
            let i = self.pos as usize;
            let frac = (self.pos - i as f64) as f32;
            out.push(at(i) + (at(i + 1) - at(i)) * frac);
            self.pos += self.step;
        }
        self.pos -= input.len() as f64;
        if let Some(&l) = input.last() {
            self.last = l;
        }
    }
}

fn rms(frame: &[f32]) -> f32 {
    (frame.iter().map(|s| s * s).sum::<f32>() / frame.len().max(1) as f32).sqrt()
}

/// One queue between a device callback and the media thread (mono, device rate).
type Queue = Arc<Mutex<VecDeque<f32>>>;

/// The open devices and the codec state; lives on the media thread.
pub struct Pipeline {
    source: Source,
    controls: Arc<Controls>,
    enc: opus::Encoder,
    dec: opus::Decoder,
    jitter: JitterBuffer,
    /// Mic: device-rate mono from the callback, then 48 kHz waiting to be encoded.
    capture: Option<(Queue, Resampler)>,
    mic: Vec<f32>,
    /// Decoded 48 kHz not yet played, then the speaker queue at the device rate.
    decoded: Vec<f32>,
    playback: Option<(Queue, Resampler, Arc<PlaybackState>)>,
    tone_phase: f32,
    talk_hold: u32,
    pub stats: AudioStats,
    _streams: Vec<cpal::Stream>,
}

#[derive(Default)]
struct PlaybackState {
    underruns: std::sync::atomic::AtomicU64,
}

impl Pipeline {
    /// Opens the devices. A device that fails to open is reported in the error list and
    /// left out (the call goes on: silence instead of the mic, nothing on the speaker).
    pub fn new(config: &AudioConfig, controls: Arc<Controls>) -> Result<(Self, Vec<String>), String> {
        let mut errors = Vec::new();
        let mut streams = Vec::new();
        let capture = match &config.source {
            Source::Mic(id) => match open_input(id.as_deref()) {
                Ok((stream, queue, rate)) => {
                    streams.push(stream);
                    Some((queue, Resampler::new(rate, opus::RATE)))
                }
                Err(e) => {
                    errors.push(format!("microphone: {e}"));
                    None
                }
            },
            _ => None,
        };
        let playback = match &config.sink {
            Sink::Speaker(id) => match open_output(id.as_deref()) {
                Ok((stream, queue, rate, state)) => {
                    streams.push(stream);
                    Some((queue, Resampler::new(opus::RATE, rate), state))
                }
                Err(e) => {
                    errors.push(format!("speaker: {e}"));
                    None
                }
            },
            Sink::Discard => None,
        };
        let source = if matches!(config.source, Source::Mic(_)) && capture.is_none() { Source::Silence } else { config.source.clone() };
        let pipeline = Self {
            source,
            controls,
            enc: opus::Encoder::new()?,
            dec: opus::Decoder::new()?,
            jitter: JitterBuffer::new(JITTER_DEPTH, JITTER_MAX),
            capture,
            mic: Vec::new(),
            decoded: Vec::new(),
            playback,
            tone_phase: 0.0,
            talk_hold: 0,
            stats: AudioStats::default(),
            _streams: streams,
        };
        Ok((pipeline, errors))
    }

    /// A received Opus packet (extended sequence number).
    pub fn receive(&mut self, seq: u64, payload: &[u8]) {
        self.jitter.push(seq, payload.to_vec());
    }

    /// Our next 20 ms packet, and whether we are talking (unmuted and above the
    /// threshold, held for 300 ms).
    pub fn next_packet(&mut self) -> (Vec<u8>, bool) {
        let mut frame = vec![0.0f32; FRAME_SAMPLES];
        match &self.source {
            Source::Mic(_) => {
                if let Some((queue, rs)) = &mut self.capture {
                    let raw: Vec<f32> = queue.lock().unwrap().drain(..).collect();
                    rs.process(&raw, &mut self.mic);
                }
                if self.mic.len() >= FRAME_SAMPLES {
                    frame.copy_from_slice(&self.mic[..FRAME_SAMPLES]);
                    self.mic.drain(..FRAME_SAMPLES);
                }
                // Keep at most 60 ms queued if the mic runs faster than our timer.
                let excess = self.mic.len().saturating_sub(3 * FRAME_SAMPLES);
                self.mic.drain(..excess);
            }
            Source::Tone => {
                for s in &mut frame {
                    *s = 0.1 * self.tone_phase.sin();
                    self.tone_phase = (self.tone_phase + 440.0 * std::f32::consts::TAU / opus::RATE as f32) % std::f32::consts::TAU;
                }
            }
            Source::Silence => {}
        }
        if self.controls.muted.load(Ordering::Relaxed) {
            frame.fill(0.0);
        }
        let level = rms(&frame);
        self.stats.mic_peak = self.stats.mic_peak.max(level);
        self.talk_hold = if level > TALK_LEVEL { TALK_HOLD_FRAMES } else { self.talk_hold.saturating_sub(1) };
        let packet = self.enc.encode(&frame).unwrap_or_else(|e| {
            log::warn!("{e}");
            crate::OPUS_SILENCE.to_vec()
        });
        (packet, self.talk_hold > 0)
    }

    /// Plays out 20 ms: decodes (or conceals) from the jitter buffer and queues it for
    /// the speaker.
    pub fn playout(&mut self) {
        while self.decoded.len() < FRAME_SAMPLES {
            let r = match self.jitter.pop() {
                Playout::Packet(p) => self.dec.decode(Some(&p), false, &mut self.decoded).map(|_| self.stats.decoded += 1),
                Playout::Fec(p) => self.dec.decode(Some(&p), true, &mut self.decoded).map(|_| self.stats.fec += 1),
                Playout::Conceal => self.dec.decode(None, false, &mut self.decoded).map(|_| self.stats.concealed += 1),
                Playout::Silence => {
                    self.decoded.resize(self.decoded.len() + FRAME_SAMPLES, 0.0);
                    Ok(())
                }
            };
            if let Err(e) = r {
                log::debug!("{e}");
                self.decoded.resize(self.decoded.len() + FRAME_SAMPLES, 0.0);
            }
        }
        let frame: Vec<f32> = self.decoded.drain(..FRAME_SAMPLES).collect();
        self.stats.rx_peak = self.stats.rx_peak.max(rms(&frame));
        (self.stats.late, self.stats.overflow) = (self.jitter.stats.late, self.jitter.stats.overflow);
        if let Some((queue, rs, state)) = &mut self.playback {
            let mut out = Vec::with_capacity(FRAME_SAMPLES * 2);
            rs.process(&frame, &mut out);
            let mut q = queue.lock().unwrap();
            q.extend(out);
            let max = (rs.step.recip() * opus::RATE as f64) as usize * PLAYBACK_MAX_MS / 1000;
            let excess = q.len().saturating_sub(max);
            q.drain(..excess);
            self.stats.underruns = state.underruns.load(Ordering::Relaxed);
        }
    }

    /// The stats since the last call (peaks reset; counters are totals).
    pub fn take_stats(&mut self) -> AudioStats {
        let s = self.stats;
        (self.stats.mic_peak, self.stats.rx_peak) = (0.0, 0.0);
        s
    }
}

fn find(input: bool, id: Option<&str>) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    let wanted = id.and_then(|id| id.parse::<cpal::DeviceId>().ok()).and_then(|id| host.device_by_id(&id));
    wanted
        .or_else(|| if input { host.default_input_device() } else { host.default_output_device() })
        .ok_or_else(|| "no device".to_string())
}

fn open_input(id: Option<&str>) -> Result<(cpal::Stream, Queue, u32), String> {
    let device = find(true, id)?;
    let config: cpal::StreamConfig = device.default_input_config().map_err(|e| e.to_string())?.into();
    let (rate, channels) = (config.sample_rate, config.channels as usize);
    let queue: Queue = Arc::default();
    let q = queue.clone();
    let max = rate as usize / 2;
    let stream = device
        .build_input_stream(
            config,
            move |data: &[f32], _: &_| {
                let mut q = q.lock().unwrap();
                q.extend(data.chunks(channels).map(|c| c.iter().sum::<f32>() / channels as f32));
                // Nobody draining (media not connected yet): keep the newest 500 ms.
                let excess = q.len().saturating_sub(max);
                q.drain(..excess);
            },
            |e| log::warn!("microphone: {e}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, queue, rate))
}

fn open_output(id: Option<&str>) -> Result<(cpal::Stream, Queue, u32, Arc<PlaybackState>), String> {
    let device = find(false, id)?;
    let config: cpal::StreamConfig = device.default_output_config().map_err(|e| e.to_string())?.into();
    let (rate, channels) = (config.sample_rate, config.channels as usize);
    let queue: Queue = Arc::default();
    let state = Arc::new(PlaybackState::default());
    let (q, st) = (queue.clone(), state.clone());
    let prime = rate as usize * PLAYBACK_PRIME_MS / 1000;
    let mut primed = false;
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [f32], _: &_| {
                let mut q = q.lock().unwrap();
                primed = primed || q.len() >= prime;
                for frame in data.chunks_mut(channels) {
                    let s = if primed { q.pop_front() } else { None };
                    if primed && s.is_none() {
                        primed = false;
                        st.underruns.fetch_add(1, Ordering::Relaxed);
                    }
                    frame.fill(s.unwrap_or(0.0));
                }
            },
            |e| log::warn!("speaker: {e}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, queue, rate, state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_identity_and_rates() {
        let input: Vec<f32> = (0..480).map(|i| i as f32).collect();
        let mut out = Vec::new();
        Resampler::new(48_000, 48_000).process(&input, &mut out);
        assert_eq!(out, input);

        // 44.1 kHz → 48 kHz in uneven chunks: the right count, and a ramp stays a ramp.
        let mut rs = Resampler::new(44_100, 48_000);
        let mut out = Vec::new();
        let ramp: Vec<f32> = (0..4410).map(|i| i as f32).collect();
        for chunk in ramp.chunks(333) {
            rs.process(chunk, &mut out);
        }
        assert!((out.len() as i64 - 4800).abs() <= 1, "{}", out.len());
        for w in out.windows(2).skip(1) {
            assert!((w[1] - w[0] - 44_100.0 / 48_000.0).abs() < 1e-3, "{w:?}");
        }

        // 48 kHz → 16 kHz: every third sample.
        let mut rs = Resampler::new(48_000, 16_000);
        let mut out = Vec::new();
        rs.process(&input, &mut out);
        assert_eq!(out.len(), 160);
        assert_eq!(&out[..3], &[0.0, 3.0, 6.0]);
    }

    #[test]
    fn tone_is_encoded_and_mute_silences_it() {
        let controls = Arc::new(Controls::default());
        let config = AudioConfig { source: Source::Tone, sink: Sink::Discard };
        let (mut p, errors) = Pipeline::new(&config, controls.clone()).unwrap();
        assert!(errors.is_empty());
        let (packet, talking) = p.next_packet();
        assert!(talking && packet.len() > 3);
        controls.muted.store(true, Ordering::Relaxed);
        for _ in 0..TALK_HOLD_FRAMES {
            p.next_packet();
        }
        assert!(!p.next_packet().1);
        assert!((p.take_stats().mic_peak - 0.1 / 2f32.sqrt()).abs() < 0.01);
    }

    #[test]
    fn received_packets_are_decoded_in_order() {
        let (mut p, _) = Pipeline::new(&AudioConfig::default(), Arc::default()).unwrap();
        let mut enc = opus::Encoder::new().unwrap();
        let tone: Vec<f32> = (0..FRAME_SAMPLES).map(|i| 0.3 * (i as f32 * 0.05).sin()).collect();
        for seq in [3u64, 1, 2, 5, 6, 7] {
            p.receive(seq, &enc.encode(&tone).unwrap());
        }
        for _ in 0..7 {
            p.playout();
        }
        let s = p.take_stats();
        // 1, 2, 3 decoded, 4 from 5's FEC, then 5, 6, 7.
        assert_eq!((s.decoded, s.fec, s.concealed), (6, 1, 0));
        assert!(s.rx_peak > 0.1);
    }
}

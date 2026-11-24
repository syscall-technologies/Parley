//! Call audio: devices (cpal), the mic → Opus → RTP path and the RTP → jitter buffer →
//! Opus → speaker path. The device callbacks only mix to or from mono at the device's
//! own rate (we never change a device's rate) and move samples through two queues; the
//! media thread does the resampling, the codec and the jitter buffer every 20 ms.
//! With echo cancellation on (and the mic in use) the devices are one macOS Voice
//! Processing IO unit instead (`vpio`); noise suppression is RNNoise on the mic frames.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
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
            if !listed(input, &id.to_string()) {
                return None;
            }
            let name = d.description().map(|n| n.name().to_string()).unwrap_or_else(|_| id.to_string());
            Some(DeviceInfo { is_default: Some(&id) == default.as_ref(), id: id.to_string(), name })
        })
        .collect()
}

/// PipeWire also offers its default pseudo-nodes ("System default" is our own first choice
/// already) and every speaker's monitor as an input: neither is a device to pick.
fn listed(input: bool, id: &str) -> bool {
    !(cfg!(target_os = "linux") && (id.ends_with("_default") || (input && id.contains("_output"))))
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

/// Opt-in voice processing; both can change during the call ([`Controls`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Processing {
    pub echo_cancellation: bool,
    pub noise_suppression: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AudioConfig {
    pub source: Source,
    pub sink: Sink,
    pub processing: Processing,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self { source: Source::Silence, sink: Sink::Discard, processing: Processing::default() }
    }
}

/// Which devices a call opens: Voice Processing IO (mic and speaker in one unit, so it can
/// cancel what the speaker plays) only when echo cancellation is on and the mic is used.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Io {
    Cpal,
    Vpio,
}

/// Official Teams' virtual device. Voice Processing IO on it left coreaudiod unresponsive
/// to new clients (2026-11-04), so it always gets the plain devices.
const TEAMS_LOOPBACK: &str = "MSLoopbackDriverDevice";

/// Whether a cpal device id is official Teams' virtual device ("Microsoft Teams Audio").
pub fn is_teams_loopback(id: &str) -> bool {
    id.contains(TEAMS_LOOPBACK)
}

fn io_for(config: &AudioConfig, echo_cancellation: bool) -> Io {
    let Source::Mic(mic) = &config.source else { return Io::Cpal };
    let speaker = match &config.sink {
        Sink::Speaker(id) => id.as_deref(),
        Sink::Discard => None,
    };
    let loopback = [mic.as_deref(), speaker].into_iter().flatten().any(is_teams_loopback);
    if echo_cancellation && cfg!(target_os = "macos") && !loopback { Io::Vpio } else { Io::Cpal }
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
    /// The mic's mean level since the last stats (RMS over all frames, 0..1).
    pub mic_mean: f32,
    /// Whether the devices are a Voice Processing IO unit now.
    pub echo_cancelling: bool,
}

/// What outside code can change or read while the call runs.
pub struct Controls {
    pub muted: AtomicBool,
    /// Speaker volume in percent (0–100), applied to what we play.
    pub volume: AtomicU8,
    /// A short local cue on the speaker when the mute state changes (never sent).
    pub mute_cue: AtomicBool,
    /// The mic's newest 20 ms RMS (`f32` bits), also while muted, for the level meter.
    pub mic_level: AtomicU32,
    /// Reopens the devices (Voice Processing IO or plain) on the next frame.
    pub echo_cancellation: AtomicBool,
    pub noise_suppression: AtomicBool,
    /// Another mic and speaker (cpal ids, `None` = the system default): the devices reopen on
    /// the next frame.
    pub devices: Mutex<Option<(Option<String>, Option<String>)>>,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            muted: AtomicBool::new(false),
            volume: AtomicU8::new(100),
            mute_cue: AtomicBool::new(false),
            mic_level: AtomicU32::new(0),
            echo_cancellation: AtomicBool::new(false),
            noise_suppression: AtomicBool::new(false),
            devices: Mutex::new(None),
        }
    }
}

impl Controls {
    pub fn mic_level(&self) -> f32 {
        f32::from_bits(self.mic_level.load(Ordering::Relaxed))
    }

    pub fn set_processing(&self, p: Processing) {
        self.echo_cancellation.store(p.echo_cancellation, Ordering::Relaxed);
        self.noise_suppression.store(p.noise_suppression, Ordering::Relaxed);
    }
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

/// The gain for a volume slider percent: squared, so the slider feels even to the ear
/// (50 % is about -12 dB).
pub fn volume_gain(percent: u8) -> f32 {
    let v = percent.min(100) as f32 / 100.0;
    v * v
}

/// The mute (falling) or unmute (rising) cue at 48 kHz: two soft 70 ms sine notes with a
/// short fade, about -26 dBFS. Our own synthesized tones.
pub fn mute_cue(muted: bool) -> Vec<f32> {
    const NOTE: usize = opus::RATE as usize * 70 / 1000;
    const FADE: usize = opus::RATE as usize * 8 / 1000;
    let notes = if muted { [660.0f32, 440.0] } else { [440.0, 660.0] };
    notes
        .iter()
        .flat_map(|&hz| {
            (0..NOTE).map(move |i| {
                let env = (i.min(NOTE - 1 - i) as f32 / FADE as f32).min(1.0);
                0.05 * env * (i as f32 * hz * std::f32::consts::TAU / opus::RATE as f32).sin()
            })
        })
        .collect()
}

/// The join (rising) or leave (falling) chime at 48 kHz: three soft bell-like notes (a major
/// triad, each struck 90 ms after the last and ringing out), peaking near the mute cue's
/// level. Our own synthesized tones.
pub fn call_chime(joined: bool) -> Vec<f32> {
    const RATE: f32 = opus::RATE as f32;
    const STEP: usize = opus::RATE as usize * 90 / 1000;
    const RING: usize = opus::RATE as usize * 300 / 1000;
    const ATTACK: f32 = opus::RATE as f32 * 0.005;
    let notes = if joined { [523.25f32, 659.25, 783.99] } else { [783.99, 659.25, 523.25] };
    let mut out = vec![0.0f32; STEP * (notes.len() - 1) + RING];
    for (n, hz) in notes.iter().enumerate() {
        for i in 0..RING {
            let t = i as f32 / RATE;
            // A 5 ms attack, an exponential ring-out, and a linear fade over the last 20 % so it
            // ends at zero (no click).
            let env = (i as f32 / ATTACK).min(1.0) * (-t * 12.0).exp() * ((RING - i) as f32 / (RING as f32 * 0.2)).min(1.0);
            out[n * STEP + i] += 0.04 * env * (t * hz * std::f32::consts::TAU).sin();
        }
    }
    out
}

/// Plays a 48 kHz cue once on a speaker (cpal id, `None` = the system default) at a volume
/// percent, on a thread of its own: it outlives the call (the leave chime). A speaker that will
/// not open is logged and the cue skipped.
pub fn play_cue(cue: Vec<f32>, speaker: Option<String>, volume: u8) {
    std::thread::spawn(move || {
        let (stream, queue, rate, _) = match open_output(speaker.as_deref()) {
            Ok(o) => o,
            Err(e) => return log::warn!("cue: speaker: {e}"),
        };
        let gain = volume_gain(volume);
        let mut out = Vec::with_capacity(cue.len() * 2);
        Resampler::new(opus::RATE, rate).process(&cue, &mut out);
        let len = out.len();
        log::info!("cue: {len} samples at {rate} Hz to {:?}, volume {volume}", speaker.as_deref().unwrap_or("default"));
        queue.lock().unwrap().extend(out.into_iter().map(|s| s * gain));
        // Played out (plus the 40 ms prime and some slack), then the stream closes.
        std::thread::sleep(std::time::Duration::from_millis(len as u64 * 1000 / rate as u64 + 200));
        drop(stream);
    });
}

/// One queue between a device callback and the media thread (mono, device rate).
pub(crate) type Queue = Arc<Mutex<VecDeque<f32>>>;

/// The mic callback's side: queues mono samples, keeping the newest 500 ms when nobody
/// drains (media not connected yet).
pub(crate) fn push_mic(q: &Queue, mono: impl Iterator<Item = f32>, rate: u32) {
    let mut q = q.lock().unwrap();
    q.extend(mono);
    let excess = q.len().saturating_sub(rate as usize / 2);
    q.drain(..excess);
}

/// The speaker callback's side: plays from the queue once it holds 40 ms, and primes
/// again after an underrun.
pub(crate) struct Speaker {
    queue: Queue,
    state: Arc<PlaybackState>,
    prime: usize,
    primed: bool,
}

impl Speaker {
    pub(crate) fn new(rate: u32) -> (Self, Queue, Arc<PlaybackState>) {
        let (queue, state) = (Queue::default(), Arc::new(PlaybackState::default()));
        let speaker = Self { queue: queue.clone(), state: state.clone(), prime: rate as usize * PLAYBACK_PRIME_MS / 1000, primed: false };
        (speaker, queue, state)
    }

    /// Fills interleaved `data` (the same sample on every channel).
    pub(crate) fn fill(&mut self, data: &mut [f32], channels: usize) {
        let mut q = self.queue.lock().unwrap();
        self.primed = self.primed || q.len() >= self.prime;
        for frame in data.chunks_mut(channels) {
            let s = if self.primed { q.pop_front() } else { None };
            if self.primed && s.is_none() {
                self.primed = false;
                self.state.underruns.fetch_add(1, Ordering::Relaxed);
            }
            frame.fill(s.unwrap_or(0.0));
        }
    }
}

/// The open devices; dropping them closes the devices.
struct Devices {
    /// Mic: device-rate mono from the callback, resampled to 48 kHz.
    capture: Option<(Queue, Resampler)>,
    /// The speaker queue at the device rate.
    playback: Option<(Queue, Resampler, Arc<PlaybackState>)>,
    /// The echo cancellation setting they were opened for (even if Voice Processing IO
    /// failed and plain devices were opened instead).
    echo_cancellation: bool,
    vpio: bool,
    _streams: Vec<cpal::Stream>,
    #[cfg(target_os = "macos")]
    _vpio: Option<crate::vpio::Unit>,
}

impl Devices {
    fn closed() -> Self {
        Self {
            capture: None,
            playback: None,
            echo_cancellation: false,
            vpio: false,
            _streams: Vec::new(),
            #[cfg(target_os = "macos")]
            _vpio: None,
        }
    }

    /// A device that fails to open is reported in the error list and left out.
    fn open(config: &AudioConfig, echo_cancellation: bool, errors: &mut Vec<String>) -> Self {
        #[cfg(target_os = "macos")]
        if io_for(config, echo_cancellation) == Io::Vpio {
            let (Source::Mic(mic), speaker) = (&config.source, &config.sink) else { unreachable!() };
            let speaker = match speaker {
                Sink::Speaker(id) => Some(id.as_deref()),
                Sink::Discard => None,
            };
            match crate::vpio::Unit::open(mic.as_deref(), speaker) {
                Ok((unit, mic, speaker)) => {
                    return Self {
                        capture: Some((mic, Resampler::new(unit.rate, opus::RATE))),
                        playback: speaker.map(|(q, st)| (q, Resampler::new(opus::RATE, unit.rate), st)),
                        echo_cancellation,
                        vpio: true,
                        _vpio: Some(unit),
                        ..Self::closed()
                    };
                }
                Err(e) => errors.push(format!("echo cancellation: {e}")),
            }
        }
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
        Self { capture, playback, echo_cancellation, _streams: streams, ..Self::closed() }
    }
}

/// RNNoise (`nnnoiseless`) on 48 kHz mono, in its 10 ms frames.
struct Denoiser {
    state: Box<nnnoiseless::DenoiseState<'static>>,
    buf: [f32; nnnoiseless::FRAME_SIZE],
}

impl Denoiser {
    fn new() -> Self {
        Self { state: nnnoiseless::DenoiseState::new(), buf: [0.0; nnnoiseless::FRAME_SIZE] }
    }

    /// In place; `frame` is a multiple of 10 ms. RNNoise works on the 16-bit scale.
    fn process(&mut self, frame: &mut [f32]) {
        for chunk in frame.chunks_exact_mut(nnnoiseless::FRAME_SIZE) {
            chunk.iter_mut().for_each(|s| *s *= 32768.0);
            self.state.process_frame(&mut self.buf, chunk);
            for (s, d) in chunk.iter_mut().zip(self.buf) {
                *s = d / 32768.0;
            }
        }
    }
}

/// Echo cancellation without Voice Processing IO (Linux): WebRTC's AEC3 in pure Rust
/// (`sonora`), with what we hand the speaker (48 kHz mono, after the volume) as the reference.
#[cfg(not(target_os = "macos"))]
struct EchoCanceller(sonora::AudioProcessing);

#[cfg(not(target_os = "macos"))]
impl EchoCanceller {
    /// AEC3's 10 ms frame at 48 kHz.
    const CHUNK: usize = 480;

    fn new() -> Self {
        let config = sonora::Config { echo_canceller: Some(Default::default()), ..Default::default() };
        let mono = sonora::StreamConfig::new(opus::RATE, 1);
        Self(sonora::AudioProcessing::builder().config(config).capture_config(mono).render_config(mono).build())
    }

    /// What goes to the speaker now.
    fn render(&mut self, frame: &[f32]) {
        let mut out = [0.0; Self::CHUNK];
        for chunk in frame.chunks_exact(Self::CHUNK) {
            let _ = self.0.process_render_f32(&[chunk], &mut [&mut out]);
        }
    }

    /// The mic frame, in place; `delay_ms` is how long the speaker's audio takes to come back
    /// (playback queue and mic backlog; AEC3 refines it).
    fn capture(&mut self, frame: &mut [f32], delay_ms: i32) {
        let _ = self.0.set_stream_delay_ms(delay_ms);
        for chunk in frame.chunks_exact_mut(Self::CHUNK) {
            let src: [f32; Self::CHUNK] = chunk.try_into().unwrap();
            let _ = self.0.process_capture_f32(&[&src], &mut [chunk]);
        }
    }
}

/// The open devices and the codec state; lives on the media thread.
pub struct Pipeline {
    config: AudioConfig,
    source: Source,
    controls: Arc<Controls>,
    enc: opus::Encoder,
    dec: opus::Decoder,
    jitter: JitterBuffer,
    devices: Devices,
    /// 48 kHz mic samples waiting to be encoded.
    mic: Vec<f32>,
    /// Decoded 48 kHz not yet played.
    decoded: Vec<f32>,
    denoiser: Option<Denoiser>,
    #[cfg(not(target_os = "macos"))]
    aec: Option<EchoCanceller>,
    tone_phase: f32,
    talk_hold: u32,
    /// The mute state of the last frame (`None` before the first), and the cue left to play.
    was_muted: Option<bool>,
    cue: VecDeque<f32>,
    /// The mic's sum of squares and frame count since the last stats (for `mic_mean`).
    mic_energy: (f64, u32),
    pub stats: AudioStats,
}

#[derive(Default)]
pub(crate) struct PlaybackState {
    underruns: std::sync::atomic::AtomicU64,
}

/// The devices opening on their own thread. It takes 0.5–3.5 s on macOS (longest with Voice
/// Processing IO), so a call starts it at Join, beside the signalling, and ICE and DTLS never
/// wait for it.
pub struct Opening(std::thread::JoinHandle<Result<(Pipeline, Vec<String>), String>>);

impl Opening {
    pub fn start(config: AudioConfig, controls: Arc<Controls>) -> Self {
        Self(std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let r = Pipeline::new(&config, controls);
            log::info!(target: "join", "audio: devices open in {} ms", started.elapsed().as_millis());
            r
        }))
    }

    pub fn is_ready(&self) -> bool {
        self.0.is_finished()
    }

    /// Waits for the devices (at once when [`Self::is_ready`]).
    pub fn finish(self) -> Result<(Pipeline, Vec<String>), String> {
        self.0.join().unwrap_or_else(|_| Err("audio devices: opening them crashed".into()))
    }
}

impl Pipeline {
    /// Opens the devices. A device that fails to open is reported in the error list and
    /// left out (the call goes on: silence instead of the mic, nothing on the speaker).
    /// The config's processing becomes the starting value of `controls`.
    pub fn new(config: &AudioConfig, controls: Arc<Controls>) -> Result<(Self, Vec<String>), String> {
        let mut errors = Vec::new();
        controls.set_processing(config.processing);
        let devices = Devices::open(config, config.processing.echo_cancellation, &mut errors);
        let source = if matches!(config.source, Source::Mic(_)) && devices.capture.is_none() { Source::Silence } else { config.source.clone() };
        let pipeline = Self {
            config: config.clone(),
            source,
            controls,
            enc: opus::Encoder::new()?,
            dec: opus::Decoder::new()?,
            jitter: JitterBuffer::new(JITTER_DEPTH, JITTER_MAX),
            stats: AudioStats { echo_cancelling: devices.vpio, ..Default::default() },
            devices,
            mic: Vec::new(),
            decoded: Vec::new(),
            denoiser: None,
            #[cfg(not(target_os = "macos"))]
            aec: None,
            tone_phase: 0.0,
            talk_hold: 0,
            was_muted: None,
            cue: VecDeque::new(),
            mic_energy: (0.0, 0),
        };
        Ok((pipeline, errors))
    }

    /// Reopens the devices when echo cancellation was switched to a setting that needs
    /// other ones (a short gap in the audio).
    fn apply_echo_cancellation(&mut self) {
        let wanted = self.controls.echo_cancellation.load(Ordering::Relaxed);
        if io_for(&self.config, wanted) == io_for(&self.config, self.devices.echo_cancellation) {
            return;
        }
        // The old devices close first: a Voice Processing IO unit and a plain one on the same
        // mic would fight over it.
        self.devices = Devices::closed();
        let mut errors = Vec::new();
        self.devices = Devices::open(&self.config, wanted, &mut errors);
        errors.iter().for_each(|e| log::warn!("audio: {e}"));
        self.stats.echo_cancelling = self.devices.vpio;
        self.mic.clear();
        log::info!("audio: echo cancellation {wanted}, voice processing {}", self.devices.vpio);
    }

    /// Reopens the devices for a mic or speaker picked during the call. A test tone or a
    /// discarding sink (automated runs) stays as it is.
    fn apply_devices(&mut self) {
        let Some((mic, speaker)) = self.controls.devices.lock().unwrap().take() else { return };
        if let Source::Mic(_) = self.config.source {
            self.config.source = Source::Mic(mic);
        }
        if let Sink::Speaker(_) = self.config.sink {
            self.config.sink = Sink::Speaker(speaker);
        }
        let echo_cancellation = self.devices.echo_cancellation;
        self.devices = Devices::closed();
        let mut errors = Vec::new();
        self.devices = Devices::open(&self.config, echo_cancellation, &mut errors);
        errors.iter().for_each(|e| log::warn!("audio: {e}"));
        self.stats.echo_cancelling = self.devices.vpio;
        self.mic.clear();
        log::info!("audio: devices {:?} → {:?}", self.config.source, self.config.sink);
    }

    /// A received Opus packet (extended sequence number).
    pub fn receive(&mut self, seq: u64, payload: &[u8]) {
        self.jitter.push(seq, payload.to_vec());
    }

    /// Our next 20 ms packet (none while muted: nothing is encoded or sent), and whether we
    /// are talking (unmuted and above the threshold, held for 300 ms).
    pub fn next_packet(&mut self) -> (Option<Vec<u8>>, bool) {
        let muted = self.controls.muted.load(Ordering::Relaxed);
        let mut frame = vec![0.0f32; FRAME_SAMPLES];
        match &self.source {
            Source::Mic(_) => {
                self.apply_devices();
                self.apply_echo_cancellation();
                if let Some((queue, rs)) = &mut self.devices.capture {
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
                #[cfg(not(target_os = "macos"))]
                self.software_echo_cancellation(&mut frame);
                if muted {
                    // The mic is still drained (no stale audio on unmute), not denoised.
                } else if self.controls.noise_suppression.load(Ordering::Relaxed) {
                    self.denoiser.get_or_insert_with(Denoiser::new).process(&mut frame);
                } else {
                    self.denoiser = None;
                }
            }
            Source::Tone => {
                for s in &mut frame {
                    *s = 0.1 * self.tone_phase.sin();
                    self.tone_phase = (self.tone_phase + 440.0 * std::f32::consts::TAU / opus::RATE as f32) % std::f32::consts::TAU;
                }
            }
            Source::Silence => {}
        }
        if self.was_muted.is_some_and(|m| m != muted) && self.controls.mute_cue.load(Ordering::Relaxed) {
            self.cue = mute_cue(muted).into();
            log::info!("audio: {} cue, {} samples to the speaker ({})", if muted { "mute" } else { "unmute" }, self.cue.len(), if self.devices.playback.is_some() { "open" } else { "none" });
        }
        self.was_muted = Some(muted);
        self.controls.mic_level.store(rms(&frame).to_bits(), Ordering::Relaxed);
        if muted {
            frame.fill(0.0);
        }
        let level = rms(&frame);
        self.stats.mic_peak = self.stats.mic_peak.max(level);
        self.mic_energy = (self.mic_energy.0 + (level * level) as f64, self.mic_energy.1 + 1);
        self.talk_hold = if level > TALK_LEVEL { TALK_HOLD_FRAMES } else { self.talk_hold.saturating_sub(1) };
        if muted {
            return (None, false);
        }
        let packet = self.enc.encode(&frame).unwrap_or_else(|e| {
            log::warn!("{e}");
            crate::OPUS_SILENCE.to_vec()
        });
        (Some(packet), self.talk_hold > 0)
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
        let mut frame: Vec<f32> = self.decoded.drain(..FRAME_SAMPLES).collect();
        self.stats.rx_peak = self.stats.rx_peak.max(rms(&frame));
        // The cue goes to the speaker only: it is mixed here, after the encoder's side.
        for (s, c) in frame.iter_mut().zip(self.cue.drain(..self.cue.len().min(FRAME_SAMPLES))) {
            *s += c;
        }
        let gain = volume_gain(self.controls.volume.load(Ordering::Relaxed));
        frame.iter_mut().for_each(|s| *s *= gain);
        #[cfg(not(target_os = "macos"))]
        if let Some(aec) = &mut self.aec {
            aec.render(&frame);
        }
        (self.stats.late, self.stats.overflow) = (self.jitter.stats.late, self.jitter.stats.overflow);
        if let Some((queue, rs, state)) = &mut self.devices.playback {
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

    /// AEC3 on the mic frame while echo cancellation is on and the mic is open; it starts
    /// fresh each time it is turned on.
    #[cfg(not(target_os = "macos"))]
    fn software_echo_cancellation(&mut self, frame: &mut [f32]) {
        let on = self.controls.echo_cancellation.load(Ordering::Relaxed) && self.devices.capture.is_some();
        if on != self.aec.is_some() {
            self.aec = on.then(EchoCanceller::new);
            self.stats.echo_cancelling = on;
            log::info!("audio: echo cancellation {on} (AEC3)");
        }
        let Some(aec) = &mut self.aec else { return };
        let queued = self.devices.playback.as_ref().map_or(0, |(q, rs, _)| (q.lock().unwrap().len() as f64 * rs.step * 1000.0 / opus::RATE as f64) as i32);
        aec.capture(frame, queued + (self.mic.len() * 1000 / opus::RATE as usize) as i32 + 20);
    }

    /// The stats since the last call (peaks reset; counters are totals).
    pub fn take_stats(&mut self) -> AudioStats {
        let mut s = self.stats;
        s.mic_mean = (self.mic_energy.0 / self.mic_energy.1.max(1) as f64).sqrt() as f32;
        (self.stats.mic_peak, self.stats.rx_peak, self.mic_energy) = (0.0, 0.0, (0.0, 0));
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

/// The pre-join screen's mic level: the mic alone on plain cpal, no processing, nothing sent.
/// Never opens official Teams' virtual device. Dropping it closes the mic.
pub struct LevelMeter {
    queue: Queue,
    _stream: cpal::Stream,
}

impl LevelMeter {
    /// The mic by cpal id; `None` (or an id that is gone) is the system default.
    pub fn open(id: Option<&str>) -> Result<Self, String> {
        let device = find(true, id)?;
        if device.id().is_ok_and(|d| is_teams_loopback(&d.to_string())) {
            return Err("Microsoft Teams Audio is never opened here".into());
        }
        let (stream, queue, _) = open_input_device(device)?;
        Ok(Self { queue, _stream: stream })
    }

    /// The RMS of what the mic gave since the last call (0 when nothing came).
    pub fn level(&self) -> f32 {
        let samples: Vec<f32> = self.queue.lock().unwrap().drain(..).collect();
        rms(&samples)
    }
}

/// PulseAudio's default buffer is about 2 s (seconds of delay before the speaker plays, and
/// before the mic delivers): ask for 10 ms periods there. CoreAudio's default is already small.
fn low_latency(config: cpal::StreamConfig) -> cpal::StreamConfig {
    #[cfg(target_os = "linux")]
    return cpal::StreamConfig { buffer_size: cpal::BufferSize::Fixed(config.sample_rate / 100), ..config };
    #[cfg(not(target_os = "linux"))]
    config
}

fn open_input(id: Option<&str>) -> Result<(cpal::Stream, Queue, u32), String> {
    open_input_device(find(true, id)?)
}

fn open_input_device(device: cpal::Device) -> Result<(cpal::Stream, Queue, u32), String> {
    let config = low_latency(device.default_input_config().map_err(|e| e.to_string())?.into());
    let (rate, channels) = (config.sample_rate, config.channels as usize);
    let queue: Queue = Arc::default();
    let q = queue.clone();
    let stream = device
        .build_input_stream(
            config,
            move |data: &[f32], _: &_| push_mic(&q, data.chunks(channels).map(|c| c.iter().sum::<f32>() / channels as f32), rate),
            |e| log::warn!("microphone: {e}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, queue, rate))
}

fn open_output(id: Option<&str>) -> Result<(cpal::Stream, Queue, u32, Arc<PlaybackState>), String> {
    let device = find(false, id)?;
    let config = low_latency(device.default_output_config().map_err(|e| e.to_string())?.into());
    let (rate, channels) = (config.sample_rate, config.channels as usize);
    log::debug!("speaker: {config:?}");
    let (mut speaker, queue, state) = Speaker::new(rate);
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [f32], _: &_| speaker.fill(data, channels),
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

    /// The devices open on their own thread and hand over the pipeline with the shared controls.
    #[test]
    fn devices_open_in_the_background() {
        let controls = Arc::new(Controls::default());
        let config = AudioConfig { source: Source::Silence, sink: Sink::Discard, processing: Processing { echo_cancellation: false, noise_suppression: true } };
        let opening = Opening::start(config, controls.clone());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !opening.is_ready() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let (_pipeline, errors) = opening.finish().unwrap();
        assert!(errors.is_empty());
        assert!(controls.noise_suppression.load(Ordering::Relaxed), "the config's processing reached the shared controls");
    }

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
    fn voice_processing_only_for_the_mic_with_echo_cancellation() {
        let vpio = if cfg!(target_os = "macos") { Io::Vpio } else { Io::Cpal };
        let config = |source, sink| AudioConfig { source, sink, ..Default::default() };
        let mic = |id: Option<&str>| Source::Mic(id.map(str::to_string));
        let speaker = |id: Option<&str>| Sink::Speaker(id.map(str::to_string));
        assert_eq!(io_for(&config(mic(None), speaker(None)), true), vpio);
        assert_eq!(io_for(&config(mic(Some("coreaudio:BuiltInMicrophoneDevice")), Sink::Discard), true), vpio);
        assert_eq!(io_for(&config(mic(None), speaker(None)), false), Io::Cpal);
        // Nothing to cancel from a test tone or silence: the plain devices.
        assert_eq!(io_for(&config(Source::Tone, speaker(None)), true), Io::Cpal);
        assert_eq!(io_for(&config(Source::Silence, speaker(None)), true), Io::Cpal);
        // Never on official Teams' virtual device, mic or speaker.
        let loopback = Some("coreaudio:MSLoopbackDriverDevice_UID");
        assert_eq!(io_for(&config(mic(loopback), speaker(None)), true), Io::Cpal);
        assert_eq!(io_for(&config(mic(None), speaker(loopback)), true), Io::Cpal);
        // The pre-join level meter refuses it too.
        assert!(is_teams_loopback(loopback.unwrap()));
        assert!(!is_teams_loopback("coreaudio:BuiltInMicrophoneDevice"));
    }

    #[test]
    fn processing_starts_from_the_config_and_switches_live() {
        let controls = Arc::new(Controls::default());
        let processing = Processing { echo_cancellation: true, noise_suppression: true };
        let config = AudioConfig { source: Source::Tone, sink: Sink::Discard, processing };
        let (mut p, errors) = Pipeline::new(&config, controls.clone()).unwrap();
        assert!(errors.is_empty());
        assert!(controls.echo_cancellation.load(Ordering::Relaxed) && controls.noise_suppression.load(Ordering::Relaxed));
        // A tone never goes through Voice Processing IO, whatever the switch says.
        assert!(!p.take_stats().echo_cancelling);
        controls.set_processing(Processing::default());
        p.next_packet();
        assert!(!p.take_stats().echo_cancelling);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn echo_canceller_removes_the_speakers_echo() {
        // The mic hears the speaker 60 ms later at half the level; after AEC3 converged
        // (4 s) the last second should be well below the echo.
        let mut aec = EchoCanceller::new();
        let mut seed = 1u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1 << 24) as f32 - 0.5
        };
        let far: Vec<f32> = (0..48_000 * 5).map(|_| 0.3 * noise()).collect();
        let (mut echo, mut out) = (0.0f64, 0.0f64);
        for (i, frame) in far.chunks_exact(FRAME_SAMPLES).enumerate() {
            aec.render(frame);
            let start = (i * FRAME_SAMPLES).saturating_sub(2880);
            let mut mic: Vec<f32> = (0..FRAME_SAMPLES).map(|n| if i * FRAME_SAMPLES + n >= 2880 { 0.5 * far[start + n] } else { 0.0 }).collect();
            let before: f64 = mic.iter().map(|s| (*s as f64).powi(2)).sum();
            aec.capture(&mut mic, 60);
            if i >= 200 {
                echo += before;
                out += mic.iter().map(|s| (*s as f64).powi(2)).sum::<f64>();
            }
        }
        let db = 10.0 * (out / echo).log10();
        assert!(db < -15.0, "echo only {db:.1} dB down");
    }

    #[test]
    fn pipewire_pseudo_devices_and_monitors_are_not_listed() {
        let linux = cfg!(target_os = "linux");
        assert!(listed(true, "alsa_input.pci-0000_00_1f.3.analog-stereo"));
        assert!(listed(false, "alsa_output.pci-0000_00_1f.3.analog-stereo"));
        assert_eq!(listed(true, "alsa_output.pci-0000_00_1f.3.analog-stereo"), !linux, "a speaker's monitor");
        assert_eq!(listed(false, "output_default"), !linux);
    }

    #[test]
    fn denoiser_attenuates_fan_like_noise() {
        // Brown (low-passed white) noise, like a fan, at about -35 dBFS.
        let (mut rng, mut acc) = (0x2545_f491u32, 0.0f32);
        let mut noise: Vec<f32> = (0..96_000)
            .map(|_| {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                acc = acc * 0.98 + 0.2 * (rng as f32 / u32::MAX as f32 * 2.0 - 1.0);
                0.03 * acc
            })
            .collect();
        let before = rms(&noise[48_000..]);
        let mut d = Denoiser::new();
        for frame in noise.chunks_exact_mut(FRAME_SAMPLES) {
            d.process(frame);
        }
        // After a second to adapt, at least 20 dB quieter.
        let after = rms(&noise[48_000..]);
        assert!(after < before / 10.0, "{before} -> {after}");
    }

    #[test]
    fn tone_is_encoded_and_mute_sends_nothing() {
        let controls = Arc::new(Controls::default());
        let config = AudioConfig { source: Source::Tone, sink: Sink::Discard, ..Default::default() };
        let (mut p, errors) = Pipeline::new(&config, controls.clone()).unwrap();
        assert!(errors.is_empty());
        let (packet, talking) = p.next_packet();
        assert!(talking && packet.unwrap().len() > 3);
        controls.muted.store(true, Ordering::Relaxed);
        assert_eq!(p.next_packet(), (None, false));
        controls.muted.store(false, Ordering::Relaxed);
        assert!(p.next_packet().0.is_some());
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

    #[test]
    fn volume_gain_is_squared_and_clamped() {
        assert_eq!((volume_gain(0), volume_gain(50), volume_gain(100), volume_gain(200)), (0.0, 0.25, 1.0, 1.0));
    }

    #[test]
    fn mute_cue_falls_and_unmute_cue_rises() {
        // Zero crossings per half: more crossings = higher note.
        let crossings = |s: &[f32]| s.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        for muted in [true, false] {
            let cue = mute_cue(muted);
            assert_eq!(cue.len(), 2 * 3360);
            assert!(cue.iter().all(|s| s.abs() <= 0.05) && cue[0] == 0.0 && cue.last().unwrap().abs() < 0.001);
            let (a, b) = cue.split_at(cue.len() / 2);
            assert_eq!(crossings(a) > crossings(b), muted);
        }
    }

    #[test]
    fn call_chime_rises_on_join_falls_on_leave() {
        for joined in [true, false] {
            let chime = call_chime(joined);
            // About half a second, quiet (near the mute cue's 0.05 peak), silent at both ends.
            assert!((0.45..0.5).contains(&(chime.len() as f32 / opus::RATE as f32)), "{}", chime.len());
            let peak = chime.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!((0.03..=0.06).contains(&peak), "peak {peak}");
            assert_eq!(chime[0], 0.0);
            assert!(chime.last().unwrap().abs() < 1e-4);
            // The pitch of the first and the last 60 ms by zero crossings: rising or falling.
            let hz = |part: &[f32]| part.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count() as f32 / 2.0 / (part.len() as f32 / opus::RATE as f32);
            let n = opus::RATE as usize * 60 / 1000;
            let (first, last) = (hz(&chime[..n]), hz(&chime[chime.len() - n..]));
            assert!((first - if joined { 523.0 } else { 784.0 }).abs() < 40.0, "{first}");
            assert_eq!(last > first, joined, "{first} → {last}");
        }
    }

    #[test]
    fn mute_cue_plays_on_a_change_only_and_is_never_encoded() {
        let controls = Arc::new(Controls::default());
        controls.mute_cue.store(true, Ordering::Relaxed);
        controls.muted.store(true, Ordering::Relaxed);
        let (mut p, _) = Pipeline::new(&AudioConfig::default(), controls.clone()).unwrap();
        // Joining muted is no change.
        p.next_packet();
        assert!(p.cue.is_empty());
        controls.muted.store(false, Ordering::Relaxed);
        assert!(p.next_packet().0.is_some());
        assert_eq!(p.cue.len(), mute_cue(false).len());
        // What we send stays silent while the cue is pending, and playout drains it.
        p.next_packet();
        assert_eq!((controls.mic_level(), p.take_stats().mic_peak), (0.0, 0.0));
        p.playout();
        assert_eq!(p.cue.len(), mute_cue(false).len() - FRAME_SAMPLES);
        controls.mute_cue.store(false, Ordering::Relaxed);
        controls.muted.store(true, Ordering::Relaxed);
        p.next_packet();
        assert_eq!(p.cue.len(), mute_cue(false).len() - FRAME_SAMPLES);
    }

    #[test]
    fn mic_level_shows_while_muted() {
        let controls = Arc::new(Controls::default());
        controls.muted.store(true, Ordering::Relaxed);
        let config = AudioConfig { source: Source::Tone, ..Default::default() };
        let (mut p, _) = Pipeline::new(&config, controls.clone()).unwrap();
        assert_eq!(p.next_packet(), (None, false));
        assert!((controls.mic_level() - 0.1 / 2f32.sqrt()).abs() < 0.01);
    }
}

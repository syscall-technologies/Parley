//! Our camera on Linux: V4L2 captures one camera in its best format up to 1080p30
//! ([`camera::pick_format`]; MJPEG when raw YUYV can't do the frame rate, as on most laptop
//! webcams above 360p), as NV12; the effects run on it ([`crate::effects`]), a mirrored BGRA
//! copy goes to the self view when the UI took the last one, and OpenH264
//! ([`crate::encode_sw`]) encodes it at the size the MP asked for. Same API as the macOS
//! `webcam`; dropping the [`Capture`] stops the device (its light goes out).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use v4l::buffer::Type;
use v4l::io::traits::CaptureStream;
use v4l::prelude::*;
use v4l::video::Capture as _;
use v4l::{FourCC, Fraction};

use crate::camera::{self, Controls, PreviewSlot};
use crate::decode::Frame;
use crate::effects;
use crate::encode_sw::{Encoder, Nv12};
use crate::share::{self, Encoded};

/// `PARLEY_DEBUG_CAMERA=synthetic` swaps every camera for the moving test pattern.
pub const SYNTHETIC_ENV: &str = "PARLEY_DEBUG_CAMERA";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// The device node (`/dev/video0`), what Settings saves.
    // shortcut: node paths can change when cameras are plugged in another order; key by bus info if that bites.
    pub id: String,
    pub name: String,
}

/// What a camera-on captures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A camera by node, or the first one (`None`, or a saved one that is gone).
    Device(Option<String>),
    Synthetic,
}

impl Source {
    pub fn pick(saved: Option<&str>) -> Self {
        if std::env::var(SYNTHETIC_ENV).is_ok_and(|v| v == "synthetic") { Source::Synthetic } else { Source::Device(saved.map(str::to_string)) }
    }
}

const YUYV: [u8; 4] = *b"YUYV";
/// The self view's width at most (it is a small tile; macOS shows its zero-copy full frame).
const PREVIEW_MAX_WIDTH: usize = 640;
const MJPG: [u8; 4] = *b"MJPG";

/// Video capture nodes with a format we read (a webcam also has a metadata node).
pub fn devices() -> Vec<Device> {
    let mut list: Vec<Device> = v4l::context::enum_devices()
        .into_iter()
        .filter_map(|node| {
            let dev = v4l::Device::with_path(node.path()).ok()?;
            let caps = dev.query_caps().ok()?;
            if !caps.capabilities.contains(v4l::capability::Flags::VIDEO_CAPTURE) {
                return None;
            }
            let formats = dev.enum_formats().ok()?;
            formats.iter().any(|f| [YUYV, MJPG].contains(&f.fourcc.repr)).then(|| Device { id: node.path().to_string_lossy().into_owned(), name: caps.card })
        })
        .collect();
    list.sort_by(|a, b| a.id.cmp(&b.id));
    list
}

/// Every (fourcc, width, height, fastest fps) the device offers in our two formats.
fn modes(dev: &v4l::Device) -> Vec<([u8; 4], u32, u32, f64)> {
    let mut out = Vec::new();
    for f in dev.enum_formats().unwrap_or_default() {
        if ![YUYV, MJPG].contains(&f.fourcc.repr) {
            continue;
        }
        for size in dev.enum_framesizes(f.fourcc).unwrap_or_default() {
            for d in size.size.to_discrete() {
                let fps = dev
                    .enum_frameintervals(f.fourcc, d.width, d.height)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|i| match &i.interval {
                        v4l::frameinterval::FrameIntervalEnum::Discrete(fr) => (fr.numerator > 0).then(|| fr.denominator as f64 / fr.numerator as f64),
                        v4l::frameinterval::FrameIntervalEnum::Stepwise(s) => (s.min.numerator > 0).then(|| s.min.denominator as f64 / s.min.numerator as f64),
                    })
                    .fold(0.0, f64::max);
                out.push((f.fourcc.repr, d.width, d.height, fps));
            }
        }
    }
    out
}

/// The mode to capture with: [`camera::pick_format`] over all of them, raw YUYV preferred to
/// MJPEG at the same size and rate (no decode).
fn best_mode(modes: &[([u8; 4], u32, u32, f64)]) -> Option<([u8; 4], u32, u32, f64)> {
    let mut sorted = modes.to_vec();
    sorted.sort_by_key(|m| m.0 != YUYV);
    let i = camera::pick_format(&sorted.iter().map(|m| (m.1, m.2, m.3)).collect::<Vec<_>>())?;
    Some(sorted[i])
}

/// Counters of one camera-on, for the stats line.
#[derive(Debug, Default)]
pub struct CaptureStats {
    pub complete: AtomicU64,
    pub encoded: AtomicU64,
    pub keyframes: AtomicU64,
    pub bytes: AtomicU64,
    pub encode_errors: AtomicU64,
    /// Frames the encoder's rate control skipped.
    pub dropped: AtomicU64,
}

/// The capture thread's side: effects, the preview, and which frames go to the encoder.
struct Pipeline {
    controls: Arc<Controls>,
    stats: Arc<CaptureStats>,
    preview: PreviewSlot,
    preview_source: u64,
    effects: effects::Processor,
    processed: Nv12,
    /// The encoder thread: one frame in flight at most (a 720p encode is ~25 ms of a laptop
    /// core, about the capture's own decode and effects, so each gets a core).
    jobs: std::sync::mpsc::SyncSender<Job>,
    last_encode: Option<Instant>,
}

/// One frame for the encoder thread, with the size and rates to encode it at.
struct Job {
    frame: Nv12,
    at: Instant,
    size: (u32, u32),
    bitrate: u32,
    fps: u32,
    max_fs: u32,
    keyframe: bool,
}

impl Pipeline {
    fn on_frame(&mut self, frame: &Nv12, at: Instant) {
        self.stats.complete.fetch_add(1, Ordering::Relaxed);
        let fx = effects::current();
        let frame = if fx.any() {
            if (self.processed.width, self.processed.height) != (frame.width, frame.height) {
                self.processed = Nv12::new(frame.width, frame.height, frame.full_range);
            }
            self.processed.full_range = frame.full_range;
            self.effects.process(&fx, &frame.planes(), &mut self.processed.planes_mut());
            &self.processed
        } else {
            frame
        };
        // The UI takes each preview; until it has, converting a newer one is wasted.
        if self.preview.lock().unwrap().is_none() {
            // The self view is a small tile: a 640-wide copy is a quarter of the work and the upload.
            let (bgra, w, h) = frame.to_bgra(fx.mirror, PREVIEW_MAX_WIDTH);
            let p = Frame { width: w as u32, height: h as u32, bgra: Arc::new(bgra), source: self.preview_source };
            *self.preview.lock().unwrap() = Some(p);
        }
        let max_fs = self.controls.max_fs.load(Ordering::Relaxed);
        let rate = &self.controls.rate;
        let fps = rate.fps.load(Ordering::Relaxed).clamp(share::MIN_FPS, camera::MAX_FPS);
        if max_fs == 0 || !camera::frame_due(self.last_encode.map(|t| at - t), fps, rate.keyframe.load(Ordering::Relaxed)) {
            return;
        }
        let job = Job {
            frame: frame.clone(),
            at,
            size: camera::size_for(max_fs, frame.width as u32, frame.height as u32),
            bitrate: rate.bitrate.load(Ordering::Relaxed),
            fps,
            max_fs,
            keyframe: rate.keyframe.swap(false, Ordering::Relaxed),
        };
        let keyframe = job.keyframe;
        match self.jobs.try_send(job) {
            Ok(()) => self.last_encode = Some(at),
            // The encoder is still on the last frame: this one is skipped (a keyframe is kept asked for).
            Err(_) => {
                self.stats.dropped.fetch_add(1, Ordering::Relaxed);
                if keyframe {
                    rate.keyframe.store(true, Ordering::Relaxed);
                }
            }
        }
    }
}

/// The encoder thread: OpenH264 at the size and rates each frame comes with.
fn run_encoder(jobs: std::sync::mpsc::Receiver<Job>, controls: Arc<Controls>, out: share::FrameTx, stats: Arc<CaptureStats>) {
    let (mut encoder, mut logged): (Option<Encoder>, (u32, u32)) = (None, (0, 0));
    while let Ok(Job { frame, at, size, bitrate, fps, max_fs, keyframe }) = jobs.recv() {
        if encoder.as_ref().is_none_or(|e| e.size != size) {
            // A new encoder starts with a keyframe.
            match Encoder::new(size, bitrate, fps, crate::encode_sw::Content::Camera) {
                Ok(e) => (encoder, logged) = (Some(e), (0, 0)),
                Err(e) => {
                    stats.encode_errors.fetch_add(1, Ordering::Relaxed);
                    log::warn!("camera: {e}");
                    continue;
                }
            }
        }
        let enc = encoder.as_mut().unwrap();
        enc.set_rate(bitrate, fps);
        if (fps, bitrate) != logged && (fps != logged.0 || bitrate.abs_diff(logged.1) * 4 > logged.1) {
            logged = (fps, bitrate);
            log::info!("camera: encoding {}x{} H.264 Constrained Baseline (OpenH264) at {fps} fps, {} kbit/s (max-fs {max_fs})", size.0, size.1, bitrate / 1000);
        }
        match enc.encode(&frame.planes(), keyframe) {
            Ok(Some((data, key))) => {
                stats.encoded.fetch_add(1, Ordering::Relaxed);
                stats.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
                stats.keyframes.fetch_add(key as u64, Ordering::Relaxed);
                out.send(Encoded { data, keyframe: key, at });
            }
            Ok(None) => {
                stats.dropped.fetch_add(1, Ordering::Relaxed);
                // A skipped forced keyframe is asked for again on the next frame.
                if keyframe {
                    controls.rate.keyframe.store(true, Ordering::Relaxed);
                }
            }
            Err(e) => {
                stats.encode_errors.fetch_add(1, Ordering::Relaxed);
                log::debug!("camera: encode: {e}");
            }
        }
    }
}

/// The capture loop of a V4L2 device: YUYV or MJPEG frames to NV12, into the pipeline.
fn run_device(dev: v4l::Device, fourcc: [u8; 4], (w, h): (u32, u32), mut pipeline: Pipeline, quit: Arc<AtomicBool>) {
    let mut stream = match MmapStream::with_buffers(&dev, Type::VideoCapture, 4) {
        Ok(s) => s,
        Err(e) => return log::warn!("camera: stream: {e}"),
    };
    let mut nv12 = Nv12::default();
    let mut ycbcr = Vec::new();
    // Where the capture thread's time goes (debug log every 150 frames): reading, decode, the rest.
    let (mut frames, mut spent) = (0u32, [Duration::ZERO; 3]);
    while !quit.load(Ordering::Relaxed) {
        let waited = Instant::now();
        let data = match stream.next() {
            Ok((data, _)) => data,
            Err(e) => {
                log::warn!("camera: {e}");
                break;
            }
        };
        let at = Instant::now();
        spent[0] += at - waited;
        if fourcc == MJPG {
            let options = zune_jpeg::zune_core::options::DecoderOptions::default().jpeg_set_out_colorspace(zune_jpeg::zune_core::colorspace::ColorSpace::YCbCr);
            let mut jpeg = zune_jpeg::JpegDecoder::new_with_options(std::io::Cursor::new(data), options);
            if jpeg.decode_headers().is_err() {
                continue;
            }
            let Some((jw, jh)) = jpeg.dimensions() else { continue };
            ycbcr.resize(jw * jh * 3, 0);
            if jpeg.decode_into(&mut ycbcr).is_err() {
                continue;
            }
            nv12.from_ycbcr(&ycbcr, jw, jh);
        } else {
            nv12.from_yuyv(data, w as usize, h as usize);
        }
        let decoded = Instant::now();
        spent[1] += decoded - at;
        pipeline.on_frame(&nv12, at);
        spent[2] += decoded.elapsed();
        frames += 1;
        if frames == 150 {
            let ms = |d: Duration| d.as_secs_f64() * 1000.0 / frames as f64;
            log::debug!("camera: per frame {:.1} ms waiting, {:.1} ms to NV12, {:.1} ms effects/preview/encode", ms(spent[0]), ms(spent[1]), ms(spent[2]));
            (frames, spent) = (0, Default::default());
        }
    }
}

/// The synthetic camera: [`camera::synthetic_frame`] at 30 fps.
fn run_synthetic(mut pipeline: Pipeline, quit: Arc<AtomicBool>) {
    let (w, h) = camera::SIZE;
    let mut nv12 = Nv12::new(w as usize, h as usize, false);
    let started = Instant::now();
    for n in 0u64.. {
        if quit.load(Ordering::Relaxed) {
            break;
        }
        let (y, uv) = (&mut nv12.y, &mut nv12.uv);
        camera::synthetic_frame(n, y, w as usize, uv, w as usize, w, h);
        pipeline.on_frame(&nv12, Instant::now());
        let next = started + Duration::from_secs(1) * (n as u32 + 1) / camera::MAX_FPS;
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

/// A running camera: its capture thread, which owns the device and the encoder.
pub struct Capture {
    stats: Arc<CaptureStats>,
    preview: PreviewSlot,
    thread: Option<(JoinHandle<()>, Arc<AtomicBool>)>,
    /// Ends once the capture thread (and its sender) is gone.
    encoder: Option<JoinHandle<()>>,
}

impl Capture {
    pub fn start(source: &Source, controls: Arc<Controls>, out: share::FrameTx, preview: PreviewSlot) -> Result<Capture, String> {
        let stats = Arc::new(CaptureStats::default());
        let (jobs, rx) = std::sync::mpsc::sync_channel(1);
        let encoder = {
            let (controls, stats) = (controls.clone(), stats.clone());
            std::thread::Builder::new().name("camera-encode".into()).spawn(move || run_encoder(rx, controls, out, stats)).map_err(|e| e.to_string())?
        };
        let pipeline = Pipeline {
            controls,
            stats: stats.clone(),
            preview: preview.clone(),
            preview_source: crate::decode::next_source(),
            effects: Default::default(),
            processed: Nv12::default(),
            jobs,
            last_encode: None,
        };
        let quit = Arc::new(AtomicBool::new(false));
        let q = quit.clone();
        let thread = match source {
            Source::Synthetic => {
                log::info!("camera: synthetic {}x{} at {} fps", camera::SIZE.0, camera::SIZE.1, camera::MAX_FPS);
                std::thread::Builder::new().name("camera-synthetic".into()).spawn(move || run_synthetic(pipeline, q))
            }
            Source::Device(id) => {
                let list = devices();
                let device = id.as_deref().and_then(|id| list.iter().find(|d| d.id == id)).or(list.first()).ok_or("no camera found")?;
                let dev = v4l::Device::with_path(&device.id).map_err(|e| format!("{}: {e}", device.name))?;
                let (fourcc, w, h, fps) = best_mode(&modes(&dev)).ok_or_else(|| format!("{}: no YUYV or MJPEG format", device.name))?;
                let mut format = dev.format().map_err(|e| e.to_string())?;
                (format.width, format.height, format.fourcc) = (w, h, FourCC::new(&fourcc));
                let format = dev.set_format(&format).map_err(|e| format!("{}: {e}", device.name))?;
                let _ = dev.set_params(&v4l::video::capture::Parameters::new(Fraction::new(1, camera::MAX_FPS.min(fps.round().max(1.0) as u32))));
                log::info!("camera: capturing {} ({}), {} {}x{} up to {:.0} fps", device.name, device.id, String::from_utf8_lossy(&fourcc), format.width, format.height, fps.min(camera::MAX_FPS as f64));
                let size = (format.width, format.height);
                std::thread::Builder::new().name("camera".into()).spawn(move || run_device(dev, fourcc, size, pipeline, q))
            }
        }
        .map_err(|e| e.to_string())?;
        Ok(Capture { stats, preview, thread: Some((thread, quit)), encoder: Some(encoder) })
    }

    pub fn stats(&self) -> &CaptureStats {
        &self.stats
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some((thread, quit)) = self.thread.take() {
            quit.store(true, Ordering::Relaxed);
            let _ = thread.join();
        }
        if let Some(encoder) = self.encoder.take() {
            let _ = encoder.join();
        }
        *self.preview.lock().unwrap() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mjpeg_is_picked_when_yuyv_cannot_do_30_fps() {
        // The X270's camera: YUYV 640×360@30 but 1280×720@10; MJPEG 1280×720@30.
        let modes = [(YUYV, 640, 360, 30.0), (YUYV, 1280, 720, 10.0), (MJPG, 640, 360, 30.0), (MJPG, 1280, 720, 30.0)];
        assert_eq!(best_mode(&modes), Some((MJPG, 1280, 720, 30.0)));
        // At the same size and rate raw YUYV wins.
        let modes = [(MJPG, 1280, 720, 30.0), (YUYV, 1280, 720, 30.0)];
        assert_eq!(best_mode(&modes), Some((YUYV, 1280, 720, 30.0)));
    }
}

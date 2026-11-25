//! Screen sharing capture and encode on Linux/X11: one RandR monitor or one top-level window,
//! read with MIT-SHM (`XShmGetImage`) at the frame rate the share asks for, converted from
//! BGRX to NV12 (BT.709, studio range, scaled to the user's cap) and encoded by OpenH264
//! ([`crate::encode_sw`]) in Constrained Baseline. As on macOS only changed frames are
//! encoded, plus a 1 s repeat, keyframes on request and a keyframe once changed content
//! settles; the policy is [`crate::share`]. Same API as the macOS `screen`.
//!
//! Wayland sessions are not covered here (they need the xdg-desktop-portal ScreenCast and
//! PipeWire); under XWayland only X11 windows would show.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, ImageFormat, Window};
use x11rb::rust_connection::RustConnection;

use crate::encode_sw::{Content, Encoder, Nv12};
use crate::share::{self, Controls, Encoded};

const MOTION_WINDOW: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Display,
    Window,
}

/// A display or window that can be shared.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub kind: SourceKind,
    /// The RandR monitor's index, or the X11 window id.
    pub id: u32,
    /// The window title, or "Screen N" for a display.
    pub title: String,
    /// The owning application (`WM_CLASS`; empty for a display).
    pub app: String,
    pub pid: i32,
    /// Root coordinates in pixels.
    pub frame: (f64, f64, f64, f64),
}

/// The synthetic source's title (automated runs).
pub const SYNTHETIC: &str = "synthetic";
const SYNTHETIC_SIZE: (u32, u32) = (1640, 1080);

impl Source {
    /// A moving texture made here, no display needed.
    pub fn synthetic() -> Self {
        let (w, h) = SYNTHETIC_SIZE;
        Source { kind: SourceKind::Window, id: 0, title: SYNTHETIC.into(), app: String::new(), pid: 0, frame: (0.0, 0.0, w as f64, h as f64) }
    }

    fn is_synthetic(&self) -> bool {
        self.id == 0 && self.title == SYNTHETIC
    }
}

/// A small BGRA preview of a source.
#[derive(Debug, Clone)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    /// Tightly packed BGRA rows.
    pub bgra: Vec<u8>,
}

/// X11 has no capture permission.
pub fn has_permission() -> bool {
    true
}

pub fn request_permission() -> bool {
    true
}

fn connect() -> Result<(RustConnection, Window), String> {
    let (conn, screen) = x11rb::connect(None).map_err(|e| format!("X11: {e} (screen sharing needs an X11 session for now)"))?;
    let root = conn.setup().roots[screen].root;
    Ok((conn, root))
}

fn atom(conn: &RustConnection, name: &str) -> Option<u32> {
    Some(conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom)
}

fn property(conn: &RustConnection, window: Window, name: &str, kind: impl Into<u32>) -> Option<Vec<u8>> {
    let reply = conn.get_property(false, window, atom(conn, name)?, kind.into(), 0, 1 << 16).ok()?.reply().ok()?;
    (reply.format != 0).then_some(reply.value)
}

fn property_u32s(conn: &RustConnection, window: Window, name: &str, kind: impl Into<u32>) -> Vec<u32> {
    property(conn, window, name, kind).map(|v| v.chunks_exact(4).map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]])).collect()).unwrap_or_default()
}

/// A window's frame in root coordinates (its own pixels, without the decorations).
fn window_frame(conn: &RustConnection, root: Window, window: Window) -> Option<(f64, f64, f64, f64)> {
    let g = conn.get_geometry(window).ok()?.reply().ok()?;
    let t = conn.translate_coordinates(window, root, 0, 0).ok()?.reply().ok()?;
    Some((t.dst_x as f64, t.dst_y as f64, g.width as f64, g.height as f64))
}

pub fn sources() -> Result<Vec<Source>, String> {
    let (conn, root) = connect()?;
    let mut out = Vec::new();
    let monitors = conn.randr_get_monitors(root, true).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
    for (i, m) in monitors.monitors.iter().enumerate() {
        out.push(Source {
            kind: SourceKind::Display,
            id: i as u32,
            title: format!("Screen {}", i + 1),
            app: String::new(),
            pid: 0,
            frame: (m.x as f64, m.y as f64, m.width as f64, m.height as f64),
        });
    }
    let utf8 = atom(&conn, "UTF8_STRING").unwrap_or(AtomEnum::STRING.into());
    // Most recently stacked first, like a window switcher.
    let mut windows = property_u32s(&conn, root, "_NET_CLIENT_LIST_STACKING", AtomEnum::WINDOW);
    windows.reverse();
    let hidden = atom(&conn, "_NET_WM_STATE_HIDDEN");
    // The desktop (GNOME's desktop icons are a window) and panels are not windows to share.
    let not_windows: Vec<u32> = ["_NET_WM_WINDOW_TYPE_DESKTOP", "_NET_WM_WINDOW_TYPE_DOCK"].iter().filter_map(|n| atom(&conn, n)).collect();
    for w in windows {
        let title = property(&conn, w, "_NET_WM_NAME", utf8).or_else(|| property(&conn, w, "WM_NAME", AtomEnum::STRING)).map(|v| String::from_utf8_lossy(&v).into_owned()).unwrap_or_default();
        let Some(frame) = window_frame(&conn, root, w) else { continue };
        let minimized = hidden.is_some_and(|h| property_u32s(&conn, w, "_NET_WM_STATE", AtomEnum::ATOM).contains(&h));
        let kind = property_u32s(&conn, w, "_NET_WM_WINDOW_TYPE", AtomEnum::ATOM);
        if title.is_empty() || minimized || frame.2 < 64.0 || frame.3 < 64.0 || kind.iter().any(|k| not_windows.contains(k)) {
            continue;
        }
        // WM_CLASS is "instance\0Class\0": the class names the app.
        let class = property(&conn, w, "WM_CLASS", AtomEnum::STRING).unwrap_or_default();
        let app = class.split(|b| *b == 0).filter(|s| !s.is_empty()).last().map(|s| String::from_utf8_lossy(s).into_owned()).unwrap_or_default();
        let pid = property_u32s(&conn, w, "_NET_WM_PID", AtomEnum::CARDINAL).first().copied().unwrap_or(0) as i32;
        out.push(Source { kind: SourceKind::Window, id: w, title, app, pid, frame });
    }
    Ok(out)
}

/// Where a source's pixels are read: a drawable and a rectangle in it.
fn region(conn: &RustConnection, root: Window, source: &Source) -> Option<(Window, i16, i16, u16, u16)> {
    match source.kind {
        SourceKind::Display => {
            let monitors = conn.randr_get_monitors(root, true).ok()?.reply().ok()?;
            let m = monitors.monitors.get(source.id as usize)?;
            Some((root, m.x, m.y, m.width, m.height))
        }
        SourceKind::Window => {
            let g = conn.get_geometry(source.id).ok()?.reply().ok()?;
            Some((source.id, 0, 0, g.width, g.height))
        }
    }
}

/// A window's own pixels (Composite's off-screen copy), never the screen where it sits: a
/// window covering the shared one must not show in the share. Freed on drop.
struct WindowPixmap<'a>(&'a RustConnection, u32);

impl<'a> WindowPixmap<'a> {
    fn new(conn: &'a RustConnection, window: Window) -> Option<Self> {
        // Automatic: the server still paints it on screen as before (a compositing window
        // manager has redirected it already, and this changes nothing).
        conn.composite_redirect_window(window, Redirect::AUTOMATIC).ok()?;
        let pixmap = conn.generate_id().ok()?;
        conn.composite_name_window_pixmap(window, pixmap).ok()?.check().ok()?;
        Some(Self(conn, pixmap))
    }
}

impl Drop for WindowPixmap<'_> {
    fn drop(&mut self) {
        let _ = self.0.free_pixmap(self.1);
    }
}

/// What to read for `source`: the root's monitor rectangle, or the window's own pixmap. `None`
/// when that isn't available (gone, unmapped): a window is never read off the screen instead.
fn readable<'a>(conn: &'a RustConnection, root: Window, source: &Source) -> Option<((Window, i16, i16, u16, u16), Option<WindowPixmap<'a>>)> {
    let r = region(conn, root, source)?;
    if source.kind == SourceKind::Display {
        return Some((r, None));
    }
    let pixmap = WindowPixmap::new(conn, r.0)?;
    Some(((pixmap.1, 0, 0, r.3, r.4), Some(pixmap)))
}

/// One image of `region` by plain `GetImage` (BGRX, 32 bits per pixel).
fn get_image(conn: &RustConnection, (d, x, y, w, h): (Window, i16, i16, u16, u16)) -> Option<Vec<u8>> {
    let reply = conn.get_image(ImageFormat::Z_PIXMAP, d, x, y, w, h, !0).ok()?.reply().ok()?;
    (reply.data.len() >= w as usize * h as usize * 4).then_some(reply.data)
}

pub fn thumbnails(sources: &[Source], max: u32) -> Vec<Option<Thumbnail>> {
    let Ok((conn, root)) = connect() else { return vec![None; sources.len()] };
    sources
        .iter()
        .map(|s| {
            let (r, _pixmap) = readable(&conn, root, s)?;
            let bgrx = get_image(&conn, r)?;
            let (sw, sh) = (r.3 as usize, r.4 as usize);
            let (w, h) = share::fit(sw as u32, sh as u32, max, max);
            let (w, h) = (w as usize, h as usize);
            let mut bgra = vec![255u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let (sx, sy) = (x * sw / w, y * sh / h);
                    bgra[(y * w + x) * 4..][..3].copy_from_slice(&bgrx[(sy * sw + sx) * 4..][..3]);
                }
            }
            Some(Thumbnail { width: w as u32, height: h as u32, bgra })
        })
        .collect()
}

/// A shared memory segment the X server writes images into.
struct Shm {
    seg: u32,
    addr: *mut u8,
    len: usize,
}

impl Shm {
    fn new(conn: &RustConnection, len: usize) -> Option<Shm> {
        unsafe {
            let id = libc::shmget(libc::IPC_PRIVATE, len, libc::IPC_CREAT | 0o600);
            if id < 0 {
                return None;
            }
            let addr = libc::shmat(id, std::ptr::null(), 0);
            let seg = conn.generate_id().ok();
            let attached = seg.and_then(|seg| conn.shm_attach(seg, id as u32, false).ok()?.check().ok());
            // Gone once both sides detach; nothing leaks if we crash.
            libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            if addr as isize == -1 || attached.is_none() {
                if addr as isize != -1 {
                    libc::shmdt(addr);
                }
                // The server attached but we couldn't: detach it there too.
                if let (Some(seg), Some(())) = (seg, attached) {
                    let _ = conn.shm_detach(seg);
                }
                return None;
            }
            Some(Shm { seg: seg?, addr: addr.cast(), len })
        }
    }

    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.addr, self.len) }
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        unsafe { libc::shmdt(self.addr.cast()) };
    }
}

/// BGRX rows (`sw`×`sh`) into NV12 `out` (its size), nearest sample when scaling down; BT.709
/// studio range.
fn bgrx_to_nv12(src: &[u8], sw: usize, sh: usize, out: &mut Nv12) {
    let (w, h) = (out.width, out.height);
    let pixel = |x: usize, y: usize| {
        let i = ((y * sh / h) * sw + x * sw / w) * 4;
        (src[i + 2] as i32, src[i + 1] as i32, src[i] as i32)
    };
    for y in 0..h {
        for x in 0..w {
            let (r, g, b) = pixel(x, y);
            out.y[y * w + x] = ((47 * r + 157 * g + 16 * b + 128) >> 8) as u8 + 16;
        }
    }
    for y in 0..h / 2 {
        for x in 0..w / 2 {
            let (mut r, mut g, mut b) = (0, 0, 0);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let p = pixel(2 * x + dx, 2 * y + dy);
                (r, g, b) = (r + p.0, g + p.1, b + p.2);
            }
            let uv = &mut out.uv[y * w + 2 * x..][..2];
            uv[0] = ((-26 * r - 87 * g + 112 * b + 512) / 1024 + 128).clamp(16, 240) as u8;
            uv[1] = ((112 * r - 102 * g - 10 * b + 512) / 1024 + 128).clamp(16, 240) as u8;
        }
    }
}

/// Counters of one share, for the stats line.
#[derive(Debug, Default)]
pub struct CaptureStats {
    /// Frames read with new content, and unchanged (idle) ones.
    pub complete: AtomicU64,
    pub idle: AtomicU64,
    pub encoded: AtomicU64,
    pub keyframes: AtomicU64,
    pub bytes: AtomicU64,
    pub encode_errors: AtomicU64,
    /// Frames the encoder's rate control skipped.
    pub dropped: AtomicU64,
    pub refreshes: AtomicU64,
    pub keyframe_bytes: AtomicU64,
}

/// The capture thread's state: the newest frame, the encoder and the share policy.
struct Pipeline {
    controls: Arc<Controls>,
    out: share::FrameTx,
    stats: Arc<CaptureStats>,
    no_refresh: bool,
    encoder: Encoder,
    frame: Nv12,
    dirty: bool,
    last_encode: Option<Instant>,
    changes: std::collections::VecDeque<Instant>,
    fps: u32,
    last_keyframe: Option<Instant>,
    keyframe_bitrate: u32,
    changed_since_keyframe: bool,
}

impl Pipeline {
    /// A new picture is in `self.frame` (or `changed` false: the same as before).
    fn on_frame(&mut self, changed: bool) {
        let now = Instant::now();
        if changed {
            self.stats.complete.fetch_add(1, Ordering::Relaxed);
            self.dirty = true;
            self.changes.push_back(now);
        } else {
            self.stats.idle.fetch_add(1, Ordering::Relaxed);
        }
        self.maybe_encode(now);
    }

    /// Encodes the newest frame if [`share::frame_due`] says so (the macOS policy).
    fn maybe_encode(&mut self, now: Instant) {
        while self.changes.front().is_some_and(|t| now - *t > MOTION_WINDOW) {
            self.changes.pop_front();
        }
        let changed_per_sec = self.changes.len() as f32 / MOTION_WINDOW.as_secs_f32();
        let fps = self.controls.fps.load(Ordering::Relaxed).min(share::motion_cap(changed_per_sec, self.fps.max(share::MIN_FPS)));
        self.fps = fps;
        let bitrate = self.controls.bitrate.load(Ordering::Relaxed);
        let still_for = self.changes.back().map_or(MOTION_WINDOW, |t| now - *t);
        let refresh = !self.dirty
            && !self.no_refresh
            && self.last_keyframe.is_some_and(|t| share::refresh_due(still_for, now - t, self.changed_since_keyframe, self.keyframe_bitrate, bitrate, self.stats.keyframe_bytes.load(Ordering::Relaxed)));
        let keyframe = self.controls.keyframe.load(Ordering::Relaxed) || refresh;
        if !share::frame_due(self.last_encode.map(|t| now - t), self.dirty, fps, keyframe) {
            return;
        }
        self.encoder.set_rate(bitrate, fps);
        let force = self.controls.keyframe.swap(false, Ordering::Relaxed) || refresh;
        if force {
            (self.last_keyframe, self.keyframe_bitrate, self.changed_since_keyframe) = (Some(now), bitrate, false);
            if refresh {
                self.stats.refreshes.fetch_add(1, Ordering::Relaxed);
            }
        } else if self.dirty {
            self.changed_since_keyframe = true;
        }
        match self.encoder.encode(&self.frame.planes(), force) {
            Ok(Some((data, key))) => {
                self.stats.encoded.fetch_add(1, Ordering::Relaxed);
                self.stats.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
                if key {
                    self.stats.keyframes.fetch_add(1, Ordering::Relaxed);
                    self.stats.keyframe_bytes.store(data.len() as u64, Ordering::Relaxed);
                }
                self.out.send(Encoded { data, keyframe: key, at: now });
            }
            Ok(None) => {
                self.stats.dropped.fetch_add(1, Ordering::Relaxed);
                // A skipped forced keyframe is asked for again.
                if force {
                    self.controls.keyframe.store(true, Ordering::Relaxed);
                }
            }
            Err(e) => {
                let n = self.stats.encode_errors.fetch_add(1, Ordering::Relaxed) + 1;
                if n.is_power_of_two() {
                    log::warn!("share: encode: {e} ({n} errors)");
                }
            }
        }
        self.last_encode = Some(now);
        self.dirty = false;
    }

    /// How long to wait before reading the screen again: the frame rate's interval, at most 50 ms
    /// (repeats and keyframe requests still come in time).
    fn interval(&self) -> Duration {
        (Duration::from_secs(1) / self.controls.fps.load(Ordering::Relaxed).clamp(share::MIN_FPS, share::MAX_FPS_LIMIT)).min(Duration::from_millis(50))
    }
}

/// Reads `source` with XShm until `quit` (or the window goes), into the pipeline.
fn run_x11(source: Source, mut p: Pipeline, quit: Arc<AtomicBool>, stopped: Arc<Mutex<Option<String>>>) {
    let stop = |why: String| {
        log::warn!("share: {why}");
        *stopped.lock().unwrap() = Some(why);
    };
    let Ok((conn, root)) = connect() else { return stop("X11 connection lost".into()) };
    let mut shm: Option<Shm> = None;
    let mut previous: Vec<u8> = Vec::new();
    while !quit.load(Ordering::Relaxed) {
        let started = Instant::now();
        if region(&conn, root, &source).is_none() {
            return stop(format!("{} is no longer available", source.title));
        }
        // A minimized window has no pixmap: wait for it to come back.
        let Some((r, _pixmap)) = readable(&conn, root, &source) else {
            std::thread::sleep(p.interval());
            p.maybe_encode(Instant::now());
            continue;
        };
        let len = r.3 as usize * r.4 as usize * 4;
        if shm.as_ref().is_none_or(|s| s.len < len) {
            // The X server keeps an outgrown segment attached until told.
            if let Some(old) = shm.take() {
                let _ = conn.shm_detach(old.seg);
            }
            shm = Shm::new(&conn, len);
        }
        let grabbed = match &shm {
            Some(s) => conn.shm_get_image(r.0, r.1, r.2, r.3, r.4, !0, ImageFormat::Z_PIXMAP.into(), s.seg, 0).ok().and_then(|c| c.reply().ok()).map(|_| &s.bytes()[..len]),
            None => None,
        };
        let plain;
        let bgrx = match grabbed {
            Some(b) => b,
            None => match get_image(&conn, r) {
                Some(b) => {
                    plain = b;
                    &plain[..len]
                }
                // An unmapped (minimized) window has no pixels: wait for it.
                None => {
                    std::thread::sleep(p.interval());
                    p.maybe_encode(Instant::now());
                    continue;
                }
            },
        };
        let changed = bgrx != previous.as_slice();
        if changed {
            previous.clear();
            previous.extend_from_slice(bgrx);
            let (sw, sh) = (r.3 as usize, r.4 as usize);
            bgrx_to_nv12(bgrx, sw, sh, &mut p.frame);
        }
        p.on_frame(changed);
        std::thread::sleep(p.interval().saturating_sub(started.elapsed()));
    }
}

/// The synthetic source: a still picture with a band of noise scrolling 8 rows a frame
/// through its middle third (like scrolling text, hard to compress), 30 frames a second.
fn run_synthetic(mut p: Pipeline, quit: Arc<AtomicBool>) {
    let (w, h) = (p.frame.width, p.frame.height);
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let noise: Vec<u8> = (0..w * h)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            16 + (seed >> 56) as u8 % 220
        })
        .collect();
    let started = Instant::now();
    for n in 0u64.. {
        if quit.load(Ordering::Relaxed) {
            break;
        }
        for row in 0..h {
            let dst = &mut p.frame.y[row * w..][..w];
            if (h / 3..2 * h / 3).contains(&row) {
                let r = (row + n as usize * 8) % h;
                dst.copy_from_slice(&noise[r * w..][..w]);
            } else {
                dst.fill(if row < h / 3 { 200 } else { 60 });
            }
        }
        p.on_frame(true);
        let next = started + Duration::from_secs(1) * (n as u32 + 1) / 30;
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

/// One running share: its capture thread, which owns the X11 connection and the encoder.
pub struct Capture {
    stats: Arc<CaptureStats>,
    stopped: Arc<Mutex<Option<String>>>,
    thread: Option<(JoinHandle<()>, Arc<AtomicBool>)>,
    pub size: (u32, u32),
}

impl Capture {
    /// Encodes at most `max_size` (see [`share::Quality`]), never upscaled.
    pub fn start(source: &Source, max_size: (u32, u32), controls: Arc<Controls>, out: share::FrameTx) -> Result<Capture, String> {
        let (pw, ph) = if source.is_synthetic() {
            SYNTHETIC_SIZE
        } else {
            let (conn, root) = connect()?;
            let r = region(&conn, root, source).ok_or_else(|| format!("{} is no longer available", source.title))?;
            (r.3 as u32, r.4 as u32)
        };
        let (w, h) = share::fit(pw, ph, max_size.0, max_size.1);
        let (fps, bitrate) = (controls.fps.load(Ordering::Relaxed), controls.bitrate.load(Ordering::Relaxed));
        let stats = Arc::new(CaptureStats::default());
        let quit = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(Mutex::new(None));
        let (q, s, src, st) = (quit.clone(), stopped.clone(), source.clone(), stats.clone());
        // The encoder is made on the capture thread (a VA-API one stays on the thread that made it);
        // the thread says whether that worked before it starts reading.
        let (ready, started) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name(if source.is_synthetic() { "share-synthetic" } else { "share" }.into())
            .spawn(move || {
                let encoder = match Encoder::new((w, h), bitrate.max(share::MIN_BITRATE), fps.max(share::MIN_FPS), Content::Screen) {
                    Ok(e) => e,
                    Err(e) => return drop(ready.send(Err(e))),
                };
                let kind = encoder.kind();
                let _ = ready.send(Ok(kind));
                let pipeline = Pipeline {
                    controls,
                    out,
                    stats: st,
                    no_refresh: std::env::var_os("PARLEY_DEBUG_SHARE_NO_REFRESH").is_some(),
                    encoder,
                    frame: Nv12::new(w as usize, h as usize, false),
                    dirty: false,
                    last_encode: None,
                    changes: Default::default(),
                    fps,
                    last_keyframe: None,
                    keyframe_bitrate: 0,
                    changed_since_keyframe: false,
                };
                if src.is_synthetic() { run_synthetic(pipeline, q) } else { run_x11(src, pipeline, q, s) }
            })
            .map_err(|e| e.to_string())?;
        let kind = started.recv().map_err(|_| "share: the capture thread ended".to_string())??;
        if source.is_synthetic() {
            log::info!("share: synthetic {w}x{h}, {fps} fps, {bitrate} bit/s ({kind})");
        } else {
            log::info!("share: capturing {:?} {:?} ({pw}x{ph} px) at {w}x{h}, {fps} fps, {bitrate} bit/s (X11, {kind})", source.kind, source.title);
        }
        Ok(Capture { stats, stopped, thread: Some((thread, quit)), size: (w, h) })
    }

    pub fn stats(&self) -> &CaptureStats {
        &self.stats
    }

    /// Why the capture stopped by itself (the window closed), if it did.
    pub fn stopped(&self) -> Option<String> {
        self.stopped.lock().unwrap().clone()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some((thread, quit)) = self.thread.take() {
            quit.store(true, Ordering::Relaxed);
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgrx_becomes_bt709_studio_range_nv12() {
        // 2×2 of white, black, pure red, pure blue; then grey scaled 4×4 → 2×2.
        let px = |b: u8, g: u8, r: u8| [b, g, r, 0];
        let src: Vec<u8> = [px(255, 255, 255), px(0, 0, 0), px(0, 0, 255), px(255, 0, 0)].concat();
        let mut out = Nv12::new(2, 2, false);
        bgrx_to_nv12(&src, 2, 2, &mut out);
        assert_eq!(&out.y, &[235, 16, 63, 32], "BT.709 luma of white, black, red, blue");
        let grey = [128u8, 128, 128, 0].repeat(16);
        bgrx_to_nv12(&grey, 4, 4, &mut out);
        assert!(out.y.iter().all(|&v| v == 126) && out.uv == [128, 128], "{:?} {:?}", out.y, out.uv);
    }
}

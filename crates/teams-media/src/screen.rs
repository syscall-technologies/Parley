//! Screen sharing capture and encode on macOS (M12): ScreenCaptureKit captures one display
//! or one window, scaled on the GPU to at most 1920×1080 (or the user's cap) in NV12 (sRGB, BT.709), and VideoToolbox encodes
//! it in hardware to H.264 Constrained Baseline (low-latency rate control, no B-frames).
//! Only frames whose content changed are encoded (SCK marks unchanged display frames `idle`;
//! window frames are compared, see [`same_pixels`]), plus a
//! 1 s repeat, keyframes on request and a keyframe once changed content settles (quality
//! refresh); the policy is [`crate::share`]. Encoded access units
//! go to the media thread over a channel. Needs macOS 14 (screenshots, content info).

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetH264ParameterSetAtIndex, kCMSampleAttachmentKey_NotSync,
    kCMTimeInvalid, kCMVideoCodecType_H264,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRow, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth, CVPixelBufferGetWidthOfPlane,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferPool, CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey,
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey, kCVImageBufferColorPrimaries_ITU_R_709_2,
    kCVImageBufferTransferFunction_ITU_R_709_2, kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVPixelFormatType_32BGRA,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCFrameStatus, SCScreenshotManager, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType, SCWindow,
};
use objc2_video_toolbox::{
    VTCompressionOutputCallback, VTCompressionSession, VTEncodeInfoFlags, VTSession, VTSessionSetProperty, kVTCompressionPropertyKey_AllowFrameReordering,
    kVTCompressionPropertyKey_AverageBitRate, kVTCompressionPropertyKey_ColorPrimaries, kVTCompressionPropertyKey_ExpectedFrameRate, kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration,
    kVTCompressionPropertyKey_ProfileLevel, kVTCompressionPropertyKey_RealTime, kVTCompressionPropertyKey_TransferFunction,
    kVTCompressionPropertyKey_YCbCrMatrix, kVTEncodeFrameOptionKey_ForceKeyFrame,
    kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel, kVTVideoEncoderSpecification_EnableLowLatencyRateControl,
};

use crate::share::{self, Controls, Encoded};

const TICK: Duration = Duration::from_millis(50);
const MOTION_WINDOW: Duration = Duration::from_secs(2);
const BLOCK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Display,
    Window,
}

/// A display or window that can be shared.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub kind: SourceKind,
    /// `CGDirectDisplayID` or `CGWindowID`.
    pub id: u32,
    /// The window title, or "Screen N" for a display.
    pub title: String,
    /// The owning application (empty for a display).
    pub app: String,
    pub pid: i32,
    /// Global coordinates in points, origin top-left of the main display.
    pub frame: (f64, f64, f64, f64),
}

/// The synthetic source's title (automated runs: a locked screen gives SCK nothing).
pub const SYNTHETIC: &str = "synthetic";
/// The size of the moving test window the synthetic source stands in for.
const SYNTHETIC_SIZE: (u32, u32) = (1640, 1080);

impl Source {
    /// A moving texture made here, no display needed ([`synthetic`]).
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

/// A command-line process (the probe) has no window-server connection until CoreGraphics
/// is touched once; SCK and the TCC calls assert without one. The app already has it.
fn connect_window_server() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        objc2_core_graphics::CGMainDisplayID();
    });
}

/// Screen Recording permission (TCC), without prompting.
pub fn has_permission() -> bool {
    connect_window_server();
    objc2_core_graphics::CGPreflightScreenCaptureAccess()
}

/// Shows the system prompt the first time; afterwards macOS only points to System Settings.
/// Returns whether access is granted now (a new grant usually needs an app restart).
pub fn request_permission() -> bool {
    connect_window_server();
    objc2_core_graphics::CGRequestScreenCaptureAccess()
}

/// Runs an SCK call that answers through a completion block, and waits for the answer.
fn wait_for<T: Send + 'static>(start: impl FnOnce(Sender<T>)) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    start(tx);
    rx.recv_timeout(BLOCK_TIMEOUT).ok()
}

pub(crate) struct SendBox<T>(pub(crate) T);
// SAFETY: ScreenCaptureKit and VideoToolbox objects are thread-safe reference-counted objects;
// we only move them between threads, every mutable use is behind a Mutex.
unsafe impl<T> Send for SendBox<T> {}

fn shareable_content() -> Result<Retained<SCShareableContent>, String> {
    connect_window_server();
    wait_for(|tx| {
        let block = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
            let r = match unsafe { Retained::retain(content) } {
                Some(c) => Ok(SendBox(c)),
                None => Err(unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string()).unwrap_or_else(|| "no content".into())),
            };
            let _ = tx.send(r);
        });
        unsafe { SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(true, true, &block) };
    })
    .ok_or("ScreenCaptureKit did not answer")?
    .map(|b| b.0)
}

/// The displays, then the on-screen application windows (normal layer, titled, not tiny).
/// Our own windows are included: callers filter by `pid`.
pub fn sources() -> Result<Vec<Source>, String> {
    let content = shareable_content()?;
    let mut out = Vec::new();
    unsafe {
        for (i, d) in content.displays().iter().enumerate() {
            let f = d.frame();
            out.push(Source {
                kind: SourceKind::Display,
                id: d.displayID(),
                title: format!("Screen {}", i + 1),
                app: String::new(),
                pid: 0,
                frame: (f.origin.x, f.origin.y, f.size.width, f.size.height),
            });
        }
        for w in content.windows().iter() {
            let f = w.frame();
            let title = w.title().map(|t| t.to_string()).unwrap_or_default();
            if w.windowLayer() != 0 || title.is_empty() || f.size.width < 64.0 || f.size.height < 64.0 {
                continue;
            }
            let app = w.owningApplication();
            out.push(Source {
                kind: SourceKind::Window,
                id: w.windowID(),
                title,
                app: app.as_ref().map(|a| a.applicationName().to_string()).unwrap_or_default(),
                pid: app.as_ref().map(|a| a.processID()).unwrap_or(0),
                frame: (f.origin.x, f.origin.y, f.size.width, f.size.height),
            });
        }
    }
    Ok(out)
}

enum Target {
    Display(Retained<SCDisplay>),
    Window(Retained<SCWindow>),
}

fn find(content: &SCShareableContent, source: &Source) -> Option<Target> {
    unsafe {
        match source.kind {
            SourceKind::Display => content.displays().iter().find(|d| d.displayID() == source.id).map(Target::Display),
            SourceKind::Window => content.windows().iter().find(|w| w.windowID() == source.id).map(Target::Window),
        }
    }
}

/// A display without our own windows (no mirror of the call screen, no sharing border), or
/// one window on its own.
fn filter(content: &SCShareableContent, target: &Target) -> Retained<SCContentFilter> {
    unsafe {
        match target {
            Target::Display(d) => {
                let me = std::process::id() as i32;
                let ours: Vec<_> = content.applications().iter().filter(|a| a.processID() == me).collect();
                let ours = NSArray::from_retained_slice(&ours);
                SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(SCContentFilter::alloc(), d, &ours, &NSArray::new())
            }
            Target::Window(w) => SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), w),
        }
    }
}

/// The filter's size in pixels (points × backing scale).
fn pixel_size(filter: &SCContentFilter) -> (u32, u32) {
    unsafe {
        let info = SCShareableContent::infoForFilter(filter);
        let (rect, scale) = (info.contentRect(), info.pointPixelScale() as f64);
        ((rect.size.width * scale).round() as u32, (rect.size.height * scale).round() as u32)
    }
}

/// Previews for the picker, `max` pixels on the longer side; `None` where SCK failed.
pub fn thumbnails(sources: &[Source], max: u32) -> Vec<Option<Thumbnail>> {
    let Ok(content) = shareable_content() else { return vec![None; sources.len()] };
    sources
        .iter()
        .map(|s| {
            let target = find(&content, s)?;
            let filter = filter(&content, &target);
            let (w, h) = pixel_size(&filter);
            let (w, h) = share::fit(w, h, max, max);
            let config = unsafe { SCStreamConfiguration::new() };
            unsafe {
                config.setWidth(w as usize);
                config.setHeight(h as usize);
                config.setPixelFormat(kCVPixelFormatType_32BGRA);
                config.setShowsCursor(false);
            }
            wait_for(|tx| {
                let block = RcBlock::new(move |sample: *mut CMSampleBuffer, _: *mut NSError| {
                    let thumb = unsafe { sample.as_ref() }.and_then(|s| unsafe { s.image_buffer() }).and_then(|b| bgra(&b));
                    let _ = tx.send(thumb);
                });
                unsafe { SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(&filter, &config, Some(&block)) };
            })
            .flatten()
        })
        .collect()
}

fn bgra(buffer: &CVImageBuffer) -> Option<Thumbnail> {
    unsafe {
        if CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return None;
        }
        let (w, h, row) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer), CVPixelBufferGetBytesPerRow(buffer));
        let base = CVPixelBufferGetBaseAddress(buffer) as *const u8;
        let thumb = (!base.is_null()).then(|| {
            let mut bgra = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                bgra.extend_from_slice(std::slice::from_raw_parts(base.add(y * row), w * 4));
            }
            Thumbnail { width: w as u32, height: h as u32, bgra }
        });
        CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
        thumb
    }
}

/// Counters of one share, for the stats line.
#[derive(Debug, Default)]
pub struct CaptureStats {
    /// Frames SCK delivered with new content, and unchanged (idle) ones.
    pub complete: AtomicU64,
    pub idle: AtomicU64,
    pub encoded: AtomicU64,
    pub keyframes: AtomicU64,
    pub bytes: AtomicU64,
    pub encode_errors: AtomicU64,
    /// Frames the encoder's rate control dropped.
    pub dropped: AtomicU64,
    /// Keyframes of settled content ([`share::refresh_due`]), included in `keyframes`.
    pub refreshes: AtomicU64,
    /// The size of the newest keyframe.
    pub keyframe_bytes: AtomicU64,
}

struct State {
    session: Option<CFRetained<VTCompressionSession>>,
    stream: Option<Retained<SCStream>>,
    config: Retained<SCStreamConfiguration>,
    /// The newest frame with content, kept for repeats and keyframes.
    latest: Option<CFRetained<CVImageBuffer>>,
    dirty: bool,
    last_encode: Option<Instant>,
    /// When frames with new content arrived, over the last 2 s (for [`share::motion_cap`]).
    changes: std::collections::VecDeque<Instant>,
    /// What the encoder and SCK are set to.
    bitrate: u32,
    fps: u32,
    /// The last forced keyframe: when, at what bitrate, and whether new content was encoded
    /// since (for [`share::refresh_due`]).
    last_keyframe: Option<Instant>,
    keyframe_bitrate: u32,
    changed_since_keyframe: bool,
}

struct Shared {
    state: Mutex<SendBox<State>>,
    controls: Arc<Controls>,
    out: share::FrameTx,
    start: Instant,
    /// `PARLEY_DEBUG_SHARE_NO_REFRESH`: no quality refreshes, so keyframes come only at the
    /// start and on PLI/FIR (like the official client as a sender; a late-join test aid).
    no_refresh: bool,
    stats: Arc<CaptureStats>,
    /// Why SCK stopped on its own (window closed, permission revoked, user stopped it).
    stopped: Mutex<Option<String>>,
}

define_class!(
    // SCK's output and delegate for one share; frames arrive on SCK's queue.
    #[unsafe(super(NSObject))]
    #[name = "ParleyShareOutput"]
    #[ivars = Arc<Shared>]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind == SCStreamOutputType::Screen {
                self.ivars().on_frame(sample);
            }
        }
    }

    unsafe impl SCStreamDelegate for Output {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            log::warn!("share: ScreenCaptureKit stopped: {} (code {})", error.localizedDescription(), error.code());
            *self.ivars().stopped.lock().unwrap() = Some(error.localizedDescription().to_string());
        }
    }
);

impl Output {
    fn new(shared: Arc<Shared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(shared);
        unsafe { msg_send![super(this), init] }
    }
}

/// `SCStreamFrameInfoStatus` of a frame.
fn frame_status(sample: &CMSampleBuffer) -> Option<SCFrameStatus> {
    let array = unsafe { sample.sample_attachments_array(false) }?;
    // SAFETY: toll-free bridged; the attachments are an array of dictionaries.
    let array: &NSArray<NSDictionary<NSString, AnyObject>> = unsafe { &*(CFRetained::as_ptr(&array).as_ptr() as *const _) };
    let dict = array.firstObject()?;
    let n = dict.objectForKey(unsafe { SCStreamFrameInfoStatus })?.downcast::<NSNumber>().ok()?;
    Some(SCFrameStatus(n.integerValue()))
}

/// Whether two NV12 frames have the same pixels. SCK marks every frame of a window capture
/// `complete` with the whole window dirty, even when nothing changed, so we compare. Both
/// planes, row by row, stopping at the first difference: about 2.6 MB at 1080p.
fn same_pixels(a: &CVImageBuffer, b: &CVImageBuffer) -> bool {
    unsafe {
        let planes = CVPixelBufferGetPlaneCount(a);
        if planes != CVPixelBufferGetPlaneCount(b) || CVPixelBufferGetWidth(a) != CVPixelBufferGetWidth(b) || CVPixelBufferGetHeight(a) != CVPixelBufferGetHeight(b) {
            return false;
        }
        if CVPixelBufferLockBaseAddress(a, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return false;
        }
        if CVPixelBufferLockBaseAddress(b, CVPixelBufferLockFlags::ReadOnly) != 0 {
            CVPixelBufferUnlockBaseAddress(a, CVPixelBufferLockFlags::ReadOnly);
            return false;
        }
        let same = (0..planes).all(|p| {
            let (pa, pb) = (CVPixelBufferGetBaseAddressOfPlane(a, p) as *const u8, CVPixelBufferGetBaseAddressOfPlane(b, p) as *const u8);
            if pa.is_null() || pb.is_null() {
                return false;
            }
            let rows = CVPixelBufferGetHeightOfPlane(a, p);
            let (sa, sb) = (CVPixelBufferGetBytesPerRowOfPlane(a, p), CVPixelBufferGetBytesPerRowOfPlane(b, p));
            // NV12: one byte per luma sample, two per chroma pair.
            let width = CVPixelBufferGetWidthOfPlane(a, p) * if p == 0 { 1 } else { 2 };
            share::rows_equal(std::slice::from_raw_parts(pa, sa * rows), sa, std::slice::from_raw_parts(pb, sb * rows), sb, width, rows)
        });
        CVPixelBufferUnlockBaseAddress(b, CVPixelBufferLockFlags::ReadOnly);
        CVPixelBufferUnlockBaseAddress(a, CVPixelBufferLockFlags::ReadOnly);
        same
    }
}

impl Shared {
    /// A synthetic frame: always new content.
    fn on_buffer(&self, buffer: CFRetained<CVImageBuffer>) {
        let mut st = self.state.lock().unwrap();
        self.stats.complete.fetch_add(1, Ordering::Relaxed);
        st.0.latest = Some(buffer);
        st.0.dirty = true;
        st.0.changes.push_back(Instant::now());
        self.maybe_encode(&mut st.0);
    }

    fn on_frame(&self, sample: &CMSampleBuffer) {
        let status = frame_status(sample);
        let mut st = self.state.lock().unwrap();
        let buffer = (status == Some(SCFrameStatus::Complete)).then(|| unsafe { sample.image_buffer() }).flatten();
        match buffer {
            Some(buffer) if !st.0.latest.as_ref().is_some_and(|prev| same_pixels(prev, &buffer)) => {
                self.stats.complete.fetch_add(1, Ordering::Relaxed);
                st.0.latest = Some(buffer);
                st.0.dirty = true;
                st.0.changes.push_back(Instant::now());
            }
            Some(_) | None if matches!(status, Some(SCFrameStatus::Complete | SCFrameStatus::Idle)) => {
                self.stats.idle.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
        self.maybe_encode(&mut st.0);
    }

    /// Encodes the newest frame if [`share::frame_due`] says so, after applying the media
    /// thread's bitrate and frame rate.
    fn maybe_encode(&self, st: &mut State) {
        let now = Instant::now();
        while st.changes.front().is_some_and(|t| now - *t > MOTION_WINDOW) {
            st.changes.pop_front();
        }
        let changed_per_sec = st.changes.len() as f32 / MOTION_WINDOW.as_secs_f32();
        let fps = self.controls.fps.load(Ordering::Relaxed).min(share::motion_cap(changed_per_sec, st.fps.max(share::MIN_FPS)));
        let still_for = st.changes.back().map_or(MOTION_WINDOW, |t| now - *t);
        let refresh = !st.dirty
            && !self.no_refresh
            && st.last_keyframe.is_some_and(|t| {
                let (bitrate, bytes) = (self.controls.bitrate.load(Ordering::Relaxed), self.stats.keyframe_bytes.load(Ordering::Relaxed));
                share::refresh_due(still_for, now - t, st.changed_since_keyframe, st.keyframe_bitrate, bitrate, bytes)
            });
        let keyframe = self.controls.keyframe.load(Ordering::Relaxed) || refresh;
        let (Some(buffer), Some(session)) = (st.latest.clone(), st.session.clone()) else { return };
        if !share::frame_due(st.last_encode.map(|t| now - t), st.dirty, fps, keyframe) {
            return;
        }
        self.apply_rates(st, fps);
        let force = self.controls.keyframe.swap(false, Ordering::Relaxed) || refresh;
        if force {
            (st.last_keyframe, st.keyframe_bitrate, st.changed_since_keyframe) = (Some(now), st.bitrate, false);
            if refresh {
                self.stats.refreshes.fetch_add(1, Ordering::Relaxed);
            }
        } else if st.dirty {
            st.changed_since_keyframe = true;
        }
        let props = force.then(|| dictionary(&[(unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame }, CFBoolean::new(true))]));
        let pts = unsafe { CMTime::new((now - self.start).as_micros() as i64, 1_000_000) };
        // The frame's refcon marks a forced keyframe, so a dropped one is asked for again.
        let status = unsafe {
            session.encode_frame(&buffer, pts, kCMTimeInvalid, props.as_deref().map(|d| d.as_opaque()), force as usize as *mut c_void, null_mut())
        };
        if status != 0 {
            let n = self.stats.encode_errors.fetch_add(1, Ordering::Relaxed) + 1;
            // 1, 2, 4, 8…: a broken session fails every frame.
            if n.is_power_of_two() {
                log::warn!("share: encode_frame {status} ({n} errors)");
            }
        }
        st.last_encode = Some(now);
        st.dirty = false;
    }

    fn apply_rates(&self, st: &mut State, fps: u32) {
        let bitrate = self.controls.bitrate.load(Ordering::Relaxed);
        let Some(session) = st.session.clone() else { return };
        if bitrate != st.bitrate {
            st.bitrate = bitrate;
            set_property(&session, unsafe { kVTCompressionPropertyKey_AverageBitRate }, &CFNumber::new_i32(bitrate as i32));
        }
        if fps != st.fps {
            st.fps = fps;
            set_property(&session, unsafe { kVTCompressionPropertyKey_ExpectedFrameRate }, &CFNumber::new_i32(fps as i32));
            // SCK paces the capture itself, so faster changes are not even copied.
            unsafe {
                st.config.setMinimumFrameInterval(CMTime::new(1, fps as i32));
                if let Some(stream) = &st.stream {
                    let done = RcBlock::new(|error: *mut NSError| {
                        if let Some(e) = error.as_ref() {
                            log::warn!("share: updateConfiguration: {}", e.localizedDescription());
                        }
                    });
                    stream.updateConfiguration_completionHandler(&st.config, Some(&done));
                }
            }
        }
    }
}

/// The synthetic source: 30 frames a second of a still picture with a band of noise scrolling
/// 8 rows a frame through its middle third (like scrolling text, hard to compress), in NV12.
fn synthetic(shared: Arc<Shared>, (w, h): (u32, u32), quit: Arc<AtomicBool>) {
    let (cw, ch, format) = (CFNumber::new_i32(w as i32), CFNumber::new_i32(h as i32), CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as i32));
    let attrs = dictionary(&[
        (unsafe { kCVPixelBufferIOSurfacePropertiesKey }, &CFDictionary::<CFString, CFType>::empty()),
        (unsafe { kCVPixelBufferWidthKey }, &cw),
        (unsafe { kCVPixelBufferHeightKey }, &ch),
        (unsafe { kCVPixelBufferPixelFormatTypeKey }, &format),
    ]);
    let mut pool: *mut CVPixelBufferPool = null_mut();
    let status = unsafe { CVPixelBufferPool::create(None, None, Some(attrs.as_opaque()), NonNull::from(&mut pool)) };
    let Some(pool) = NonNull::new(pool).filter(|_| status == 0).map(|p| unsafe { CFRetained::from_raw(p) }) else {
        log::warn!("share: synthetic pool: {status}");
        return;
    };
    let (w, h) = (w as usize, h as usize);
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
        let mut buffer: *mut CVPixelBuffer = null_mut();
        let status = unsafe { CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut buffer)) };
        if let (0, Some(b)) = (status, NonNull::new(buffer)) {
            let buffer = unsafe { CFRetained::from_raw(b) };
            unsafe {
                if CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags(0)) == 0 {
                    let (y, uv) = (CVPixelBufferGetBaseAddressOfPlane(&buffer, 0) as *mut u8, CVPixelBufferGetBaseAddressOfPlane(&buffer, 1) as *mut u8);
                    let (ys, uvs) = (CVPixelBufferGetBytesPerRowOfPlane(&buffer, 0), CVPixelBufferGetBytesPerRowOfPlane(&buffer, 1));
                    for row in 0..h {
                        let dst = std::slice::from_raw_parts_mut(y.add(row * ys), w);
                        if (h / 3..2 * h / 3).contains(&row) {
                            let r = (row + n as usize * 8) % h;
                            dst.copy_from_slice(&noise[r * w..r * w + w]);
                        } else {
                            dst.fill(if row < h / 3 { 200 } else { 60 });
                        }
                    }
                    std::slice::from_raw_parts_mut(uv, uvs * h / 2).fill(128);
                    CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags(0));
                    shared.on_buffer(buffer);
                }
            }
        }
        let next = started + Duration::from_secs(1) * (n as u32 + 1) / 30;
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

pub(crate) fn dictionary(pairs: &[(&CFString, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let (keys, values): (Vec<&CFString>, Vec<&CFType>) = pairs.iter().copied().unzip();
    CFDictionary::from_slices(&keys, &values)
}

pub(crate) fn set_property(session: &VTCompressionSession, key: &CFString, value: &CFType) {
    // SAFETY: a compression session is a VTSession.
    let session = unsafe { &*(session as *const VTCompressionSession as *const VTSession) };
    let status = unsafe { VTSessionSetProperty(session, key, Some(value)) };
    if status != 0 {
        log::warn!("share: VTSessionSetProperty {key}: {status}");
    }
}

/// VideoToolbox's output callback (on its own thread): AVCC data, plus SPS and PPS in front
/// of keyframes, to the media thread.
unsafe extern "C-unwind" fn encoded(refcon: *mut c_void, forced: *mut c_void, status: i32, flags: VTEncodeInfoFlags, sample: *mut CMSampleBuffer) {
    // SAFETY: `refcon` is the `Shared` the session was created with; it outlives the session.
    let shared = unsafe { &*(refcon as *const Shared) };
    let sample = unsafe { sample.as_ref() };
    let Some(sample) = sample.filter(|_| status == 0 && !flags.contains(VTEncodeInfoFlags::FrameDropped)) else {
        // A keyframe the MP asked for (PLI) must come: it may wait for it to start forwarding.
        if !forced.is_null() {
            log::info!("share: the forced keyframe was dropped, forcing the next frame");
            shared.controls.keyframe.store(true, Ordering::Relaxed);
        }
        // Low-latency rate control drops frames to hold the bitrate: not an error.
        if status == 0 {
            shared.stats.dropped.fetch_add(1, Ordering::Relaxed);
        } else {
            let n = shared.stats.encode_errors.fetch_add(1, Ordering::Relaxed) + 1;
            if n.is_power_of_two() {
                log::warn!("share: encoder output {status} ({n} errors)");
            }
        }
        return;
    };
    let keyframe = !not_sync(sample);
    let mut data = Vec::new();
    if keyframe {
        if let Some(format) = unsafe { sample.format_description() } {
            for set in parameter_sets(&format) {
                data.extend_from_slice(&(set.len() as u32).to_be_bytes());
                data.extend_from_slice(&set);
            }
        }
    }
    let Some(block) = (unsafe { sample.data_buffer() }) else { return };
    let len = unsafe { block.data_length() };
    let at = data.len();
    data.resize(at + len, 0);
    if unsafe { block.copy_data_bytes(0, len, NonNull::new(data[at..].as_mut_ptr().cast()).unwrap()) } != 0 {
        return;
    }
    let pts = unsafe { sample.presentation_time_stamp() };
    let captured = shared.start + Duration::from_micros(pts.value.max(0) as u64);
    shared.stats.encoded.fetch_add(1, Ordering::Relaxed);
    shared.stats.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
    if keyframe {
        shared.stats.keyframes.fetch_add(1, Ordering::Relaxed);
        shared.stats.keyframe_bytes.store(data.len() as u64, Ordering::Relaxed);
    }
    shared.out.send(Encoded { data, keyframe, at: captured });
}

pub(crate) fn not_sync(sample: &CMSampleBuffer) -> bool {
    let Some(array) = (unsafe { sample.sample_attachments_array(false) }) else { return false };
    // SAFETY: toll-free bridged, as in `frame_status`.
    let array: &NSArray<NSDictionary<NSString, AnyObject>> = unsafe { &*(CFRetained::as_ptr(&array).as_ptr() as *const _) };
    let key: &NSString = unsafe { &*(kCMSampleAttachmentKey_NotSync as *const CFString as *const NSString) };
    array.firstObject().and_then(|d| d.objectForKey(key)).and_then(|v| v.downcast::<NSNumber>().ok()).is_some_and(|n| n.boolValue())
}

pub(crate) fn parameter_sets(format: &CMFormatDescription) -> Vec<Vec<u8>> {
    let mut count = 0usize;
    let status = unsafe { CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format, 0, null_mut(), null_mut(), &mut count, null_mut()) };
    if status != 0 {
        return vec![];
    }
    (0..count)
        .filter_map(|i| {
            let (mut ptr, mut len) = (std::ptr::null(), 0usize);
            let status = unsafe { CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format, i, &mut ptr, &mut len, null_mut(), null_mut()) };
            (status == 0 && !ptr.is_null()).then(|| unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec())
        })
        .collect()
}

/// A hardware H.264 session whose output goes to `callback` with `refcon` (camera and share).
pub(crate) fn create_session(width: u32, height: u32, callback: VTCompressionOutputCallback, refcon: *mut c_void) -> Result<CFRetained<VTCompressionSession>, String> {
    // Low-latency rate control (macOS 11.3+, hardware only) keeps every frame near the
    // target size; without it a keyframe can burst. Fall back if this Mac refuses it.
    for low_latency in [true, false] {
        let spec = low_latency.then(|| dictionary(&[(unsafe { kVTVideoEncoderSpecification_EnableLowLatencyRateControl }, CFBoolean::new(true))]));
        let mut session: *mut VTCompressionSession = null_mut();
        let status = unsafe {
            VTCompressionSession::create(
                None,
                width as i32,
                height as i32,
                kCMVideoCodecType_H264,
                spec.as_deref().map(|d| d.as_opaque()),
                None,
                None,
                callback,
                refcon,
                NonNull::from(&mut session),
            )
        };
        if status == 0 {
            if let Some(s) = NonNull::new(session) {
                log::info!("share: VideoToolbox H.264 {width}x{height}, low latency {low_latency}");
                return Ok(unsafe { CFRetained::from_raw(s) });
            }
        }
        log::warn!("share: VTCompressionSessionCreate (low latency {low_latency}): {status}");
    }
    Err("VideoToolbox: no H.264 encoder".into())
}

/// Real-time Constrained Baseline without B-frames, BT.709 in the SPS, keyframes on request.
pub(crate) fn configure_h264(session: &VTCompressionSession) {
    set_property(session, unsafe { kVTCompressionPropertyKey_RealTime }, CFBoolean::new(true));
    set_property(session, unsafe { kVTCompressionPropertyKey_ProfileLevel }, unsafe { kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel });
    set_property(session, unsafe { kVTCompressionPropertyKey_AllowFrameReordering }, CFBoolean::new(false));
    // Signalled in the SPS (VUI colour description), so decoders do not have to guess.
    set_property(session, unsafe { kVTCompressionPropertyKey_ColorPrimaries }, unsafe { kCVImageBufferColorPrimaries_ITU_R_709_2 });
    set_property(session, unsafe { kVTCompressionPropertyKey_TransferFunction }, unsafe { kCVImageBufferTransferFunction_ITU_R_709_2 });
    set_property(session, unsafe { kVTCompressionPropertyKey_YCbCrMatrix }, unsafe { kCVImageBufferYCbCrMatrix_ITU_R_709_2 });
    // Keyframes come on PLI/FIR; this only bounds the damage of a lost request.
    set_property(session, unsafe { kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration }, &CFNumber::new_i32(120));
}

/// One running share: the SCK stream, the encoder and a 50 ms tick for repeats and
/// keyframe requests when the content is idle (SCK then delivers nothing new).
pub struct Capture {
    shared: Arc<Shared>,
    output: SendBox<Retained<Output>>,
    tick: Option<JoinHandle<()>>,
    quit: Arc<AtomicBool>,
    pub size: (u32, u32),
}

impl Capture {
    /// Encodes at most `max_size` (see [`share::Quality`]), never upscaled.
    pub fn start(source: &Source, max_size: (u32, u32), controls: Arc<Controls>, out: share::FrameTx) -> Result<Capture, String> {
        let filter = if source.is_synthetic() {
            None
        } else {
            if !has_permission() {
                return Err("Screen Recording permission is not granted".into());
            }
            let content = shareable_content()?;
            let target = find(&content, source).ok_or_else(|| format!("{} is no longer available", source.title))?;
            Some(filter(&content, &target))
        };
        let (pw, ph) = filter.as_ref().map_or(SYNTHETIC_SIZE, |f| pixel_size(f));
        let (w, h) = share::fit(pw, ph, max_size.0, max_size.1);
        let fps = controls.fps.load(Ordering::Relaxed);
        let bitrate = controls.bitrate.load(Ordering::Relaxed);

        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            config.setWidth(w as usize);
            config.setHeight(h as usize);
            config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            // sRGB values with the BT.709 matrix (limited range: 420v). Left alone, SCK gives
            // the display's own colour space (Display P3 on recent Macs), which receivers read
            // as BT.709: every colour looked faded.
            config.setColorSpaceName(objc2_core_graphics::kCGColorSpaceSRGB);
            config.setColorMatrix(objc2_core_graphics::kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
            config.setMinimumFrameInterval(CMTime::new(1, fps as i32));
            config.setShowsCursor(true);
            config.setScalesToFit(true);
            config.setPreservesAspectRatio(true);
            // We keep one frame for repeats and VideoToolbox holds one or two.
            config.setQueueDepth(5);
        }

        let shared = Arc::new(Shared {
            state: Mutex::new(SendBox(State {
                session: None,
                stream: None,
                config: config.clone(),
                latest: None,
                dirty: false,
                last_encode: None,
                changes: Default::default(),
                bitrate: 0,
                fps: 0,
                last_keyframe: None,
                keyframe_bitrate: 0,
                changed_since_keyframe: false,
            })),
            controls,
            out,
            start: Instant::now(),
            no_refresh: std::env::var_os("PARLEY_DEBUG_SHARE_NO_REFRESH").is_some(),
            stats: Arc::default(),
            stopped: Mutex::new(None),
        });
        // The callback's refcon is `Shared` itself; the session is invalidated before the
        // last `Arc` goes (see `Drop`).
        let session = create_session(w, h, Some(encoded), Arc::as_ptr(&shared) as *mut c_void)?;
        configure_h264(&session);
        {
            let mut st = shared.state.lock().unwrap();
            st.0.session = Some(session);
            shared.apply_rates(&mut st.0, fps);
        }

        let output = Output::new(shared.clone());
        let quit = Arc::new(AtomicBool::new(false));
        let Some(filter) = filter else {
            let thread = std::thread::Builder::new()
                .name("share-synthetic".into())
                .spawn({
                    let (shared, quit) = (shared.clone(), quit.clone());
                    move || synthetic(shared, (w, h), quit)
                })
                .map_err(|e| e.to_string())?;
            log::info!("share: synthetic {w}x{h}, {fps} fps, {bitrate} bit/s");
            return Ok(Capture { shared, output: SendBox(output), tick: Some(thread), quit, size: (w, h) });
        };
        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &config, Some(ProtocolObject::from_ref(&*output)))
        };
        let queue = dispatch2::DispatchQueue::new("parley.share", None);
        unsafe { stream.addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*output), SCStreamOutputType::Screen, Some(&queue)) }
            .map_err(|e| e.localizedDescription().to_string())?;
        let started = wait_for(|tx| {
            let block = RcBlock::new(move |error: *mut NSError| {
                let _ = tx.send(unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string()));
            });
            unsafe { stream.startCaptureWithCompletionHandler(Some(&block)) };
        });
        match started {
            Some(None) => {}
            Some(Some(e)) => return Err(format!("ScreenCaptureKit: {e}")),
            None => return Err("ScreenCaptureKit did not start".into()),
        }
        log::info!("share: capturing {:?} {:?} ({pw}x{ph} px) at {w}x{h}, {fps} fps, {bitrate} bit/s", source.kind, source.title);
        shared.state.lock().unwrap().0.stream = Some(stream);

        let tick = std::thread::Builder::new()
            .name("share-tick".into())
            .spawn({
                let (shared, quit) = (shared.clone(), quit.clone());
                move || {
                    while !quit.load(Ordering::Relaxed) {
                        std::thread::sleep(TICK);
                        shared.maybe_encode(&mut shared.state.lock().unwrap().0);
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Capture { shared, output: SendBox(output), tick: Some(tick), quit, size: (w, h) })
    }

    pub fn stats(&self) -> &CaptureStats {
        &self.shared.stats
    }

    /// Why SCK stopped by itself, if it did.
    pub fn stopped(&self) -> Option<String> {
        self.shared.stopped.lock().unwrap().clone()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
        if let Some(t) = self.tick.take() {
            let _ = t.join();
        }
        let (stream, session) = {
            let mut st = self.shared.state.lock().unwrap();
            st.0.latest = None;
            (st.0.stream.take(), st.0.session.take())
        };
        if let Some(stream) = stream {
            let _ = wait_for(|tx| {
                let block = RcBlock::new(move |_: *mut NSError| {
                    let _ = tx.send(());
                });
                unsafe { stream.stopCaptureWithCompletionHandler(Some(&block)) };
            });
            let _ = unsafe { stream.removeStreamOutput_type_error(ProtocolObject::from_ref(&*self.output.0), SCStreamOutputType::Screen) };
        }
        if let Some(session) = session {
            unsafe {
                session.complete_frames(kCMTimeInvalid);
                session.invalidate();
            }
        }
    }
}

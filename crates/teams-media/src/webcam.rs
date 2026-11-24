//! Our camera on macOS: AVFoundation captures one camera in its largest format up to 1080p30,
//! full-range NV12 (or the synthetic pattern of [`camera::synthetic_frame`] for automated
//! runs), VideoToolbox encodes it with the share's H.264 settings ([`screen::configure_h264`])
//! at the size the MP asked for (it scales on the way in), and a mirrored full-size copy in an
//! IOSurface goes to the self-preview whenever the UI took the last one. Dropping the
//! [`Capture`] stops the session, so the camera's light goes out. The rate policy is
//! [`crate::camera`].

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceDiscoverySession, AVCaptureDeviceInput, AVCaptureDevicePosition,
    AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceTypeExternal, AVCaptureOutput, AVCaptureSession, AVCaptureSessionPreset1280x720,
    AVCaptureVideoDataOutput, AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeVideo,
};
use objc2_core_media::CMVideoFormatDescriptionGetDimensions;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{CMSampleBuffer, CMTime, kCMTimeInvalid};
use objc2_core_video::{
    CVImageBuffer, CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferGetWidthOfPlane, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferPool, CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey, kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelBufferWidthKey, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, kVTCompressionPropertyKey_AverageBitRate, kVTCompressionPropertyKey_ExpectedFrameRate,
    kVTEncodeFrameOptionKey_ForceKeyFrame,
};

use crate::camera::{self, PreviewSlot};
use crate::effects;
use crate::decode::{Frame, surface_attributes};
use crate::screen::{CaptureStats, SendBox, configure_h264, create_session, dictionary, not_sync, parameter_sets, set_property};
use crate::camera::Controls;
use crate::share::{self, Encoded};

/// `PARLEY_DEBUG_CAMERA=synthetic` swaps every camera for the moving test pattern.
pub const SYNTHETIC_ENV: &str = "PARLEY_DEBUG_CAMERA";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// `AVCaptureDevice.uniqueID`, what Settings saves.
    pub id: String,
    pub name: String,
}

/// What a camera-on captures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A camera by `uniqueID`, or the system default (`None`, or a saved one that is gone).
    Device(Option<String>),
    Synthetic,
}

impl Source {
    /// The saved camera, unless the synthetic source is asked for.
    pub fn pick(saved: Option<&str>) -> Self {
        if std::env::var(SYNTHETIC_ENV).is_ok_and(|v| v == "synthetic") { Source::Synthetic } else { Source::Device(saved.map(str::to_string)) }
    }
}

fn video() -> &'static NSString {
    unsafe { AVMediaTypeVideo }.expect("AVMediaTypeVideo")
}

/// Built-in and external (USB, Continuity) cameras.
pub fn devices() -> Vec<Device> {
    unsafe {
        let types = NSArray::from_slice(&[AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceTypeExternal]);
        let found = AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(&types, Some(video()), AVCaptureDevicePosition::Unspecified);
        found.devices().iter().map(|d| Device { id: d.uniqueID().to_string(), name: d.localizedName().to_string() }).collect()
    }
}

/// Camera permission (TCC): granted now, asking once with the system prompt if never asked.
fn permission() -> Result<(), String> {
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(video()) } {
        AVAuthorizationStatus::Authorized => Ok(()),
        AVAuthorizationStatus::NotDetermined => {
            let (tx, rx) = std::sync::mpsc::channel();
            let block = RcBlock::new(move |granted: Bool| {
                let _ = tx.send(granted.as_bool());
            });
            unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(video(), &block) };
            match rx.recv_timeout(Duration::from_secs(60)) {
                Ok(true) => Ok(()),
                _ => Err("Camera permission was not granted".into()),
            }
        }
        _ => Err("Camera permission is not granted".into()),
    }
}

struct State {
    session: Option<CFRetained<VTCompressionSession>>,
    size: (u32, u32),
    last_encode: Option<Instant>,
    mirror: Option<Mirror>,
    /// The effects' state and the buffers they write (only while one is on).
    effects: effects::Processor,
    processed: Option<Mirror>,
    bitrate: u32,
    fps: u32,
    /// The frame rate and bitrate last logged.
    logged: (u32, u32),
}

struct Shared {
    state: Mutex<SendBox<State>>,
    controls: Arc<Controls>,
    out: share::FrameTx,
    start: Instant,
    stats: Arc<CaptureStats>,
    preview: PreviewSlot,
}

define_class!(
    // AVFoundation's sample buffer delegate for one camera-on; frames arrive on its queue.
    #[unsafe(super(NSObject))]
    #[name = "ParleyCameraOutput"]
    #[ivars = Arc<Shared>]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Output {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(&self, _output: &AVCaptureOutput, sample: &CMSampleBuffer, _connection: &AVCaptureConnection) {
            if let Some(buffer) = unsafe { sample.image_buffer() } {
                self.ivars().on_frame(&buffer);
            }
        }
    }
);

impl Output {
    fn new(shared: Arc<Shared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(shared);
        unsafe { msg_send![super(this), init] }
    }
}

impl Shared {
    fn on_frame(&self, buffer: &CVImageBuffer) {
        self.stats.complete.fetch_add(1, Ordering::Relaxed);
        let now = Instant::now();
        let mut st = self.state.lock().unwrap();
        let st = &mut st.0;
        // Effects go into a copy that both the preview and the encoder use; off, nothing is copied.
        let fx = effects::current();
        let processed = if fx.any() {
            with_effects(&mut st.effects, &mut st.processed, &fx, buffer)
        } else {
            st.processed = None;
            None
        };
        let buffer: &CVImageBuffer = processed.as_ref().map_or(buffer, |f| &f.0);
        // The UI takes each preview; until it has, copying a newer one is wasted (minimized).
        if self.preview.lock().unwrap().is_none() {
            let p = mirrored(&mut st.mirror, buffer, fx.mirror);
            *self.preview.lock().unwrap() = p;
        }
        // Nobody watches yet: the MP asks before it forwards anything (and so does the web
        // client before it encodes).
        let max_fs = self.controls.max_fs.load(Ordering::Relaxed);
        let rate = &self.controls.rate;
        let fps = rate.fps.load(Ordering::Relaxed).clamp(share::MIN_FPS, camera::MAX_FPS);
        let keyframe = rate.keyframe.load(Ordering::Relaxed);
        if max_fs == 0 || !camera::frame_due(st.last_encode.map(|t| now - t), fps, keyframe) {
            return;
        }
        // The camera's real size (the preset is a wish), scaled down to what the MP asked for.
        let size = camera::size_for(max_fs, CVPixelBufferGetWidth(buffer) as u32, CVPixelBufferGetHeight(buffer) as u32);
        if st.session.is_none() || st.size != size {
            // A new session starts with a keyframe.
            if let Some(old) = st.session.take() {
                unsafe { old.invalidate() };
            }
            match create_session(size.0, size.1, Some(encoded), self as *const Shared as *mut c_void) {
                Ok(s) => {
                    configure_h264(&s);
                    (st.session, st.size, st.bitrate, st.fps, st.logged) = (Some(s), size, 0, 0, (0, 0));
                }
                Err(e) => {
                    self.stats.encode_errors.fetch_add(1, Ordering::Relaxed);
                    log::warn!("camera: {e}");
                    return;
                }
            }
        }
        let Some(session) = st.session.clone() else { return };
        let bitrate = rate.bitrate.load(Ordering::Relaxed);
        if bitrate != st.bitrate {
            st.bitrate = bitrate;
            set_property(&session, unsafe { kVTCompressionPropertyKey_AverageBitRate }, &CFNumber::new_i32(bitrate as i32));
        }
        if fps != st.fps {
            st.fps = fps;
            set_property(&session, unsafe { kVTCompressionPropertyKey_ExpectedFrameRate }, &CFNumber::new_i32(fps as i32));
        }
        // What we send, each time the frame rate or the bitrate (by a quarter) changes.
        if (fps, bitrate) != st.logged && (fps != st.logged.0 || bitrate.abs_diff(st.logged.1) * 4 > st.logged.1) {
            st.logged = (fps, bitrate);
            let (w, h) = st.size;
            log::info!("camera: encoding {w}x{h} H.264 Constrained Baseline at {fps} fps, {} kbit/s (max-fs {max_fs})", bitrate / 1000);
        }
        let force = rate.keyframe.swap(false, Ordering::Relaxed);
        let props = force.then(|| dictionary(&[(unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame }, CFBoolean::new(true))]));
        let pts = unsafe { CMTime::new((now - self.start).as_micros() as i64, 1_000_000) };
        let status = unsafe { session.encode_frame(buffer, pts, kCMTimeInvalid, props.as_deref().map(|d| d.as_opaque()), null_mut(), null_mut()) };
        if status != 0 {
            self.stats.encode_errors.fetch_add(1, Ordering::Relaxed);
            log::debug!("camera: encode_frame {status}");
        }
        st.last_encode = Some(now);
    }
}

/// The self-preview's buffers: IOSurfaces the size of the capture, reused once the UI drops them.
struct Mirror {
    pool: CFRetained<CVPixelBufferPool>,
    size: (u32, u32),
    format: u32,
}

/// One plane of pixels, for vImage.
#[repr(C)]
struct VImageBuffer {
    data: *mut c_void,
    height: usize,
    width: usize,
    row_bytes: usize,
}

#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    fn vImageHorizontalReflect_Planar8(src: &VImageBuffer, dest: &VImageBuffer, flags: u32) -> isize;
    fn vImageHorizontalReflect_Planar16U(src: &VImageBuffer, dest: &VImageBuffer, flags: u32) -> isize;
}

/// A buffer the size of `buffer` from `pool` (made again for a new size or pixel format):
/// IOSurfaces gpui and VideoToolbox take as they are.
fn pooled(pool: &mut Option<Mirror>, buffer: &CVImageBuffer, format: u32) -> Option<Frame> {
    let size = (CVPixelBufferGetWidth(buffer) as u32, CVPixelBufferGetHeight(buffer) as u32);
    if pool.as_ref().is_none_or(|m| (m.size, m.format) != (size, format)) {
        let (w, h, f) = (CFNumber::new_i32(size.0 as i32), CFNumber::new_i32(size.1 as i32), CFNumber::new_i32(format as i32));
        let attrs = surface_attributes(&[(unsafe { kCVPixelBufferWidthKey }, &w), (unsafe { kCVPixelBufferHeightKey }, &h), (unsafe { kCVPixelBufferPixelFormatTypeKey }, &f)]);
        let mut raw: *mut CVPixelBufferPool = null_mut();
        let status = unsafe { CVPixelBufferPool::create(None, None, Some(attrs.as_opaque()), NonNull::from(&mut raw)) };
        *pool = NonNull::new(raw).filter(|_| status == 0).map(|p| Mirror { pool: unsafe { CFRetained::from_raw(p) }, size, format });
    }
    let mut out: *mut CVPixelBuffer = null_mut();
    let status = unsafe { CVPixelBufferPool::create_pixel_buffer(None, &pool.as_ref()?.pool, NonNull::from(&mut out)) };
    Some(Frame(unsafe { CFRetained::from_raw(NonNull::new(out).filter(|_| status == 0)?) }))
}

/// `buffer` with the camera effects applied ([`effects::Processor`]), in a buffer of the same
/// format; `None` if it can't be read or written (the frame then goes as captured).
fn with_effects(processor: &mut effects::Processor, pool: &mut Option<Mirror>, fx: &effects::Effects, buffer: &CVImageBuffer) -> Option<Frame> {
    let format = CVPixelBufferGetPixelFormatType(buffer);
    let full_range = match format {
        f if f == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange => true,
        f if f == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange => false,
        _ => return None,
    };
    let out = pooled(pool, buffer, format)?;
    unsafe {
        if CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return None;
        }
        let ok = CVPixelBufferLockBaseAddress(&out.0, CVPixelBufferLockFlags(0)) == 0;
        let plane = |b: &CVPixelBuffer, i| (CVPixelBufferGetBaseAddressOfPlane(b, i) as *mut u8, CVPixelBufferGetBytesPerRowOfPlane(b, i), CVPixelBufferGetHeightOfPlane(b, i));
        let (sy, suv, dy, duv) = (plane(buffer, 0), plane(buffer, 1), plane(&out.0, 0), plane(&out.0, 1));
        let ok = ok && [sy, suv, dy, duv].iter().all(|p| !p.0.is_null());
        if ok {
            let src = effects::Planes {
                y: std::slice::from_raw_parts(sy.0, sy.1 * sy.2),
                y_stride: sy.1,
                uv: std::slice::from_raw_parts(suv.0, suv.1 * suv.2),
                uv_stride: suv.1,
                width: CVPixelBufferGetWidth(buffer),
                height: CVPixelBufferGetHeight(buffer),
                full_range,
            };
            let mut dst = effects::PlanesMut { y: std::slice::from_raw_parts_mut(dy.0, dy.1 * dy.2), y_stride: dy.1, uv: std::slice::from_raw_parts_mut(duv.0, duv.1 * duv.2), uv_stride: duv.1 };
            processor.process(fx, &src, &mut dst);
        }
        CVPixelBufferUnlockBaseAddress(&out.0, CVPixelBufferLockFlags(0));
        CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
        ok.then_some(out)
    }
}

/// A copy of an NV12 frame for the self view, full size, in a full-range IOSurface gpui draws
/// without a conversion, mirrored (`flip`, Teams' default) or not. vImage reflects the luma
/// plane by bytes and the interleaved chroma plane by 16-bit pairs, so Cb and Cr stay together.
fn mirrored(mirror: &mut Option<Mirror>, buffer: &CVImageBuffer, flip: bool) -> Option<Frame> {
    let out = pooled(mirror, buffer, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)?;
    unsafe {
        if CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return None;
        }
        let ok = CVPixelBufferLockBaseAddress(&out.0, CVPixelBufferLockFlags(0)) == 0;
        let plane = |b: &CVPixelBuffer, i| VImageBuffer {
            data: CVPixelBufferGetBaseAddressOfPlane(b, i),
            height: CVPixelBufferGetHeightOfPlane(b, i),
            width: CVPixelBufferGetWidthOfPlane(b, i),
            row_bytes: CVPixelBufferGetBytesPerRowOfPlane(b, i),
        };
        let (src, dst) = ([plane(buffer, 0), plane(buffer, 1)], [plane(&out.0, 0), plane(&out.0, 1)]);
        let ok = ok
            && src.iter().chain(&dst).all(|p| !p.data.is_null())
            && if flip {
                vImageHorizontalReflect_Planar8(&src[0], &dst[0], 0) == 0 && vImageHorizontalReflect_Planar16U(&src[1], &dst[1], 0) == 0
            } else {
                src.iter().zip(&dst).all(|(s, d)| copy_plane(s, d))
            };
        CVPixelBufferUnlockBaseAddress(&out.0, CVPixelBufferLockFlags(0));
        CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
        ok.then_some(out)
    }
}

/// Copies the plane's rows (strides may differ).
unsafe fn copy_plane(src: &VImageBuffer, dst: &VImageBuffer) -> bool {
    let row = src.row_bytes.min(dst.row_bytes);
    for r in 0..src.height.min(dst.height) {
        unsafe { std::ptr::copy_nonoverlapping((src.data as *const u8).add(r * src.row_bytes), (dst.data as *mut u8).add(r * dst.row_bytes), row) };
    }
    true
}

/// VideoToolbox's output callback: AVCC with SPS and PPS in front of keyframes, as the share.
unsafe extern "C-unwind" fn encoded(refcon: *mut c_void, _frame: *mut c_void, status: i32, flags: VTEncodeInfoFlags, sample: *mut CMSampleBuffer) {
    // SAFETY: `refcon` is the `Shared` the session was created with; it outlives the session.
    let shared = unsafe { &*(refcon as *const Shared) };
    let Some(sample) = unsafe { sample.as_ref() }.filter(|_| status == 0 && !flags.contains(VTEncodeInfoFlags::FrameDropped)) else {
        let counter = if status == 0 { &shared.stats.dropped } else { &shared.stats.encode_errors };
        counter.fetch_add(1, Ordering::Relaxed);
        return;
    };
    let keyframe = !not_sync(sample);
    let mut data = Vec::new();
    if keyframe {
        for set in unsafe { sample.format_description() }.map(|f| parameter_sets(&f)).unwrap_or_default() {
            data.extend_from_slice(&(set.len() as u32).to_be_bytes());
            data.extend_from_slice(&set);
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
    shared.stats.encoded.fetch_add(1, Ordering::Relaxed);
    shared.stats.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
    shared.stats.keyframes.fetch_add(keyframe as u64, Ordering::Relaxed);
    shared.out.send(Encoded { data, keyframe, at: shared.start + Duration::from_micros(pts.value.max(0) as u64) });
}

/// The synthetic camera: a 30 fps thread writing [`camera::synthetic_frame`] into NV12 buffers
/// from a pool (VideoToolbox may still hold the previous ones; a new IOSurface per frame cost
/// more than the pattern).
fn synthetic(shared: Arc<Shared>, quit: Arc<AtomicBool>) {
    let (w, h) = camera::SIZE;
    let (cw, ch, format) = (CFNumber::new_i32(w as i32), CFNumber::new_i32(h as i32), CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as i32));
    let attrs: CFRetained<CFDictionary<CFString, CFType>> = dictionary(&[
        (unsafe { kCVPixelBufferIOSurfacePropertiesKey }, &CFDictionary::<CFString, CFType>::empty()),
        (unsafe { kCVPixelBufferWidthKey }, &cw),
        (unsafe { kCVPixelBufferHeightKey }, &ch),
        (unsafe { kCVPixelBufferPixelFormatTypeKey }, &format),
    ]);
    let mut pool: *mut CVPixelBufferPool = null_mut();
    let status = unsafe { CVPixelBufferPool::create(None, None, Some(attrs.as_opaque()), NonNull::from(&mut pool)) };
    let Some(pool) = NonNull::new(pool).filter(|_| status == 0).map(|p| unsafe { CFRetained::from_raw(p) }) else {
        log::warn!("camera: synthetic pool: {status}");
        return;
    };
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
                    let y = std::slice::from_raw_parts_mut(y, ys * h as usize);
                    let uv = std::slice::from_raw_parts_mut(uv, uvs * h as usize / 2);
                    camera::synthetic_frame(n, y, ys, uv, uvs, w, h);
                    CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags(0));
                    shared.on_frame(&buffer);
                }
            }
        }
        let next = started + Duration::from_secs(1) * (n as u32 + 1) / camera::MAX_FPS;
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

/// Switches `device` to its best format for us ([`camera::pick_format`]) at 30 fps at most,
/// and says which it is. The longest frame duration stays the camera's, so it may slow down
/// in a dark room to keep the picture bright. Call between adding it to a session and
/// committing the configuration (a preset set later would undo it).
unsafe fn best_format(device: &AVCaptureDevice) -> String {
    unsafe {
        let formats = device.formats();
        let list: Vec<(u32, u32, f64)> = formats
            .iter()
            .map(|f| {
                let d = CMVideoFormatDescriptionGetDimensions(&f.formatDescription());
                let fps = f.videoSupportedFrameRateRanges().iter().map(|r| r.maxFrameRate()).fold(0.0, f64::max);
                (d.width as u32, d.height as u32, fps)
            })
            .collect();
        let Some(i) = camera::pick_format(&list) else { return "no formats".into() };
        let (w, h, fps) = list[i];
        if let Err(e) = device.lockForConfiguration() {
            return format!("the preset (cannot pick {w}x{h}: {})", e.localizedDescription());
        }
        let format = formats.objectAtIndex(i);
        device.setActiveFormat(&format);
        // 30 fps if the format's ranges allow it (outside them AVFoundation throws), else its fastest.
        let ranges = format.videoSupportedFrameRateRanges();
        let fastest = ranges.iter().max_by(|a, b| a.maxFrameRate().total_cmp(&b.maxFrameRate()));
        let thirty = ranges.iter().any(|r| r.minFrameRate() <= camera::MAX_FPS as f64 && camera::MAX_FPS as f64 <= r.maxFrameRate());
        let rate = if thirty { CMTime::new(1, camera::MAX_FPS as i32) } else { fastest.map_or(CMTime::new(1, camera::MAX_FPS as i32), |r| r.minFrameDuration()) };
        device.setActiveVideoMinFrameDuration(rate);
        device.unlockForConfiguration();
        format!("{w}x{h} up to {:.0} fps", fps.min(camera::MAX_FPS as f64))
    }
}

/// A running camera: the AVFoundation session (or the synthetic thread) and the encoder.
pub struct Capture {
    shared: Arc<Shared>,
    session: Option<SendBox<(Retained<AVCaptureSession>, Retained<Output>)>>,
    synthetic: Option<(JoinHandle<()>, Arc<AtomicBool>)>,
}

impl Capture {
    pub fn start(source: &Source, controls: Arc<Controls>, out: share::FrameTx, preview: PreviewSlot) -> Result<Capture, String> {
        let shared = Arc::new(Shared {
            state: Mutex::new(SendBox(State { session: None, size: (0, 0), last_encode: None, mirror: None, effects: Default::default(), processed: None, bitrate: 0, fps: 0, logged: (0, 0) })),
            controls,
            out,
            start: Instant::now(),
            stats: Arc::default(),
            preview,
        });
        let id = match source {
            Source::Synthetic => {
                let quit = Arc::new(AtomicBool::new(false));
                let thread = std::thread::Builder::new()
                    .name("camera-synthetic".into())
                    .spawn({
                        let (shared, quit) = (shared.clone(), quit.clone());
                        move || synthetic(shared, quit)
                    })
                    .map_err(|e| e.to_string())?;
                log::info!("camera: synthetic {}x{} at {} fps", camera::SIZE.0, camera::SIZE.1, camera::MAX_FPS);
                return Ok(Capture { shared, session: None, synthetic: Some((thread, quit)) });
            }
            Source::Device(id) => id,
        };
        permission()?;
        let device = unsafe {
            id.as_deref().and_then(|id| AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id))).or_else(|| AVCaptureDevice::defaultDeviceWithMediaType(video()))
        }
        .ok_or("no camera found")?;
        let name = unsafe { device.localizedName() }.to_string();
        let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }.map_err(|e| format!("{name}: {}", e.localizedDescription()))?;
        let session = unsafe { AVCaptureSession::new() };
        let output = unsafe { AVCaptureVideoDataOutput::new() };
        let delegate = Output::new(shared.clone());
        let mode = unsafe {
            session.beginConfiguration();
            if session.canSetSessionPreset(AVCaptureSessionPreset1280x720) {
                session.setSessionPreset(AVCaptureSessionPreset1280x720);
            }
            if !session.canAddInput(&input) {
                return Err(format!("{name} cannot be used"));
            }
            session.addInput(&input);
            // NV12, full range: what the encoder takes without a conversion, and what gpui draws.
            let key: &NSString = &*(kCVPixelBufferPixelFormatTypeKey as *const CFString as *const NSString);
            let pixels = NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
            output.setVideoSettings(Some(&NSDictionary::from_slices(&[key], &[&*pixels as &objc2::runtime::AnyObject])));
            output.setAlwaysDiscardsLateVideoFrames(true);
            let queue = dispatch2::DispatchQueue::new("parley.camera", None);
            output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*delegate)), Some(&queue));
            if !session.canAddOutput(&output) {
                return Err(format!("{name}: no video output"));
            }
            session.addOutput(&output);
            // The camera's best format replaces the preset (which tops out at 720p).
            let mode = best_format(&device);
            session.commitConfiguration();
            session.startRunning();
            mode
        };
        log::info!("camera: capturing {name}, {mode}");
        Ok(Capture { shared, session: Some(SendBox((session, delegate))), synthetic: None })
    }

    pub fn stats(&self) -> &CaptureStats {
        &self.shared.stats
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some((thread, quit)) = self.synthetic.take() {
            quit.store(true, Ordering::Relaxed);
            let _ = thread.join();
        }
        if let Some(SendBox((session, _delegate))) = self.session.take() {
            // Synchronous: no frame arrives afterwards and the camera's light goes out.
            unsafe { session.stopRunning() };
        }
        let session = self.shared.state.lock().unwrap().0.session.take();
        if let Some(session) = session {
            unsafe {
                session.complete_frames(kCMTimeInvalid);
                session.invalidate();
            }
        }
        *self.shared.preview.lock().unwrap() = None;
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// The planes of an NV12 buffer as (luma rows, chroma rows), `w` bytes per row.
    fn planes(f: &Frame) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        let (w, h) = f.size();
        unsafe {
            CVPixelBufferLockBaseAddress(&f.0, CVPixelBufferLockFlags::ReadOnly);
            let rows = |i, n| {
                let (base, stride) = (CVPixelBufferGetBaseAddressOfPlane(&f.0, i) as *const u8, CVPixelBufferGetBytesPerRowOfPlane(&f.0, i));
                (0..n).map(|r| std::slice::from_raw_parts(base.add(r * stride), w as usize).to_vec()).collect::<Vec<_>>()
            };
            let p = (rows(0, h as usize), rows(1, h as usize / 2));
            CVPixelBufferUnlockBaseAddress(&f.0, CVPixelBufferLockFlags::ReadOnly);
            p
        }
    }

    #[test]
    fn preview_is_mirrored_with_chroma_pairs_kept() {
        let (w, h) = (8u32, 4u32);
        let src = Frame::blank(w, h).unwrap();
        unsafe {
            CVPixelBufferLockBaseAddress(&src.0, CVPixelBufferLockFlags(0));
            for (i, rows) in [(0, h), (1, h / 2)] {
                let (base, stride) = (CVPixelBufferGetBaseAddressOfPlane(&src.0, i) as *mut u8, CVPixelBufferGetBytesPerRowOfPlane(&src.0, i));
                for r in 0..rows as usize {
                    // Luma 0..8 per row; chroma Cb = 10 + pair, Cr = 20 + pair.
                    let row = std::slice::from_raw_parts_mut(base.add(r * stride), w as usize);
                    for (x, v) in row.iter_mut().enumerate() {
                        *v = if i == 0 { x as u8 } else { (10 + 10 * (x % 2) + x / 2) as u8 };
                    }
                }
            }
            CVPixelBufferUnlockBaseAddress(&src.0, CVPixelBufferLockFlags(0));
        }
        let mut mirror = None;
        let out = mirrored(&mut mirror, &src.0, true).unwrap();
        assert_eq!(out.size(), (w, h), "full size");
        let (y, uv) = planes(&out);
        assert_eq!(y[3], vec![7, 6, 5, 4, 3, 2, 1, 0]);
        assert_eq!(uv[1], vec![13, 23, 12, 22, 11, 21, 10, 20], "Cb before Cr, pairs reversed");
        // The pool is kept for the next frame of the same size.
        assert!(mirrored(&mut mirror, &src.0, true).is_some());
        let (y, uv) = planes(&mirrored(&mut mirror, &src.0, false).unwrap());
        assert_eq!((y[3][0], uv[1][0]), (0, 10), "unmirrored: a plain copy");
        assert_eq!(mirror.as_ref().map(|m| m.size), Some((w, h)));
    }
}

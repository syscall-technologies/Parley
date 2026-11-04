//! Our camera on macOS: AVFoundation captures one camera at 1280×720 NV12 (or the synthetic
//! pattern of [`camera::synthetic_frame`] for automated runs), VideoToolbox encodes it with the
//! share's H.264 settings ([`screen::configure_h264`]) at the size the MP asked for (it scales
//! on the way in), and every ~66 ms a small mirrored BGRA copy goes to the self-preview. Dropping the [`Capture`] stops the session, so the camera's
//! light goes out. The rate policy is [`crate::camera`].

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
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
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{CMSampleBuffer, CMTime, kCMTimeInvalid};
use objc2_core_video::{
    CVImageBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, kVTCompressionPropertyKey_AverageBitRate, kVTCompressionPropertyKey_ExpectedFrameRate,
    kVTEncodeFrameOptionKey_ForceKeyFrame,
};

use crate::camera::{self, PREVIEW_EVERY, PREVIEW_SIZE, Preview, PreviewSlot};
use crate::screen::{CaptureStats, SendBox, configure_h264, create_session, dictionary, not_sync, parameter_sets, set_property};
use crate::camera::Controls;
use crate::share::{self, Encoded};

/// `MSTEAMS_DEBUG_CAMERA=synthetic` swaps every camera for the moving test pattern.
pub const SYNTHETIC_ENV: &str = "MSTEAMS_DEBUG_CAMERA";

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
    last_preview: Option<Instant>,
    previews: u64,
    bitrate: u32,
    fps: u32,
}

struct Shared {
    state: Mutex<SendBox<State>>,
    controls: Arc<Controls>,
    out: Sender<Encoded>,
    start: Instant,
    stats: Arc<CaptureStats>,
    preview: PreviewSlot,
}

define_class!(
    // AVFoundation's sample buffer delegate for one camera-on; frames arrive on its queue.
    #[unsafe(super(NSObject))]
    #[name = "MsteamsCameraOutput"]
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
        if st.last_preview.is_none_or(|t| now - t >= PREVIEW_EVERY) {
            st.last_preview = Some(now);
            st.previews += 1;
            if let Some(p) = preview(buffer, st.previews) {
                *self.preview.lock().unwrap() = Some(p);
            }
        }
        // Nobody watches yet: the MP asks before it forwards anything (and so does the web
        // client before it encodes).
        let max_fs = self.controls.max_fs.load(Ordering::Relaxed);
        let rate = &self.controls.rate;
        let fps = rate.fps.load(Ordering::Relaxed).clamp(share::MIN_FPS, camera::MAX_FPS);
        let keyframe = rate.keyframe.load(Ordering::Relaxed);
        if max_fs == 0 || !share::frame_due(st.last_encode.map(|t| now - t), true, fps, keyframe) {
            return;
        }
        // The camera's real size (the preset is a wish), scaled down to what the MP asked for.
        let size = camera::size_for(max_fs, CVPixelBufferGetWidth(buffer) as u32, CVPixelBufferGetHeight(buffer) as u32);
        if st.session.is_none() || st.size != size {
            // A new session starts with a keyframe.
            if let Some(old) = st.session.take() {
                unsafe { old.invalidate() };
            }
            log::info!("camera: encoding {}x{} (max-fs {max_fs})", size.0, size.1);
            match create_session(size.0, size.1, Some(encoded), self as *const Shared as *mut c_void) {
                Ok(s) => {
                    configure_h264(&s);
                    (st.session, st.size, st.bitrate, st.fps) = (Some(s), size, 0, 0);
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

/// The mirrored self-preview of an NV12 frame, fitted into [`PREVIEW_SIZE`].
fn preview(buffer: &CVImageBuffer, serial: u64) -> Option<Preview> {
    unsafe {
        if CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return None;
        }
        let (w, h) = (CVPixelBufferGetWidth(buffer) as u32, CVPixelBufferGetHeight(buffer) as u32);
        let (y, uv) = (CVPixelBufferGetBaseAddressOfPlane(buffer, 0) as *const u8, CVPixelBufferGetBaseAddressOfPlane(buffer, 1) as *const u8);
        let p = (!y.is_null() && !uv.is_null()).then(|| {
            let (ys, uvs) = (CVPixelBufferGetBytesPerRowOfPlane(buffer, 0), CVPixelBufferGetBytesPerRowOfPlane(buffer, 1));
            let y = std::slice::from_raw_parts(y, ys * CVPixelBufferGetHeightOfPlane(buffer, 0));
            let uv = std::slice::from_raw_parts(uv, uvs * CVPixelBufferGetHeightOfPlane(buffer, 1));
            let (pw, ph) = share::fit(w, h, PREVIEW_SIZE.0, PREVIEW_SIZE.1);
            Preview { width: pw, height: ph, bgra: camera::preview_bgra(y, ys, uv, uvs, w, h, pw, ph), serial }
        });
        CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
        p
    }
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
    let _ = shared.out.send(Encoded { data, keyframe, at: shared.start + Duration::from_micros(pts.value.max(0) as u64) });
}

/// The synthetic camera: a 30 fps thread writing [`camera::synthetic_frame`] into fresh NV12
/// buffers (VideoToolbox may still hold the previous ones).
fn synthetic(shared: Arc<Shared>, quit: Arc<AtomicBool>) {
    let (w, h) = camera::SIZE;
    let attrs: CFRetained<CFDictionary<CFString, CFType>> = dictionary(&[(unsafe { kCVPixelBufferIOSurfacePropertiesKey }, &CFDictionary::<CFString, CFType>::empty())]);
    let started = Instant::now();
    for n in 0u64.. {
        if quit.load(Ordering::Relaxed) {
            break;
        }
        let mut buffer: *mut CVImageBuffer = null_mut();
        let status = unsafe {
            CVPixelBufferCreate(None, w as usize, h as usize, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, Some(attrs.as_opaque()), NonNull::from(&mut buffer))
        };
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

/// A running camera: the AVFoundation session (or the synthetic thread) and the encoder.
pub struct Capture {
    shared: Arc<Shared>,
    session: Option<SendBox<(Retained<AVCaptureSession>, Retained<Output>)>>,
    synthetic: Option<(JoinHandle<()>, Arc<AtomicBool>)>,
}

impl Capture {
    pub fn start(source: &Source, controls: Arc<Controls>, out: Sender<Encoded>, preview: PreviewSlot) -> Result<Capture, String> {
        let shared = Arc::new(Shared {
            state: Mutex::new(SendBox(State { session: None, size: (0, 0), last_encode: None, last_preview: None, previews: 0, bitrate: 0, fps: 0 })),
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
        unsafe {
            session.beginConfiguration();
            if session.canSetSessionPreset(AVCaptureSessionPreset1280x720) {
                session.setSessionPreset(AVCaptureSessionPreset1280x720);
            }
            if !session.canAddInput(&input) {
                return Err(format!("{name} cannot be used"));
            }
            session.addInput(&input);
            // NV12, limited range: what the encoder takes without a conversion.
            let key: &NSString = &*(kCVPixelBufferPixelFormatTypeKey as *const CFString as *const NSString);
            let format = NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            output.setVideoSettings(Some(&NSDictionary::from_slices(&[key], &[&*format as &objc2::runtime::AnyObject])));
            output.setAlwaysDiscardsLateVideoFrames(true);
            let queue = dispatch2::DispatchQueue::new("msteams.camera", None);
            output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*delegate)), Some(&queue));
            if !session.canAddOutput(&output) {
                return Err(format!("{name}: no video output"));
            }
            session.addOutput(&output);
            session.commitConfiguration();
            session.startRunning();
        }
        log::info!("camera: capturing {name}");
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


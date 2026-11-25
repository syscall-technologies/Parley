//! H.264 decode on macOS with VideoToolbox (hardware), for received video (docs/calling.md
//! §16). Access units come from [`crate::depacketize`]; frames come out as IOSurface-backed
//! full-range NV12 `CVPixelBuffer`s, the format gpui's `surface()` element draws with Metal,
//! so a frame reaches the screen without a copy or a CPU conversion. The session is made
//! from the stream's SPS/PPS and made again when they change (a new resolution).

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::Mutex;

use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, kCFAllocatorNull};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo, CMTime,
    CMVideoFormatDescriptionCreateFromH264ParameterSets, CMVideoFormatDescriptionGetDimensions, kCMTimeInvalid,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
};
use objc2_video_toolbox::{VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionOutputCallbackRecord, VTDecompressionSession};

use crate::depacketize::AccessUnit;

const NAL_SPS: u8 = 7;
const NAL_PPS: u8 = 8;

/// A decoded picture: full-range NV12, IOSurface-backed (gpui `surface()` draws it as is).
#[derive(Clone)]
pub struct Frame(pub CFRetained<CVPixelBuffer>);

// SAFETY: CoreVideo buffers are reference counted thread-safely; we never write to one after
// the decoder hands it out.
unsafe impl Send for Frame {}
unsafe impl Sync for Frame {}

impl Frame {
    /// A black frame of this size (tests).
    pub fn blank(width: u32, height: u32) -> Option<Frame> {
        let mut buffer: *mut CVPixelBuffer = null_mut();
        let attrs = surface_attributes(&[]);
        let status = unsafe { CVPixelBufferCreate(None, width as usize, height as usize, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, Some(attrs.as_opaque()), NonNull::from(&mut buffer)) };
        NonNull::new(buffer).filter(|_| status == 0).map(|b| Frame(unsafe { CFRetained::from_raw(b) }))
    }

    pub fn size(&self) -> (u32, u32) {
        (CVPixelBufferGetWidth(&self.0) as u32, CVPixelBufferGetHeight(&self.0) as u32)
    }

    /// The luma plane as a binary PGM (P5), for checking a picture offline (probe).
    pub fn luma_pgm(&self) -> Vec<u8> {
        let (w, h) = self.size();
        let mut out = format!("P5\n{w} {h}\n255\n").into_bytes();
        unsafe {
            CVPixelBufferLockBaseAddress(&self.0, CVPixelBufferLockFlags::ReadOnly);
            let base = CVPixelBufferGetBaseAddressOfPlane(&self.0, 0) as *const u8;
            let stride = CVPixelBufferGetBytesPerRowOfPlane(&self.0, 0);
            if !base.is_null() {
                for y in 0..h as usize {
                    out.extend_from_slice(std::slice::from_raw_parts(base.add(y * stride), w as usize));
                }
            }
            CVPixelBufferUnlockBaseAddress(&self.0, CVPixelBufferLockFlags::ReadOnly);
        }
        out
    }
}

/// Pixel buffer attributes for frames gpui draws: full-range NV12 in IOSurfaces Metal can
/// sample, what its surface shader wants; `extra` adds e.g. a size.
pub(crate) fn surface_attributes(extra: &[(&CFString, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let pixel_format = CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange as i32);
    let iosurface: CFRetained<CFDictionary<CFString, CFType>> = CFDictionary::from_slices(&[], &[]);
    let mut pairs = vec![
        (unsafe { kCVPixelBufferPixelFormatTypeKey }, &*pixel_format as &CFType),
        (unsafe { kCVPixelBufferIOSurfacePropertiesKey }, &iosurface),
        (unsafe { kCVPixelBufferMetalCompatibilityKey }, CFBoolean::new(true)),
    ];
    // A pixel format in `extra` replaces the full-range default.
    pairs.retain(|(k, _)| !extra.iter().any(|(e, _)| e == k));
    pairs.extend_from_slice(extra);
    dictionary(&pairs)
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame({:?})", self.size())
    }
}

/// One stream's decoder.
pub struct Decoder {
    session: Option<CFRetained<VTDecompressionSession>>,
    format: Option<CFRetained<CMFormatDescription>>,
    /// The SPS and PPS the session was made with.
    params: (Vec<u8>, Vec<u8>),
    /// Where the output callback leaves the frame (boxed: its address is the refcon).
    out: Box<Mutex<Option<Frame>>>,
}

// SAFETY: the session is only used from the thread that owns the decoder.
unsafe impl Send for Decoder {}

impl Default for Decoder {
    fn default() -> Self {
        Self { session: None, format: None, params: (Vec::new(), Vec::new()), out: Box::new(Mutex::new(None)) }
    }
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Decodes one access unit; `Ok(None)` when the decoder gave no picture (no session yet:
    /// a P-frame before the first keyframe). An error means the stream needs a keyframe.
    pub fn decode(&mut self, au: &AccessUnit) -> Result<Option<Frame>, String> {
        let sps = au.nalus.iter().find(|n| n[0] & 0x1F == NAL_SPS);
        let pps = au.nalus.iter().find(|n| n[0] & 0x1F == NAL_PPS);
        if let (Some(sps), Some(pps)) = (sps, pps)
            && (self.session.is_none() || (sps.as_slice(), pps.as_slice()) != (self.params.0.as_slice(), self.params.1.as_slice()))
        {
            self.reset();
            self.create(sps, pps)?;
        }
        let (Some(session), Some(format)) = (&self.session, &self.format) else { return Ok(None) };
        // AVCC: every slice NAL with a 4-byte length; parameter sets live in the format.
        let mut data = Vec::with_capacity(au.nalus.iter().map(|n| n.len() + 4).sum());
        for n in au.nalus.iter().filter(|n| !matches!(n[0] & 0x1F, NAL_SPS | NAL_PPS)) {
            data.extend_from_slice(&(n.len() as u32).to_be_bytes());
            data.extend_from_slice(n);
        }
        if data.is_empty() {
            return Ok(None);
        }
        unsafe {
            // The block wraps `data` without copying (kCFAllocatorNull: never freed by CM);
            // decoding is synchronous, so `data` outlives it.
            let mut block: *mut CMBlockBuffer = null_mut();
            let status = CMBlockBuffer::create_with_memory_block(
                None,
                data.as_mut_ptr().cast(),
                data.len(),
                kCFAllocatorNull,
                std::ptr::null(),
                0,
                data.len(),
                0,
                NonNull::from(&mut block),
            );
            let block = NonNull::new(block).filter(|_| status == 0).ok_or(format!("CMBlockBufferCreateWithMemoryBlock: {status}"))?;
            let block = CFRetained::from_raw(block);
            let timing = CMSampleTimingInfo { duration: kCMTimeInvalid, presentationTimeStamp: CMTime::new(au.rtp_ts as i64, 90_000), decodeTimeStamp: kCMTimeInvalid };
            let size = data.len();
            let mut sample: *mut CMSampleBuffer = null_mut();
            let status = CMSampleBuffer::create_ready(None, Some(&block), Some(format), 1, 1, &timing, 1, &size, NonNull::from(&mut sample));
            let sample = NonNull::new(sample).filter(|_| status == 0).ok_or(format!("CMSampleBufferCreateReady: {status}"))?;
            let sample = CFRetained::from_raw(sample);
            let mut info = VTDecodeInfoFlags(0);
            let status = session.decode_frame(&sample, VTDecodeFrameFlags(0), null_mut(), &mut info);
            session.wait_for_asynchronous_frames();
            if status != 0 {
                return Err(format!("VTDecompressionSessionDecodeFrame: {status}"));
            }
        }
        Ok(self.out.lock().unwrap().take())
    }

    fn create(&mut self, sps: &[u8], pps: &[u8]) -> Result<(), String> {
        unsafe {
            let mut pointers = [NonNull::from(&sps[0]), NonNull::from(&pps[0])];
            let mut sizes = [sps.len(), pps.len()];
            let mut format: *const CMFormatDescription = std::ptr::null();
            let status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                2,
                NonNull::from(&mut pointers[0]),
                NonNull::from(&mut sizes[0]),
                4,
                NonNull::from(&mut format),
            );
            let format = NonNull::new(format as *mut CMFormatDescription)
                .filter(|_| status == 0)
                .ok_or(format!("CMVideoFormatDescriptionCreateFromH264ParameterSets: {status}"))?;
            let format = CFRetained::from_raw(format);
            let dims = CMVideoFormatDescriptionGetDimensions(&format);
            let attrs = surface_attributes(&[]);
            let callback = VTDecompressionOutputCallbackRecord {
                decompressionOutputCallback: Some(decoded),
                decompressionOutputRefCon: &*self.out as *const Mutex<Option<Frame>> as *mut c_void,
            };
            let mut session: *mut VTDecompressionSession = null_mut();
            let status = VTDecompressionSession::create(None, &format, None, Some(attrs.as_opaque()), &callback, NonNull::from(&mut session));
            let session = NonNull::new(session).filter(|_| status == 0).ok_or(format!("VTDecompressionSessionCreate: {status}"))?;
            log::info!("video: decoder {}x{}", dims.width, dims.height);
            self.session = Some(CFRetained::from_raw(session));
            self.format = Some(format);
            self.params = (sps.to_vec(), pps.to_vec());
        }
        Ok(())
    }

    fn reset(&mut self) {
        if let Some(s) = self.session.take() {
            unsafe { s.invalidate() };
        }
        self.format = None;
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.reset();
    }
}

fn dictionary(pairs: &[(&CFString, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let (keys, values): (Vec<&CFString>, Vec<&CFType>) = pairs.iter().copied().unzip();
    CFDictionary::from_slices(&keys, &values)
}

unsafe extern "C-unwind" fn decoded(
    refcon: *mut c_void,
    _frame: *mut c_void,
    status: i32,
    flags: VTDecodeInfoFlags,
    image: *mut CVImageBuffer,
    _pts: CMTime,
    _duration: CMTime,
) {
    // SAFETY: the refcon is the decoder's boxed slot, alive as long as the session.
    let out = unsafe { &*(refcon as *const Mutex<Option<Frame>>) };
    if status != 0 || flags.contains(VTDecodeInfoFlags::FrameDropped) {
        return;
    }
    if let Some(image) = NonNull::new(image) {
        // No unwrap: a panic here would unwind through VideoToolbox.
        *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(Frame(unsafe { CFRetained::retain(image) }));
    }
}

//! H.264 encode where there is no VideoToolbox (Linux): OpenH264 (BSD-2, built from source by
//! the `openh264` crate) in Constrained Baseline, real time, no periodic keyframes, like the
//! macOS settings (`screen::configure_h264`). It takes NV12 (the camera's frames after the
//! effects), scales it to the size the MP asked for and outputs AVCC with SPS/PPS in front of
//! keyframes, what the media thread packetizes. Also the pixel conversions the Linux capture
//! needs (YUYV, JPEG's YCbCr, the self view's BGRA). docs/calling.md §29.

use openh264::OpenH264API;
use openh264::encoder::{BitRate, Complexity, Encoder as OpenH264, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, Profile, RateControlMode, UsageType, VuiConfig};
use openh264::formats::YUVSlices;
use openh264_sys2::{ENCODER_OPTION_BITRATE, ENCODER_OPTION_FRAME_RATE, ENCODER_OPTION_MAX_BITRATE, SPATIAL_LAYER_ALL, TagBitrateInfo};

use crate::effects::{Planes, PlanesMut};

/// An owned NV12 frame: a luma plane and interleaved CbCr at half size, rows without padding.
#[derive(Clone, Default)]
pub struct Nv12 {
    pub width: usize,
    pub height: usize,
    pub y: Vec<u8>,
    pub uv: Vec<u8>,
    /// 0–255 (JPEG) rather than 16–235.
    pub full_range: bool,
}

impl Nv12 {
    /// A frame of this size (even), contents unset.
    pub fn new(width: usize, height: usize, full_range: bool) -> Self {
        let (width, height) = (width & !1, height & !1);
        Self { width, height, y: vec![0; width * height], uv: vec![128; width * height / 2], full_range }
    }

    pub fn planes(&self) -> Planes<'_> {
        Planes { y: &self.y, y_stride: self.width, uv: &self.uv, uv_stride: self.width, width: self.width, height: self.height, full_range: self.full_range }
    }

    pub fn planes_mut(&mut self) -> PlanesMut<'_> {
        PlanesMut { y: &mut self.y, y_stride: self.width, uv: &mut self.uv, uv_stride: self.width }
    }

    /// From packed YUYV 4:2:2 (webcams' raw format, studio range): chroma of each row pair averaged.
    pub fn from_yuyv(&mut self, src: &[u8], width: usize, height: usize) {
        if (self.width, self.height) != (width & !1, height & !1) {
            *self = Nv12::new(width, height, false);
        }
        let (w, h) = (self.width, self.height);
        if src.len() < width * height * 2 {
            return;
        }
        for row in 0..h {
            let s = &src[row * width * 2..][..w * 2];
            let y = &mut self.y[row * w..][..w];
            for (d, p) in y.iter_mut().zip(s.chunks_exact(2)) {
                *d = p[0];
            }
        }
        for row in 0..h / 2 {
            let (a, b) = (&src[2 * row * width * 2..][..w * 2], &src[(2 * row + 1) * width * 2..][..w * 2]);
            let uv = &mut self.uv[row * w..][..w];
            for ((d, pa), pb) in uv.chunks_exact_mut(2).zip(a.chunks_exact(4)).zip(b.chunks_exact(4)) {
                d[0] = ((pa[1] as u16 + pb[1] as u16 + 1) / 2) as u8;
                d[1] = ((pa[3] as u16 + pb[3] as u16 + 1) / 2) as u8;
            }
        }
        self.full_range = false;
    }

    /// From interleaved YCbCr 4:4:4 (a decoded JPEG, full range): chroma averaged over 2×2.
    pub fn from_ycbcr(&mut self, src: &[u8], width: usize, height: usize) {
        if (self.width, self.height) != (width & !1, height & !1) {
            *self = Nv12::new(width, height, true);
        }
        let (w, h) = (self.width, self.height);
        if src.len() < width * height * 3 {
            return;
        }
        for row in 0..h {
            let s = &src[row * width * 3..][..w * 3];
            for (d, p) in self.y[row * w..][..w].iter_mut().zip(s.chunks_exact(3)) {
                *d = p[0];
            }
        }
        for row in 0..h / 2 {
            let (a, b) = (&src[2 * row * width * 3..][..w * 3], &src[(2 * row + 1) * width * 3..][..w * 3]);
            for ((d, pa), pb) in self.uv[row * w..][..w].chunks_exact_mut(2).zip(a.chunks_exact(6)).zip(b.chunks_exact(6)) {
                d[0] = ((pa[1] as u16 + pa[4] as u16 + pb[1] as u16 + pb[4] as u16 + 2) / 4) as u8;
                d[1] = ((pa[2] as u16 + pa[5] as u16 + pb[2] as u16 + pb[5] as u16 + 2) / 4) as u8;
            }
        }
        self.full_range = true;
    }

    /// BGRA rows for the self view (BT.601), mirrored or not, every `step`-th pixel of every
    /// `step`-th row (a whole factor down to at most `max_width`); and their size.
    pub fn to_bgra(&self, mirror: bool, max_width: usize) -> (Vec<u8>, usize, usize) {
        let step = self.width.div_ceil(max_width.max(1)).max(1);
        let (w, h) = (self.width / step, self.height / step);
        let mut out = vec![255u8; w * h * 4];
        // Studio range is stretched to full: 16–235 → 0–255, chroma ±112 → ±127.
        let (ys, yo, cs) = if self.full_range { (256, 0, 256) } else { (298, 16, 292) };
        let sw = self.width;
        for row in 0..h {
            let (yr, cr) = (&self.y[row * step * sw..][..sw], &self.uv[(row * step / 2) * sw..][..sw]);
            let o = &mut out[row * w * 4..][..w * 4];
            for x in 0..w {
                let ox = if mirror { w - 1 - x } else { x };
                let sx = x * step;
                let c = (yr[sx] as i32 - yo) * ys + 128;
                let (cb, crv) = ((cr[sx & !1] as i32 - 128) * cs / 256, (cr[(sx & !1) + 1] as i32 - 128) * cs / 256);
                let px = &mut o[ox * 4..][..4];
                px[0] = ((c + 454 * cb) >> 8).clamp(0, 255) as u8;
                px[1] = ((c - 88 * cb - 183 * crv) >> 8).clamp(0, 255) as u8;
                px[2] = ((c + 359 * crv) >> 8).clamp(0, 255) as u8;
            }
        }
        (out, w, h)
    }
}

/// `src` scaled (bilinear) to `w`×`h`, at studio range (what H.264 decoders assume without
/// colour signalling): Y, then Cb, then Cr (I420, OpenH264's input), or Y then CbCr interleaved
/// (`nv12`, VA-API's).
fn to_yuv420(src: &Planes, w: usize, h: usize, out: &mut Vec<u8>, nv12: bool) {
    out.resize(w * h * 3 / 2, 0);
    let (y, c) = out.split_at_mut(w * h);
    let (sw, sh) = (src.width & !1, src.height & !1);
    let luma: [u8; 256] = std::array::from_fn(|v| if src.full_range { (16 + v * 219 / 255) as u8 } else { v as u8 });
    let chroma: [u8; 256] = std::array::from_fn(|v| if src.full_range { (128 + (v as i32 - 128) * 224 / 255) as u8 } else { v as u8 });
    scale::<1>(src.y, src.y_stride, 1, 0, sw, sh, y, w, h, &luma);
    if nv12 {
        scale::<2>(src.uv, src.uv_stride, 2, 0, sw / 2, sh / 2, c, w / 2, h / 2, &chroma);
        scale::<2>(src.uv, src.uv_stride, 2, 1, sw / 2, sh / 2, &mut c[1..], w / 2, h / 2, &chroma);
    } else {
        let (cb, cr) = c.split_at_mut(w * h / 4);
        scale::<1>(src.uv, src.uv_stride, 2, 0, sw / 2, sh / 2, cb, w / 2, h / 2, &chroma);
        scale::<1>(src.uv, src.uv_stride, 2, 1, sw / 2, sh / 2, cr, w / 2, h / 2, &chroma);
    }
}

/// One plane (samples `step` bytes apart from `offset`) scaled bilinearly into `dst` (samples
/// `D` bytes apart: a constant, so the plain plane's loop stays as tight as before), through `lut`.
#[allow(clippy::too_many_arguments)]
fn scale<const D: usize>(src: &[u8], stride: usize, step: usize, offset: usize, sw: usize, sh: usize, dst: &mut [u8], dw: usize, dh: usize, lut: &[u8; 256]) {
    if dw == 0 {
        return;
    }
    if (sw, sh) == (dw, dh) {
        for row in 0..dh {
            let s = &src[row * stride..][..(dw - 1) * step + offset + 1];
            let d = &mut dst[row * dw * D..][..(dw - 1) * D + 1];
            for x in 0..dw {
                d[x * D] = lut[s[x * step + offset] as usize];
            }
        }
        return;
    }
    // 16.16 fixed point, sampling at pixel centres.
    let (fx, fy) = ((sw << 16) / dw.max(1), (sh << 16) / dh.max(1));
    for row in 0..dh {
        let sy = ((row * fy + fy / 2).saturating_sub(1 << 15)).min((sh - 1) << 16);
        let (y0, wy) = (sy >> 16, (sy & 0xFFFF) as u32 >> 8);
        let y1 = (y0 + 1).min(sh - 1);
        let (r0, r1) = (&src[y0 * stride..], &src[y1 * stride..]);
        let d = &mut dst[row * dw * D..][..(dw - 1) * D + 1];
        for x in 0..dw {
            let sx = ((x * fx + fx / 2).saturating_sub(1 << 15)).min((sw - 1) << 16);
            let (x0, wx) = (sx >> 16, (sx & 0xFFFF) as u32 >> 8);
            let x1 = (x0 + 1).min(sw - 1);
            let (a, b) = (r0[x0 * step + offset] as u32, r0[x1 * step + offset] as u32);
            let (c, e) = (r1[x0 * step + offset] as u32, r1[x1 * step + offset] as u32);
            let top = a * (256 - wx) + b * wx;
            let bottom = c * (256 - wx) + e * wx;
            d[x * D] = lut[((top * (256 - wy) + bottom * wy + (1 << 15)) >> 16) as usize];
        }
    }
}

/// What an encoder is for: the camera (BT.601, what webcams deliver) or a screen (BT.709,
/// what we convert to, as macOS signals).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Content {
    Camera,
    Screen,
}

/// Which encoder a stream uses: VA-API (Linux, the GPU) when it works, else OpenH264.
enum Backend {
    Software(Box<OpenH264>),
    #[cfg(target_os = "linux")]
    Hardware(Box<crate::hw::Encoder>),
}

/// Set after the first VA-API failure (no device, no H.264 encode, an error mid-stream): later
/// encoders go straight to OpenH264, and it is logged once.
#[cfg(target_os = "linux")]
static HARDWARE_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "linux")]
fn hardware_failed(why: &str) {
    if !HARDWARE_FAILED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        log::warn!("video: VA-API encoding unavailable, using OpenH264: {why}");
    }
}

/// One stream's encoder at a fixed size; the bitrate and frame rate change live.
pub struct Encoder {
    backend: Backend,
    pub size: (u32, u32),
    content: Content,
    bitrate: u32,
    fps: u32,
    yuv: Vec<u8>,
    annex_b: Vec<u8>,
    /// The last frame's time converting to I420 and encoding (profiling).
    pub spent: (std::time::Duration, std::time::Duration),
}

impl Encoder {
    /// VA-API unless `PARLEY_VIDEO_SW=1`, it failed before, or it can't start; else OpenH264.
    pub fn new(size: (u32, u32), bitrate: u32, fps: u32, content: Content) -> Result<Self, String> {
        let size = (size.0 & !1, size.1 & !1);
        #[cfg(target_os = "linux")]
        if std::env::var_os("PARLEY_VIDEO_SW").is_none() && !HARDWARE_FAILED.load(std::sync::atomic::Ordering::Relaxed) {
            match crate::hw::Encoder::new(size, bitrate, fps, content) {
                Ok(hw) => return Ok(Self::with(Backend::Hardware(Box::new(hw)), size, bitrate, fps, content)),
                Err(e) => hardware_failed(&e),
            }
        }
        Ok(Self::with(Backend::Software(Box::new(software(bitrate, fps, content)?)), size, bitrate, fps, content))
    }

    fn with(backend: Backend, size: (u32, u32), bitrate: u32, fps: u32, content: Content) -> Self {
        Self { backend, size, content, bitrate, fps, yuv: Vec::new(), annex_b: Vec::new(), spent: Default::default() }
    }

    /// "VA-API" or "OpenH264", for the logs.
    pub fn kind(&self) -> &'static str {
        match self.backend {
            Backend::Software(_) => "OpenH264",
            #[cfg(target_os = "linux")]
            Backend::Hardware(_) => "VA-API",
        }
    }

    pub fn set_rate(&mut self, bitrate: u32, fps: u32) {
        let (bitrate, fps) = (if bitrate > 0 { bitrate } else { self.bitrate }, if fps > 0 { fps } else { self.fps });
        if (bitrate, fps) == (self.bitrate, self.fps) {
            return;
        }
        match &mut self.backend {
            Backend::Software(inner) => {
                let api = unsafe { inner.raw_api() };
                if bitrate != self.bitrate {
                    for option in [ENCODER_OPTION_MAX_BITRATE, ENCODER_OPTION_BITRATE] {
                        let mut info = TagBitrateInfo { iLayer: SPATIAL_LAYER_ALL, iBitrate: bitrate as i32 };
                        unsafe { api.set_option(option, (&raw mut info).cast()) };
                    }
                }
                if fps != self.fps {
                    let mut rate = fps as f32;
                    unsafe { api.set_option(ENCODER_OPTION_FRAME_RATE, (&raw mut rate).cast()) };
                }
            }
            #[cfg(target_os = "linux")]
            Backend::Hardware(hw) => {
                if let Err(e) = hw.set_rate(bitrate, fps) {
                    self.fall_back(&e);
                }
            }
        }
        (self.bitrate, self.fps) = (bitrate, fps);
    }

    /// VA-API failed mid-stream: OpenH264 from here on (its first frame is a keyframe).
    #[cfg(target_os = "linux")]
    fn fall_back(&mut self, why: &str) {
        hardware_failed(why);
        match software(self.bitrate, self.fps, self.content) {
            Ok(sw) => self.backend = Backend::Software(Box::new(sw)),
            Err(e) => log::warn!("video: OpenH264: {e}"),
        }
    }

    /// One frame (any size: scaled to ours) in; AVCC out, and whether it is a keyframe. `None`:
    /// the rate control skipped it.
    pub fn encode(&mut self, src: &Planes, keyframe: bool) -> Result<Option<(Vec<u8>, bool)>, String> {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let started = std::time::Instant::now();
        // NV12 for VA-API (its surfaces' layout), I420 for OpenH264.
        to_yuv420(src, w, h, &mut self.yuv, !matches!(self.backend, Backend::Software(_)));
        let converted = std::time::Instant::now();
        #[cfg(target_os = "linux")]
        if let Backend::Hardware(hw) = &mut self.backend {
            let result = hw.encode(std::mem::take(&mut self.yuv), keyframe);
            self.spent = (converted - started, converted.elapsed());
            match result {
                Ok(annex_b) => {
                    let data = avcc(&annex_b);
                    let key = crate::h264::avcc_nalus(&data).iter().any(|n| n.first().is_some_and(|b| b & 0x1F == 5));
                    return Ok(Some((data, key)));
                }
                Err(e) => {
                    self.fall_back(&e);
                    to_yuv420(src, w, h, &mut self.yuv, false);
                    return self.encode_software(w, h, true);
                }
            }
        }
        let r = self.encode_software(w, h, keyframe);
        self.spent = (converted - started, converted.elapsed());
        r
    }

    fn encode_software(&mut self, w: usize, h: usize, keyframe: bool) -> Result<Option<(Vec<u8>, bool)>, String> {
        let Backend::Software(inner) = &mut self.backend else { return Err("no encoder".into()) };
        if keyframe {
            inner.force_intra_frame();
        }
        let (y, c) = self.yuv.split_at(w * h);
        let (u, v) = c.split_at(w * h / 4);
        let yuv = YUVSlices::new((y, u, v), (w, h), (w, w / 2, w / 2));
        let bits = inner.encode(&yuv).map_err(|e| e.to_string())?;
        if matches!(bits.frame_type(), FrameType::Skip | FrameType::Invalid) {
            return Ok(None);
        }
        let key = matches!(bits.frame_type(), FrameType::IDR | FrameType::I);
        self.annex_b.clear();
        bits.write_vec(&mut self.annex_b);
        Ok(Some((avcc(&self.annex_b), key)))
    }
}

/// OpenH264 in Constrained Baseline for `content`.
fn software(bitrate: u32, fps: u32, content: Content) -> Result<OpenH264, String> {
    let (usage, vui) = match content {
        Content::Camera => (UsageType::CameraVideoRealTime, VuiConfig::bt601()),
        Content::Screen => (UsageType::ScreenContentRealTime, VuiConfig::bt709()),
    };
    let config = EncoderConfig::new()
        .usage_type(usage)
        // Signalled in the SPS, so decoders don't have to guess the matrix.
        .vui(vui)
        .profile(Profile::Baseline)
        .rate_control_mode(RateControlMode::Bitrate)
        .bitrate(BitRate::from_bps(bitrate.max(1)))
        .max_frame_rate(FrameRate::from_hz(fps.max(1) as f32))
        // Keyframes only when asked (PLI/FIR, a new request): no periodic ones, like VideoToolbox here.
        .intra_frame_period(IntraFramePeriod::from_num_frames(0))
        .skip_frames(false)
        // Low: a 720p camera at 30 fps on a laptop core; quality is held by the bitrate.
        .complexity(Complexity::Low)
        .num_threads(1);
    OpenH264::with_api_config(OpenH264API::from_source(), config).map_err(|e| e.to_string())
}

/// Annex B (start codes) → AVCC (4-byte big-endian lengths).
pub fn avcc(annex_b: &[u8]) -> Vec<u8> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= annex_b.len() {
        if annex_b[i..i + 3] == [0, 0, 1] {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(annex_b.len() + 4 * starts.len());
    for (n, &s) in starts.iter().enumerate() {
        // Up to the next start code, less a 4-byte code's leading zero.
        let mut end = starts.get(n + 1).map_or(annex_b.len(), |&e| e - 3);
        if starts.get(n + 1).is_some() && end > s && annex_b[end - 1] == 0 {
            end -= 1;
        }
        out.extend_from_slice(&((end - s) as u32).to_be_bytes());
        out.extend_from_slice(&annex_b[s..end]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depacketize::AccessUnit;

    #[test]
    fn annex_b_becomes_avcc() {
        let annex_b = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 4, 5, 6];
        assert_eq!(avcc(&annex_b), vec![0, 0, 0, 3, 0x67, 1, 2, 0, 0, 0, 2, 0x68, 3, 0, 0, 0, 4, 0x65, 4, 5, 6]);
    }

    #[test]
    fn yuyv_and_jpeg_ycbcr_become_nv12() {
        // 2×2 YUYV: Y 10 20 / 30 40, Cb 100/110, Cr 200/210 → averaged.
        let mut f = Nv12::default();
        f.from_yuyv(&[10, 100, 20, 200, 30, 110, 40, 210], 2, 2);
        assert_eq!((f.y.as_slice(), f.uv.as_slice(), f.full_range), (&[10, 20, 30, 40][..], &[105, 205][..], false));
        let mut g = Nv12::default();
        g.from_ycbcr(&[1, 100, 200, 2, 102, 202, 3, 104, 204, 4, 106, 206], 2, 2);
        assert_eq!((g.y.as_slice(), g.uv.as_slice(), g.full_range), (&[1, 2, 3, 4][..], &[103, 203][..], true));
    }

    #[test]
    fn i420_and_nv12_carry_the_same_scaled_samples() {
        let f = Nv12 { width: 4, height: 4, y: (0..16).map(|v| v * 16).collect(), uv: vec![10, 200, 30, 220, 50, 240, 70, 250], full_range: false };
        let (mut i420, mut nv12) = (Vec::new(), Vec::new());
        super::to_yuv420(&f.planes(), 2, 2, &mut i420, false);
        super::to_yuv420(&f.planes(), 2, 2, &mut nv12, true);
        assert_eq!(i420[..4], nv12[..4]);
        assert_eq!([nv12[4], nv12[5]], [i420[4], i420[5]], "Cb then Cr, interleaved");
    }

    #[test]
    fn self_view_is_grey_for_grey_and_mirrored() {
        let mut f = Nv12::new(4, 2, true);
        f.y = vec![0, 85, 170, 255, 0, 85, 170, 255];
        let (bgra, w, _) = f.to_bgra(false, 640);
        assert_eq!((&bgra[4..8], w), (&[85, 85, 85, 255][..], 4));
        let (m, ..) = f.to_bgra(true, 640);
        assert_eq!((m[0], m[12]), (255, 0), "the row reversed");
        // Halved to fit 2 px: every other pixel.
        let (half, w, h) = f.to_bgra(false, 2);
        assert_eq!((w, h, half[4]), (2, 1, 170));
        // Studio-range black and white stretch to 0 and 255.
        let mut s = Nv12::new(2, 2, false);
        s.y = vec![16, 235, 16, 235];
        assert_eq!((s.to_bgra(false, 640).0[0], s.to_bgra(false, 640).0[4]), (0, 255));
    }

    #[test]
    fn encodes_scaled_and_decodes_back() {
        // A 1280×720 full-range frame, encoded at 640×360 like a 360p request: the left half dark.
        let mut f = Nv12::new(1280, 720, true);
        for row in 0..720 {
            for x in 0..1280 {
                f.y[row * 1280 + x] = if x < 640 { 20 } else { 230 };
            }
        }
        let mut enc = Encoder::new((640, 360), 500_000, 30, Content::Camera).unwrap();
        let mut dec = crate::decode::Decoder::new();
        for n in 0..3 {
            let (data, key) = enc.encode(&f.planes(), n == 0).unwrap().expect("not skipped");
            assert_eq!(key, n == 0);
            let nalus = crate::h264::avcc_nalus(&data).into_iter().map(<[u8]>::to_vec).collect();
            let frame = dec.decode(&AccessUnit { nalus, keyframe: key, rtp_ts: n * 3000 }).unwrap().expect("a frame");
            assert_eq!(frame.size(), (640, 360));
            let luma = frame.luma_pgm();
            let px = |x: usize| luma[luma.len() - 640 * 360 + 100 * 640 + x];
            // Full-range 20 and 230 come back as about 20 and 230 (studio range on the wire).
            assert!(px(100).abs_diff(20) < 12 && px(500).abs_diff(230) < 12, "{} {}", px(100), px(500));
        }
        enc.set_rate(300_000, 15);
        assert!(enc.encode(&f.planes(), false).is_ok());
    }
}

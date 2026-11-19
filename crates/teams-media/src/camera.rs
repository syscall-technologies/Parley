//! Our camera (pure): the encoder's size, bitrate and frame rate from the MP's layer requests
//! (`call/controlVideoStreaming`) and the bandwidth estimates, the capture format, and the
//! synthetic test pattern. Like the web client, nothing is encoded until the MP asks: it
//! asks once someone watches, for the size their tile needs (360p for two tiles), and drops
//! frames larger than that. The capture and the encoder are in `webcam`; the media thread sends
//! on mid 1. docs/calling.md §17.

use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::share;

/// The largest we encode, and the synthetic camera's size: the web client asks `getUserMedia`
/// for exactly 1280×720 at 15–30 fps, and the MP answers H.264 Constrained Baseline up to
/// 720p30 (`max-fs=3600`).
pub const SIZE: (u32, u32) = (1280, 720);
pub const MAX_FPS: u32 = 30;
/// Below this the frame rate halves rather than the picture turning to blocks.
const LOW_BITRATE: u32 = 300_000;
pub const MIN_BITRATE: u32 = 150_000;
/// The web client's camera ceiling (720p30, its `SEND_240P` ladder); the MP's `max-br` in each
/// request is the real cap (it ramped to 1482 × 1200 = 1.8 Mbit/s for one 720p viewer, live).
pub const MAX_BITRATE: u32 = 2_500_000;
/// How often the call screen looks for new video (decoded frames and the self-preview), and so
/// its highest redraw rate: the capture's own rate (each preview frame is a mirrored copy in an
/// IOSurface, drawn without an upload).
pub const PREVIEW_EVERY: Duration = Duration::from_millis(33);
/// The largest capture: cameras that can do 1080p30 give the self-preview their full
/// sharpness; the encoder scales down to what the MP asks for (720p at most).
pub const CAPTURE_MAX: (u32, u32) = (1920, 1080);

/// Our camera mirrored like Teams' self view, at the capture's full size: full-range NV12 in
/// an IOSurface, which the call screen draws as is (macOS).
#[cfg(target_os = "macos")]
pub type Preview = crate::decode::Frame;
#[cfg(not(target_os = "macos"))]
pub type Preview = ();

/// The newest preview, written by the capture and taken by the UI.
pub type PreviewSlot = Arc<Mutex<Option<Preview>>>;

/// Which of a camera's formats (`width`, `height`, highest frame rate) to capture with: the
/// largest up to [`CAPTURE_MAX`] that does [`MAX_FPS`] (cameras say 29.97 or 30.000030), else
/// the fastest. `None` for an empty list.
pub fn pick_format(formats: &[(u32, u32, f64)]) -> Option<usize> {
    let full_rate = |fps: f64| fps >= MAX_FPS as f64 - 1.0;
    let key = |&(w, h, fps): &(u32, u32, f64)| (full_rate(fps), if full_rate(fps) { 0 } else { (fps * 100.0) as u32 }, w as u64 * h as u64);
    // On a tie the first listed (`max_by_key` keeps the last, hence `rev`).
    let fitting = formats.iter().enumerate().rev().filter(|(_, f)| f.0 <= CAPTURE_MAX.0 && f.1 <= CAPTURE_MAX.1);
    fitting.max_by_key(|(_, f)| key(f)).map(|(i, _)| i).or_else(|| (!formats.is_empty()).then_some(0))
}

/// From the media thread to the encoder: the share's rate controls, plus the largest frame
/// the MP asked for, in macroblocks (0: nobody watches, encode nothing).
#[derive(Debug, Default)]
pub struct Controls {
    pub rate: share::Controls,
    pub max_fs: AtomicU32,
}

/// The web client's 16:9 ladder (`max-fs` = 16×16 macroblocks per frame): 720p 3600, 540p
/// 2040, 360p 920, 270p 510, 180p 240.
const LADDER: [(u32, u32); 5] = [(1280, 720), (960, 540), (640, 360), (480, 270), (320, 180)];
/// The web client's bitrate ceiling for each [`LADDER`] size (bundle `SEND_240P`, under the
/// MP's `max-br`): 720p 2.5 Mbit/s, 540p 1.125, 360p 575 kbit/s, 240p 500, 180p 175.
const LADDER_BITRATE: [u32; 5] = [MAX_BITRATE, 1_125_000, 575_000, 500_000, 175_000];

/// The ceiling for frames of at most `max_fs` macroblocks: the largest ladder size that fits.
pub fn bitrate_ceiling(max_fs: u32) -> u32 {
    let i = LADDER.iter().position(|&(w, h)| macroblocks(w, h) <= max_fs).unwrap_or(LADDER.len() - 1);
    LADDER_BITRATE[i]
}

fn macroblocks(w: u32, h: u32) -> u32 {
    w.div_ceil(16) * h.div_ceil(16)
}

/// The encoded size for a `w`×`h` camera when the MP allows `max_fs` macroblocks: the largest
/// ladder height that fits, with the camera's own aspect ratio, never upscaled.
pub fn size_for(max_fs: u32, w: u32, h: u32) -> (u32, u32) {
    let fit = |lh: u32| {
        let lh = lh.min(h);
        (((w as u64 * lh as u64 / h.max(1) as u64) as u32) & !1, lh & !1)
    };
    LADDER.iter().map(|&(_, lh)| fit(lh)).find(|&(fw, fh)| macroblocks(fw, fh) <= max_fs).unwrap_or_else(|| fit(LADDER[4].1))
}

/// One layer the MP asks for (`fmtParams`, P:77748): frame size in macroblocks, frame rate,
/// bitrate and the SSRC to send it on. Missing fields are `None`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layer {
    pub max_fs: Option<u32>,
    pub max_fps: Option<u32>,
    /// Bits per second (`max-br` × 1200, like the web client).
    pub max_br: Option<u32>,
    pub ssrc: Option<u32>,
    pub rid: Option<String>,
    pub keyframe: bool,
}

impl Layer {
    /// `max-fs=3600;max-mbps=108000;max-fps=3000;max-br=2000;ssrc=1001;KeyFrame=1`.
    pub fn parse(params: &str) -> Self {
        // No `KeyFrame` asks for a keyframe too (see [`wants_keyframe`]).
        let mut l = Layer { keyframe: true, ..Layer::default() };
        for (k, v) in params.split(';').filter_map(|kv| kv.trim().split_once('=')) {
            // The MP writes some as decimals (`max-fps=3000.000000`).
            let n = v.trim().parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0).map(|n| n as u64);
            match k.trim() {
                "max-fs" => l.max_fs = n.map(|n| n as u32),
                "max-fps" => l.max_fps = n.map(|n| (n / 100).max(1) as u32),
                "max-br" => l.max_br = n.map(|n| (n * 1200).min(u32::MAX as u64) as u32),
                "ssrc" => l.ssrc = n.map(|n| n as u32),
                "rid" => l.rid = Some(v.trim().to_string()),
                "KeyFrame" => l.keyframe = n.is_some_and(|n| n != 0),
                _ => {}
            }
        }
        l
    }
}

/// Whether the MP's request asks for a keyframe: a changed request (not a repeat of `prev`)
/// with a layer that has `KeyFrame=1` or no `KeyFrame`. The web client's Chromium senders do
/// this (`webrtcAllowRestoreKeyframe`, `generateKeyFrameIfNeeded`), and the MP relies on it: a
/// late subscriber gets nothing until the sender's next keyframe, which only this request
/// brings (its PLI/FIR are not forwarded before that; the MP never sends `KeyFrame=1`).
pub fn wants_keyframe(prev: Option<&[Layer]>, layers: &[Layer]) -> bool {
    prev != Some(layers) && layers.iter().any(|l| l.keyframe)
}

/// On the media thread: the share's estimate and keyframe logic, with the camera's ceiling,
/// frame rate and the MP's caps.
#[derive(Debug)]
pub struct Adapter {
    inner: share::Adapter,
    max_fps: u32,
    max_bitrate: u32,
    /// The requested frame size; 0 before any request.
    max_fs: u32,
    /// The MP's last request (for [`wants_keyframe`]).
    last: Option<Vec<Layer>>,
}

impl Default for Adapter {
    fn default() -> Self {
        // The camera keeps its own caps from the requests (it sends nothing before the first),
        // so none of the share's.
        let mut inner = share::Adapter::new(MAX_BITRATE, MAX_FPS);
        inner.on_request(None, None, false);
        Self { inner, max_fps: MAX_FPS, max_bitrate: MAX_BITRATE, max_fs: 0, last: None }
    }
}

impl Adapter {
    pub fn on_twcc(&mut self, bps: u64) {
        self.inner.on_twcc(bps);
    }

    pub fn on_remb(&mut self, bps: u64) {
        self.inner.on_remb(bps);
    }

    pub fn request_keyframe(&mut self) {
        self.inner.request_keyframe();
    }

    pub fn take_keyframe(&mut self, now: Instant) -> bool {
        self.inner.take_keyframe(now)
    }

    /// The MP's request for our camera: the highest layer's size, frame rate and bitrate cap
    /// ours (we send one layer), the bitrate also by the size's [`bitrate_ceiling`] like the
    /// web client, and a changed request asks for a keyframe ([`wants_keyframe`]).
    pub fn on_request(&mut self, layers: &[Layer]) {
        let top = |f: fn(&Layer) -> Option<u32>| layers.iter().filter_map(f).max();
        self.max_fs = top(|l| l.max_fs).unwrap_or(macroblocks(SIZE.0, SIZE.1));
        self.max_fps = top(|l| l.max_fps).unwrap_or(MAX_FPS).clamp(share::MIN_FPS, MAX_FPS);
        self.max_bitrate = top(|l| l.max_br).unwrap_or(MAX_BITRATE).min(bitrate_ceiling(self.max_fs)).clamp(MIN_BITRATE, MAX_BITRATE);
        if wants_keyframe(self.last.as_deref(), layers) {
            self.inner.request_keyframe();
        }
        self.last = Some(layers.to_vec());
    }

    /// The largest frame to encode, in macroblocks; 0 = nobody asked yet, send nothing.
    pub fn max_fs(&self) -> u32 {
        self.max_fs
    }

    pub fn target(&self) -> share::Target {
        let bitrate = self.inner.target().bitrate.clamp(MIN_BITRATE, self.max_bitrate);
        share::Target { bitrate, fps: fps_for(bitrate).min(self.max_fps) }
    }
}

/// Faces move: full frame rate down to [`LOW_BITRATE`], then half (WebRTC's
/// `maintain-framerate` for cameras keeps 30 until it must scale down).
pub fn fps_for(bitrate: u32) -> u32 {
    if bitrate < LOW_BITRATE { MAX_FPS / 2 } else { MAX_FPS }
}

/// Whether to encode a captured frame `since` the last encode, at a target of `fps`. A quarter
/// frame of slack: a 30 fps camera delivers frames 33 ms apart give or take a few, and the
/// share's 2 ms slack dropped every one that came early (19 fps sent from 30 captured, live).
pub fn frame_due(since: Option<Duration>, fps: u32, keyframe: bool) -> bool {
    since.is_none_or(|s| keyframe || s >= Duration::from_secs(1) * 3 / (fps.clamp(1, MAX_FPS) * 4))
}

/// The synthetic camera (`PARLEY_DEBUG_CAMERA=synthetic`): colour bars with a white box that
/// sweeps across and a frame counter bar, written into NV12 planes. Moves every frame, so the
/// encoder sees motion like a face would give it.
pub fn synthetic_frame(n: u64, y: &mut [u8], y_stride: usize, uv: &mut [u8], uv_stride: usize, w: u32, h: u32) {
    // BT.709 limited-range bars: white, yellow, cyan, green, magenta, red, blue, black.
    const BARS: [(u8, u8, u8); 8] = [(235, 128, 128), (219, 16, 138), (188, 154, 16), (173, 42, 26), (78, 214, 230), (63, 102, 240), (32, 240, 118), (16, 128, 128)];
    const WHITE: (u8, u8, u8) = (235, 128, 128);
    let (w, h) = (w as usize, h as usize);
    let box_w = w / 8;
    let box_x = (n as usize * 8) % (w - box_w) & !1;
    let (box_y, box_h) = (h / 3, h / 3);
    // A bottom strip: one notch per frame, wrapping, so frames always differ.
    let counter = ((n as usize % 60 + 1) * w / 60) & !1;
    // Each row is the bars with white spans over them; built once per kind of row.
    let row_of = |white: &[std::ops::Range<usize>]| -> (Vec<u8>, Vec<u8>) {
        let px = |col: usize| if white.iter().any(|r| r.contains(&col)) { WHITE } else { BARS[col * 8 / w] };
        let luma = (0..w).map(|c| px(c).0).collect();
        let chroma = (0..w / 2).flat_map(|c| [px(c * 2).1, px(c * 2).2]).collect();
        (luma, chroma)
    };
    let plain = row_of(&[]);
    let boxed = row_of(&[box_x..box_x + box_w]);
    let counted = row_of(&[0..counter]);
    for row in 0..h {
        let (luma, chroma) = if (box_y..box_y + box_h).contains(&row) {
            &boxed
        } else if row >= h - h / 12 {
            &counted
        } else {
            &plain
        };
        if let Some(dst) = y.get_mut(row * y_stride..row * y_stride + w) {
            dst.copy_from_slice(luma);
        }
        if row % 2 == 0 {
            let at = (row / 2) * uv_stride;
            if let Some(dst) = uv.get_mut(at..at + w) {
                dst.copy_from_slice(chroma);
            }
        }
    }
}

/// Camera counters (cumulative for the call) and the latest estimates, like [`crate::ShareStats`].
#[derive(Debug, Clone, Copy, Default)]
pub struct CameraStats {
    pub active: bool,
    pub captured: u64,
    pub frames: u64,
    pub keyframes: u64,
    pub packets: u64,
    pub bytes: u64,
    pub encode_errors: u64,
    pub dropped: u64,
    /// PLI and FIR for our camera SSRC, and the MP's `controlVideoStreaming` requests.
    pub keyframe_requests: u64,
    pub requests: u64,
    pub nacks: u64,
    pub remote_reports: bool,
    pub remote_lost: u64,
    pub remote_seq: u64,
    pub last_seq: u64,
    pub rtt_ms: u32,
    pub remb_bps: u64,
    pub target_bps: u32,
    pub target_fps: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_layer_requests() {
        let l = Layer::parse("max-fs=3600;max-mbps=108000;max-fps=3000;max-br=2000;ssrc=1001;KeyFrame=1");
        assert_eq!(l, Layer { max_fs: Some(3600), max_fps: Some(30), max_br: Some(2_400_000), ssrc: Some(1001), rid: None, keyframe: true });
        let l = Layer::parse("rid=2;max-fs=920;max-fps=1500");
        assert_eq!((l.rid.as_deref(), l.max_fs, l.max_fps, l.keyframe), (Some("2"), Some(920), Some(15), true));
        // Live (2026-11-04), a viewer with two tiles, then with a share on the stage.
        let l = Layer::parse("KeyFrame=1;max-br=397;max-fps=3000.000000;max-fs=920;max-mbps=27600;rid=1;sequence-number=0;ssrc=765418620;profile-level-id=42C02A;packetization-mode=1");
        assert_eq!(l, Layer { max_fs: Some(920), max_fps: Some(30), max_br: Some(476_400), ssrc: Some(765_418_620), rid: Some("1".into()), keyframe: true });
        let l = Layer::parse("KeyFrame=0;max-br=33;max-fps=750.000000;max-fs=240;rid=1");
        assert_eq!((l.max_fs, l.max_fps, l.max_br, l.keyframe), (Some(240), Some(7), Some(39_600), false));
        assert_eq!(Layer::parse(""), Layer { keyframe: true, ..Layer::default() });
        assert_eq!(Layer::parse("max-fs=x;junk").max_fs, None);
    }

    #[test]
    fn a_changed_request_asks_for_a_keyframe() {
        // Live (2026-11-06): the MP's request to our sharer when a late viewer subscribed.
        let before = [Layer::parse("max-mbps=135000;max-br=3236;max-fs=8160;max-fps=1500")];
        let late = [Layer::parse("max-mbps=135000;max-br=378;max-fs=8160;max-fps=1500")];
        assert!(wants_keyframe(None, &before), "the first request");
        assert!(wants_keyframe(Some(&before), &late), "changed, no KeyFrame: a keyframe");
        assert!(!wants_keyframe(Some(&late), &late), "a repeat: none");
        assert!(!wants_keyframe(Some(&before), &[Layer::parse("max-br=378;KeyFrame=0")]));
    }

    #[test]
    fn sizes_follow_the_requested_frame_size() {
        assert_eq!(size_for(3600, 1280, 720), (1280, 720));
        assert_eq!(size_for(2040, 1280, 720), (960, 540));
        assert_eq!(size_for(920, 1280, 720), (640, 360));
        assert_eq!(size_for(240, 1280, 720), (320, 180));
        assert_eq!(size_for(10, 1280, 720), (320, 180), "never below the ladder");
        assert_eq!(size_for(8160, 1280, 720), (1280, 720), "never upscaled");
        // A 4:3 camera keeps its shape: 480×360 is 30×23 = 690 macroblocks.
        assert_eq!(size_for(920, 640, 480), (480, 360));
    }

    #[test]
    fn rate_follows_estimates_and_requests() {
        let mut a = Adapter::default();
        assert_eq!(a.max_fs(), 0, "nothing until the MP asks");
        // Before any estimate: the 600 kbit/s seed, 85 %.
        assert_eq!(a.target(), share::Target { bitrate: 510_000, fps: 30 });
        a.on_twcc(10_000_000);
        assert_eq!(a.target(), share::Target { bitrate: MAX_BITRATE, fps: 30 });
        a.on_remb(200_000);
        assert_eq!(a.target(), share::Target { bitrate: 170_000, fps: 15 });
        a.on_remb(50_000);
        assert_eq!(a.target().bitrate, MIN_BITRATE);
        // The MP asks for 15 fps at most 600 kbit/s (max-br 500 × 1200); 360p stops at 575.
        a.on_remb(10_000_000);
        a.on_request(&[Layer::parse("max-fs=920;max-fps=1500;max-br=500")]);
        assert_eq!(a.target(), share::Target { bitrate: 575_000, fps: 15 });
        assert_eq!(a.max_fs(), 920);
        a.on_request(&[Layer::parse("max-fs=3600;max-br=1482")]);
        assert_eq!(a.target().bitrate, 1_778_400, "720p: the MP's max-br");
        // A request without caps lifts them again.
        a.on_request(&[Layer::default()]);
        assert_eq!(a.target(), share::Target { bitrate: MAX_BITRATE, fps: 30 });
    }

    #[test]
    fn bitrate_ceiling_by_size() {
        assert_eq!([8160, 3600, 2040, 920, 510, 240, 10].map(bitrate_ceiling), [2_500_000, 2_500_000, 1_125_000, 575_000, 500_000, 175_000, 175_000]);
    }

    #[test]
    fn camera_frames_at_the_target_rate() {
        let ms = Duration::from_millis;
        assert!(frame_due(None, 30, false));
        // 30 fps from a 30 fps camera, frames a little early or late: every one goes.
        assert!(frame_due(Some(ms(31)), 30, false));
        assert!(frame_due(Some(ms(26)), 30, false));
        // 15 fps from 30: every other one.
        assert!(!frame_due(Some(ms(33)), 15, false));
        assert!(frame_due(Some(ms(66)), 15, false));
        assert!(frame_due(Some(ms(1)), 15, true), "a keyframe goes at once");
    }

    #[test]
    fn keyframes_on_request_throttled() {
        let t = Instant::now();
        let mut a = Adapter::default();
        assert!(a.take_keyframe(t), "the first frame");
        a.on_request(&[Layer::parse("KeyFrame=1")]);
        assert!(!a.take_keyframe(t + Duration::from_millis(100)), "500 ms floor");
        assert!(a.take_keyframe(t + share::KEYFRAME_GAP));
        a.request_keyframe(); // PLI
        assert!(a.take_keyframe(t + share::KEYFRAME_GAP * 2));
        assert!(!a.take_keyframe(t + share::KEYFRAME_GAP * 3));
    }

    #[test]
    fn capture_format_is_the_largest_at_full_rate() {
        // A FaceTime HD camera's list (live order varies): 1080p30 wins over 720p30.
        let cam = [(640, 480, 30.0), (1280, 720, 30.0), (1920, 1080, 30.000030), (1760, 1328, 30.0)];
        assert_eq!(pick_format(&cam), Some(2));
        // 4K and 4:3 above 1080 lines are too big; 29.97 counts as 30; 1080p at 15 loses to 720p30.
        assert_eq!(pick_format(&[(3840, 2160, 30.0), (1920, 1080, 15.0), (1280, 720, 29.97)]), Some(2));
        // Nothing at 30: the fastest, then the largest.
        assert_eq!(pick_format(&[(1920, 1080, 15.0), (1280, 720, 24.0), (640, 360, 24.0)]), Some(1));
        // Only formats above the cap: the first rather than none; none for no formats.
        assert_eq!(pick_format(&[(3840, 2160, 30.0)]), Some(0));
        assert_eq!(pick_format(&[]), None);
    }

    #[test]
    fn synthetic_frames_move() {
        let (w, h) = (64u32, 36u32);
        let frame = |n| {
            let (mut y, mut uv) = (vec![0u8; (w * h) as usize], vec![0u8; (w * h / 2) as usize]);
            synthetic_frame(n, &mut y, w as usize, &mut uv, w as usize, w, h);
            (y, uv)
        };
        let (a, b) = (frame(0), frame(1));
        assert_ne!(a.0, b.0, "every frame differs");
        // The top-left is the white bar, the last column black (limited range).
        assert_eq!((a.0[0], a.0[w as usize - 1]), (235, 16));
        assert_eq!(&a.1[..2], &[128, 128]);
    }
}

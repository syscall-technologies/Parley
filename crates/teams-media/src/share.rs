//! Screen sharing control (pure): the encoder's bitrate and frame rate from the bandwidth
//! estimates (TWCC, REMB), keyframe requests (PLI/FIR) with a floor between keyframes, and
//! when a captured frame is worth encoding. The capture and the encoder are in `screen`.

use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// The web client's `sendSideBWSeed` (600 kbit/s) is where the estimate starts.
pub const START_BITRATE: u32 = 600_000;
/// Teams' sharing ladder spans 80 kbit/s to 3 Mbit/s; the MP answers `b=AS:2400` per video line.
pub const MIN_BITRATE: u32 = 100_000;
pub const MAX_BITRATE: u32 = 2_400_000;
pub const MIN_FPS: u32 = 5;
/// The default frame-rate cap (Teams sends at most 30).
pub const MAX_FPS: u32 = 30;
/// The highest cap the settings offer.
pub const MAX_FPS_LIMIT: u32 = 60;
/// Encoded size caps: Teams' 1080p, 1440p, and H.264's largest frame (level 5.2, 36864
/// macroblocks) for "native".
pub const SIZE_1080P: (u32, u32) = (1920, 1080);
pub const SIZE_1440P: (u32, u32) = (2560, 1440);
pub const SIZE_4K: (u32, u32) = (4096, 2304);
/// Documents, slides and code (Teams' `contentHint "text"`, 15 fps ideal): above this only
/// for content that really changes every frame (video, scrolling).
pub const TEXT_FPS: u32 = 15;
/// At most one keyframe per this, however many PLI/FIR arrive (no keyframe storm).
pub const KEYFRAME_GAP: Duration = Duration::from_millis(500);
/// Unchanged content is re-sent this often, so the stream never looks dead (Chrome's
/// zero-hertz screencast mode does the same).
pub const IDLE_REPEAT: Duration = Duration::from_secs(1);
/// Content unchanged this long counts as settled (see [`refresh_due`]).
pub const SETTLE: Duration = Duration::from_millis(700);
/// Quality refreshes spend at most this share of the bitrate.
const REFRESH_SHARE: f64 = 0.2;

/// The user's caps on the encoded size and frame rate (Settings → Screen sharing). The
/// default is what Teams sends: 1080p, 30 fps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quality {
    pub max_size: (u32, u32),
    pub max_fps: u32,
}

impl Default for Quality {
    fn default() -> Self {
        Self { max_size: SIZE_1080P, max_fps: MAX_FPS }
    }
}

/// The bitrate ceiling for an encoded size and frame-rate cap: the MP's 2.4 Mbit/s up to
/// 1080p at 30 fps, scaled by the pixel count and the frame rate above that.
pub fn ceiling(size: (u32, u32), max_fps: u32) -> u32 {
    let area = (size.0 as f64 * size.1 as f64 / (SIZE_1080P.0 as f64 * SIZE_1080P.1 as f64)).max(1.0);
    let rate = (max_fps as f64 / MAX_FPS as f64).max(1.0);
    (MAX_BITRATE as f64 * area * rate) as u32
}

/// What the encoder should do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub bitrate: u32,
    pub fps: u32,
}

/// From the media thread (which sees the estimates and PLI/FIR) to the encoder.
#[derive(Debug)]
pub struct Controls {
    pub bitrate: AtomicU32,
    pub fps: AtomicU32,
    /// Force the next encoded frame to be a keyframe.
    pub keyframe: AtomicBool,
}

impl Default for Controls {
    fn default() -> Self {
        Self { bitrate: AtomicU32::new(START_BITRATE), fps: AtomicU32::new(fps_for(START_BITRATE)), keyframe: AtomicBool::new(true) }
    }
}

/// One encoded access unit, from the encoder to the media thread.
#[derive(Debug, Clone)]
pub struct Encoded {
    /// AVCC (4-byte lengths); a keyframe starts with its SPS and PPS.
    pub data: Vec<u8>,
    pub keyframe: bool,
    /// When the frame was captured (the RTP timestamp follows it).
    pub at: Instant,
}

/// Encoded frames to the media thread. It sleeps in its socket's receive, so each frame is
/// followed by an empty datagram to that socket ([`Waker`]): picked up at once, no polling.
#[derive(Clone)]
pub struct FrameTx {
    tx: Sender<Encoded>,
    wake: Waker,
}

impl FrameTx {
    pub fn new(tx: Sender<Encoded>, wake: Waker) -> Self {
        Self { tx, wake }
    }

    pub fn send(&self, frame: Encoded) {
        if self.tx.send(frame).is_ok() {
            self.wake.wake();
        }
    }
}

/// Wakes the media thread: an empty datagram from a socket of our own, which the media thread
/// recognises by its address and drops. The default wakes nothing (no media thread: benches).
#[derive(Clone, Default)]
pub struct Waker(pub(crate) Option<Arc<UdpSocket>>);

impl Waker {
    pub fn wake(&self) {
        if let Some(s) = &self.0 {
            let _ = s.send(&[]);
        }
    }
}

/// Our RTP numbering on the sharing SSRC, one for the whole call: each share continues the
/// previous one's sequence numbers and timestamps (as a browser's sender does). A share that
/// restarted them at random was dropped by the MP whenever they fell behind the last share's:
/// its RR kept the old highest sequence number and the viewers saw no picture.
#[derive(Debug)]
pub struct RtpClock {
    seq: u64,
    ts_base: u32,
    started: Instant,
}

impl RtpClock {
    pub fn new(seq: u16, ts_base: u32, started: Instant) -> Self {
        Self { seq: seq as u64, ts_base, started }
    }

    /// The 90 kHz timestamp of a frame captured at `at`.
    pub fn timestamp(&self, at: Instant) -> u32 {
        self.ts_base.wrapping_add((at.saturating_duration_since(self.started).as_micros() * 9 / 100) as u32)
    }

    /// The next sequence number (extended, so the SRTP rollover counter follows).
    pub fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq - 1
    }

    /// The last sequence number handed out.
    pub fn last_seq(&self) -> u64 {
        self.seq.saturating_sub(1)
    }
}

/// Lives on the media thread, fed by str0m's events.
#[derive(Debug)]
pub struct Adapter {
    twcc: Option<u64>,
    remb: Option<u64>,
    max_bitrate: u32,
    max_fps: u32,
    /// The MP's caps (`call/controlVideoStreaming`), bitrate and frame rate: it forwards our
    /// share only within its viewers' downlink budgets and drops a stream above them.
    requested: (Option<u32>, Option<u32>),
    /// The MP asked for the share at least once; nothing is sent before.
    asked: bool,
    keyframe_wanted: bool,
    last_keyframe: Option<Instant>,
}

impl Adapter {
    /// `max_bitrate` from [`ceiling`] (or the MP's lower cap), `max_fps` the user's cap.
    pub fn new(max_bitrate: u32, max_fps: u32) -> Self {
        let max_fps = max_fps.clamp(MIN_FPS, MAX_FPS_LIMIT);
        Self { twcc: None, remb: None, max_bitrate: max_bitrate.max(MIN_BITRATE), max_fps, requested: (None, None), asked: false, keyframe_wanted: true, last_keyframe: None }
    }

    pub fn max_bitrate(&self) -> u32 {
        self.max_bitrate
    }

    pub fn on_twcc(&mut self, bps: u64) {
        self.twcc = Some(bps);
    }

    /// The MP's own estimate of what it receives from us.
    pub fn on_remb(&mut self, bps: u64) {
        self.remb = Some(bps);
    }

    /// The MP's request for our share: its `max-br` (bit/s) and `max-fps` cap ours until the
    /// next request, as the web client sets them on its encoding; `KeyFrame=1` asks for a
    /// keyframe. The first request starts the stream, with a keyframe: like the web client
    /// (its share encoding stays inactive until asked), nothing is sent before.
    pub fn on_request(&mut self, max_br: Option<u32>, max_fps: Option<u32>, keyframe: bool) {
        self.requested = (max_br, max_fps);
        self.keyframe_wanted |= keyframe || !self.asked;
        self.asked = true;
    }

    /// Whether the MP asked for the share yet (frames before that are dropped).
    pub fn asked(&self) -> bool {
        self.asked
    }

    /// The lower of the two estimates, with headroom for audio and RTX, within the MP's caps.
    pub fn target(&self) -> Target {
        if !self.asked {
            // Encoded only to be dropped: as cheap as possible.
            return Target { bitrate: MIN_BITRATE, fps: MIN_FPS };
        }
        let estimate = match (self.twcc, self.remb) {
            (Some(a), Some(b)) => a.min(b),
            (Some(e), None) | (None, Some(e)) => e,
            (None, None) => START_BITRATE as u64,
        };
        let cap = self.requested.0.map_or(self.max_bitrate, |r| r.min(self.max_bitrate)).max(MIN_BITRATE);
        let max_fps = self.requested.1.map_or(self.max_fps, |r| r.min(self.max_fps)).max(MIN_FPS);
        let bitrate = ((estimate * 85 / 100).min(u32::MAX as u64) as u32).clamp(MIN_BITRATE, cap);
        Target { bitrate, fps: capped_fps(bitrate, self.max_bitrate, max_fps) }
    }

    /// A PLI or FIR for our sharing stream.
    pub fn request_keyframe(&mut self) {
        self.keyframe_wanted = true;
    }

    /// Whether to force a keyframe now; consumes the request.
    pub fn take_keyframe(&mut self, now: Instant) -> bool {
        let gap_ok = self.last_keyframe.is_none_or(|t| now.duration_since(t) >= KEYFRAME_GAP);
        if self.keyframe_wanted && gap_ok && self.asked {
            self.keyframe_wanted = false;
            self.last_keyframe = Some(now);
            return true;
        }
        false
    }
}

/// Screen content trades frame rate for sharpness: the frame rate drops first when
/// bandwidth is short, like Teams' 15 → 7.5 → 3.75 ladder.
pub fn fps_for(bitrate: u32) -> u32 {
    match bitrate {
        ..300_000 => MIN_FPS,
        ..700_000 => 10,
        ..1_500_000 => 15,
        ..2_200_000 => 24,
        _ => MAX_FPS,
    }
}

/// [`fps_for`] for a raised ceiling and frame-rate cap: the bitrate is read relative to the
/// ceiling (a 1440p60 share at half its ceiling is like 1080p30 at 1.2 Mbit/s), and the
/// ladder is stretched to the cap. At the defaults this is [`fps_for`].
pub fn capped_fps(bitrate: u32, max_bitrate: u32, max_fps: u32) -> u32 {
    let relative = bitrate as u64 * MAX_BITRATE as u64 / max_bitrate.max(MAX_BITRATE) as u64;
    (fps_for(relative as u32) * max_fps / MAX_FPS).clamp(MIN_FPS, max_fps)
}

/// The frame-rate ceiling from the content itself: `changed_per_sec` is how many frames with
/// new content SCK delivered per second recently, at a capture rate of `fps`. Content that
/// keeps up with the capture rate is motion and may go as high as the bandwidth and the user's
/// cap allow ([`MAX_FPS_LIMIT`] here); anything calmer is
/// held at [`TEXT_FPS`], which costs less energy and leaves bits for sharpness.
pub fn motion_cap(changed_per_sec: f32, fps: u32) -> u32 {
    if changed_per_sec >= 0.8 * fps.min(TEXT_FPS) as f32 { MAX_FPS_LIMIT } else { TEXT_FPS }
}

/// Whether to encode the newest captured frame now. `dirty`: it changed since the last
/// encode; `since_last`: time since the last encode (`None` before the first).
pub fn frame_due(since_last: Option<Duration>, dirty: bool, fps: u32, keyframe: bool) -> bool {
    let Some(since) = since_last else { return true };
    if keyframe {
        return true;
    }
    if dirty {
        since >= Duration::from_secs(1) / fps.clamp(MIN_FPS, MAX_FPS_LIMIT) - Duration::from_millis(2)
    } else {
        since >= IDLE_REPEAT
    }
}

/// Whether to re-encode settled content as a keyframe at the current bitrate. Repeats of an
/// unchanged picture are skip frames, so text keeps the quality of the frame that last changed
/// it: poor when that was a scroll, or a keyframe sent while the bandwidth estimate was still
/// ramping up (measured: 34.5 dB at 600 kbit/s against 43 dB at 2.4 Mbit/s, and no gain from
/// repeats). Due when the content has been still for [`SETTLE`] and changed since the last
/// keyframe or the bitrate grew by half since then, at most as often as keyframes of the last
/// one's size fit in [`REFRESH_SHARE`] of the bitrate.
pub fn refresh_due(still_for: Duration, since_keyframe: Duration, changed: bool, keyframe_bitrate: u32, bitrate: u32, keyframe_bytes: u64) -> bool {
    let stale = changed || bitrate as u64 * 2 >= keyframe_bitrate as u64 * 3;
    stale && still_for >= SETTLE && since_keyframe.as_secs_f64() * bitrate as f64 * REFRESH_SHARE >= keyframe_bytes as f64 * 8.0
}

/// Whether two images have the same bytes in the first `width` bytes of each of `rows` rows
/// (strides may differ).
pub fn rows_equal(a: &[u8], a_stride: usize, b: &[u8], b_stride: usize, width: usize, rows: usize) -> bool {
    (0..rows).all(|r| match (a.get(r * a_stride..r * a_stride + width), b.get(r * b_stride..r * b_stride + width)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    })
}

/// The encoded size for a source of `w`×`h` pixels: fits in `max_w`×`max_h` with the same
/// aspect ratio, never upscaled, even dimensions (4:2:0).
pub fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (2, 2);
    }
    let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64).min(1.0);
    let even = |v: f64| ((v.round() as u32) & !1).max(2);
    (even(w as f64 * scale), even(h as f64 * scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_share_continues_the_rtp_numbering() {
        let t0 = Instant::now();
        let mut rtp = RtpClock::new(65_534, u32::MAX - 899, t0);
        // Share 1: three packets, the sequence number rolls over into the next ROC.
        let first: Vec<u64> = (0..3).map(|_| rtp.next_seq()).collect();
        assert_eq!(first, [65_534, 65_535, 65_536]);
        let ts1 = rtp.timestamp(t0 + Duration::from_millis(20));
        assert_eq!(ts1, 900);
        // Stop, 8 s pause, share 2: same clock, so both only move forward.
        assert_eq!(rtp.next_seq(), 65_537);
        assert_eq!(rtp.last_seq(), 65_537);
        let ts2 = rtp.timestamp(t0 + Duration::from_millis(8_020));
        assert_eq!(ts2.wrapping_sub(ts1), 8 * 90_000);
        // A frame stamped before the clock started does not go back.
        assert_eq!(rtp.timestamp(t0 - Duration::from_millis(5)), u32::MAX - 899);
    }

    #[test]
    fn bitrate_follows_the_lower_estimate() {
        let mut a = Adapter::new(MAX_BITRATE, MAX_FPS);
        a.on_request(None, None, false); // the MP asked, without caps
        assert_eq!(a.target(), Target { bitrate: 510_000, fps: 10 });
        a.on_twcc(2_000_000);
        assert_eq!(a.target(), Target { bitrate: 1_700_000, fps: 24 });
        a.on_remb(400_000);
        assert_eq!(a.target(), Target { bitrate: 340_000, fps: 10 });
        a.on_remb(50_000);
        assert_eq!(a.target(), Target { bitrate: MIN_BITRATE, fps: MIN_FPS });
        a.on_remb(100_000_000);
        a.on_twcc(100_000_000);
        assert_eq!(a.target(), Target { bitrate: MAX_BITRATE, fps: MAX_FPS });
        // The MP's own cap.
        let mut b = Adapter::new(1_000_000, MAX_FPS);
        b.on_request(None, None, false);
        b.on_twcc(100_000_000);
        assert_eq!(b.target(), Target { bitrate: 1_000_000, fps: 15 });
    }

    #[test]
    fn requests_cap_bitrate_and_frame_rate() {
        // Live (2026-11-04): the MP asked our moving share for max-br 343 (×1200), 15 fps,
        // while its viewer's budget was 360 kbit/s, and dropped the 2.3 Mbit/s we sent.
        let t = Instant::now();
        let mut a = Adapter::new(MAX_BITRATE, MAX_FPS);
        a.on_twcc(100_000_000);
        assert!(!a.asked());
        assert_eq!(a.target(), Target { bitrate: MIN_BITRATE, fps: MIN_FPS }, "nothing sent until the MP asks");
        assert!(!a.take_keyframe(t), "no keyframe either");
        // The first request starts the stream with a keyframe, at the full max-br.
        a.on_request(Some(411_600), Some(15), false);
        assert!(a.asked());
        assert_eq!(a.target(), Target { bitrate: 411_600, fps: 5 });
        assert!(a.take_keyframe(t));
        assert!(!a.take_keyframe(t + KEYFRAME_GAP));
        // Raised as the viewer's budget grows; a keyframe when asked.
        a.on_request(Some(3_883_200), Some(15), true);
        assert_eq!(a.target(), Target { bitrate: MAX_BITRATE, fps: 15 });
        assert!(a.take_keyframe(t + KEYFRAME_GAP));
        // Never below our floor, and a request without caps lifts them.
        a.on_request(Some(79_200), None, false);
        assert_eq!(a.target().bitrate, MIN_BITRATE);
        a.on_request(None, None, false);
        assert_eq!(a.target(), Target { bitrate: MAX_BITRATE, fps: MAX_FPS });
    }

    #[test]
    fn a_reshare_resumes_the_last_request() {
        // Live (2026-11-06): after a stop, the MP asked for no re-share while its viewer stayed
        // subscribed; each re-share sat unasked at 100 kbit/s and the viewer kept the old frame.
        // The media thread hands the call's last request (max-br, max-fps) to the next share.
        let t = Instant::now();
        let mut first = Adapter::new(MAX_BITRATE, MAX_FPS);
        first.on_twcc(100_000_000);
        first.on_request(Some(1_200_000), Some(15), false);
        let mut next = Adapter::new(MAX_BITRATE, MAX_FPS);
        next.on_twcc(100_000_000);
        assert!(!next.asked());
        next.on_request(Some(1_200_000), Some(15), true);
        assert!(next.asked(), "sent at once");
        assert!(next.take_keyframe(t), "starting with a keyframe");
        assert_eq!(next.target(), first.target(), "at the last request's caps");
        assert_eq!(next.target(), Target { bitrate: 1_200_000, fps: 7 });
    }

    #[test]
    fn fps_ladder() {
        assert_eq!([100_000, 299_999, 300_000, 1_000_000, 2_000_000, 3_000_000].map(fps_for), [5, 5, 10, 15, 24, 30]);
    }

    #[test]
    fn ceiling_scales_above_1080p30() {
        // Teams' own range keeps the MP's 2.4 Mbit/s.
        assert_eq!(ceiling(SIZE_1080P, 30), MAX_BITRATE);
        assert_eq!(ceiling((1662, 1080), 15), MAX_BITRATE);
        assert_eq!(ceiling(SIZE_1080P, 60), 4_800_000);
        assert_eq!(ceiling(SIZE_1440P, 30), 4_266_666);
        assert_eq!(ceiling(SIZE_1440P, 60), 8_533_333);
        assert_eq!(ceiling(SIZE_4K, 60), 21_845_333);
    }

    #[test]
    fn frame_rate_follows_the_caps() {
        // The defaults are the plain ladder.
        for b in [100_000, 500_000, 1_000_000, 2_000_000, 2_400_000] {
            assert_eq!(capped_fps(b, MAX_BITRATE, MAX_FPS), fps_for(b));
        }
        // 15 fps cap: the ladder halves, never below the floor.
        assert_eq!([100_000, 1_000_000, 2_400_000].map(|b| capped_fps(b, MAX_BITRATE, 15)), [5, 7, 15]);
        // 1440p60: the bitrate counts relative to its 8.5 Mbit/s ceiling.
        let top = ceiling(SIZE_1440P, 60);
        assert_eq!([600_000, 2_400_000, 6_000_000, top].map(|b| capped_fps(b, top, 60)), [10, 20, 48, 60]);
        let mut a = Adapter::new(top, 60);
        a.on_request(None, None, false);
        a.on_twcc(100_000_000);
        assert_eq!(a.target(), Target { bitrate: top, fps: 60 });
        // An MP cap below the default ceiling keeps the plain ladder.
        assert_eq!(capped_fps(1_000_000, 1_000_000, MAX_FPS), 15);
    }

    #[test]
    fn keyframes_are_throttled() {
        let t = Instant::now();
        let mut a = Adapter::new(MAX_BITRATE, MAX_FPS);
        // The first frame after the MP asks is a keyframe.
        a.on_request(None, None, false);
        assert!(a.take_keyframe(t));
        assert!(!a.take_keyframe(t));
        // A PLI storm: one keyframe per gap.
        a.request_keyframe();
        assert!(!a.take_keyframe(t + Duration::from_millis(100)));
        a.request_keyframe();
        assert!(!a.take_keyframe(t + Duration::from_millis(400)));
        assert!(a.take_keyframe(t + KEYFRAME_GAP));
        assert!(!a.take_keyframe(t + KEYFRAME_GAP * 3));
    }

    #[test]
    fn motion_raises_the_ceiling() {
        // A static document: a few changes per second.
        assert_eq!(motion_cap(0.0, 15), TEXT_FPS);
        assert_eq!(motion_cap(3.0, 15), TEXT_FPS);
        // A video: every captured frame changes.
        assert_eq!(motion_cap(15.0, 15), MAX_FPS_LIMIT);
        assert_eq!(motion_cap(24.0, 30), MAX_FPS_LIMIT);
        // At a low bandwidth rate the judgement is relative to that rate.
        assert_eq!(motion_cap(9.0, 10), MAX_FPS_LIMIT);
        assert_eq!(motion_cap(4.0, 10), TEXT_FPS);
    }

    #[test]
    fn frames_worth_encoding() {
        let ms = Duration::from_millis;
        assert!(frame_due(None, false, 15, false));
        // Changed content at the target rate.
        assert!(!frame_due(Some(ms(30)), true, 15, false));
        assert!(frame_due(Some(ms(66)), true, 15, false));
        assert!(frame_due(Some(ms(33)), true, 30, false));
        assert!(frame_due(Some(ms(16)), true, 60, false));
        // Unchanged content: only the 1 s repeat.
        assert!(!frame_due(Some(ms(500)), false, 30, false));
        assert!(frame_due(Some(IDLE_REPEAT), false, 30, false));
        // A keyframe request goes out at once.
        assert!(frame_due(Some(ms(1)), false, 5, true));
    }

    #[test]
    fn settled_content_is_refreshed() {
        let s = Duration::from_secs;
        // A keyframe sent at 600 kbit/s (120 KB), then the estimate reached 2.4 Mbit/s.
        assert!(refresh_due(SETTLE, s(5), false, 600_000, 2_400_000, 120_000));
        // Not while the content still moves.
        assert!(!refresh_due(SETTLE / 2, s(5), true, 600_000, 2_400_000, 120_000));
        // Nothing new: same content, same bitrate (or less than half again).
        assert!(!refresh_due(s(10), s(30), false, 2_000_000, 2_400_000, 120_000));
        assert!(refresh_due(s(10), s(30), false, 1_600_000, 2_400_000, 120_000));
        // A scroll ended: refresh, but keyframes stay under a fifth of the bitrate
        // (200 KB at 2.4 Mbit/s: one per 3.3 s; at 300 kbit/s: one per 27 s).
        assert!(!refresh_due(SETTLE, s(3), true, 2_400_000, 2_400_000, 200_000));
        assert!(refresh_due(SETTLE, s(4), true, 2_400_000, 2_400_000, 200_000));
        assert!(!refresh_due(SETTLE, s(20), true, 300_000, 300_000, 200_000));
    }

    #[test]
    fn compares_rows_ignoring_padding() {
        // 3 bytes of pixels per row; strides 4 and 5 with different padding bytes.
        let a = [1, 2, 3, 9, 4, 5, 6, 9];
        let b = [1, 2, 3, 7, 7, 4, 5, 6, 0, 0];
        assert!(rows_equal(&a, 4, &b, 5, 3, 2));
        let c = [1, 2, 3, 7, 7, 4, 5, 0, 0, 0];
        assert!(!rows_equal(&a, 4, &c, 5, 3, 2));
        // Too short to hold the rows: not equal.
        assert!(!rows_equal(&a, 4, &b[..6], 5, 3, 2));
    }

    #[test]
    fn fits_the_ladder_top() {
        // Retina 16:10 (MacBook Pro 14") → 1080p box.
        assert_eq!(fit(3024, 1964, 1920, 1080), (1662, 1080));
        assert_eq!(fit(5120, 2880, 1920, 1080), (1920, 1080));
        // Small windows are not upscaled; odd sizes become even.
        assert_eq!(fit(801, 601, 1920, 1080), (800, 600));
        assert_eq!(fit(0, 10, 1920, 1080), (2, 2));
    }
}

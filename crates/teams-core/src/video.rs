//! Receiving other participants' video (docs/calling.md §16). The MP sends a camera or a
//! share only after a **source request**: "send roster source `sourceId` on my receive line
//! whose answer `x-source-streamid` is `streamMsid`, at most this size". The web client sends
//! it over the data channel (MCP `sr`, [`sr_message`]) once the MP's `ack` allows it, and only
//! falls back to `callAcceptance.links.applyChannelParameters` over HTTP when the handshake
//! fails ([`send_request`]; the MP accepted it but sent nothing in our test). `sourceId: -1`
//! stops a line.
//! Cameras take the first free main-video line (mids 2–10, as the web client picks them); a
//! share always goes on mid 11.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use crate::calling::{Call, post};
use crate::{Error, Result, Session};

/// Camera receive lines, in the order they are given out.
pub const CAMERA_MIDS: [&str; 9] = ["2", "3", "4", "5", "6", "7", "8", "9", "10"];
pub const SHARE_MID: &str = "11";

/// `controlVideoStreaming.sequenceNumber`: one counter for every `applyChannelParameters`
/// media parameter of the call (the web client's static `sequence`; our camera's
/// `maxVideoSendCapabilities.sequence-number` should use it too). It only has to grow.
pub static SEQUENCE: AtomicU32 = AtomicU32::new(0);

pub fn next_sequence() -> u32 {
    SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1
}

/// The web client's `max-mbps` steps (macroblocks per second); a request rounds up to one.
const MBPS_STEPS: [u32; 13] = [2812, 4218, 8437, 16875, 33750, 67500, 108000, 135000, 198000, 244800, 270000, 352500, 520000];

/// Receive sizes as macroblocks per frame (`max-fs`): 180p … 1080p (the web client's ladder).
pub const FS_180P: u32 = 240;
pub const FS_360P: u32 = 920;
pub const FS_540P: u32 = 2040;
pub const FS_720P: u32 = 3600;
pub const FS_1080P: u32 = 8160;

/// The camera size for `n` tiles shown at once (the web client's `multiviewResolutionLimits`:
/// 1 → 1080p, 2 → 720p, 3 → 540p, more → 360p), lowered further for small tiles (heights in
/// points; a Retina screen draws twice as many pixels).
pub fn camera_fs(n: usize, tile_height_pt: f32) -> u32 {
    let by_count = match n {
        0 | 1 => FS_1080P,
        2 => FS_720P,
        3 => FS_540P,
        _ => FS_360P,
    };
    let by_size = match tile_height_pt {
        h if h <= 120. => FS_180P,
        h if h <= 240. => FS_360P,
        h if h <= 400. => FS_540P,
        h if h <= 600. => FS_720P,
        _ => FS_1080P,
    };
    by_count.min(by_size)
}

/// `fmtParams` for a request: H.264 at most `max_fs` macroblocks at `fps`.
pub fn fmt_params(max_fs: u32, fps: u32) -> Value {
    let mbps = max_fs * fps;
    let mbps = MBPS_STEPS.iter().copied().find(|s| *s >= mbps).unwrap_or(MBPS_STEPS[MBPS_STEPS.len() - 1]);
    json!([{"max-fs": max_fs, "max-mbps": mbps, "max-fps": fps * 100, "profile-level-id": "64001f"}])
}

fn control_video_streaming(seq: u32, source: i64, stream_msid: u32, fmt: Value) -> Value {
    json!({"sequenceNumber": seq, "controlInfo": {"sourceId": source, "streamMsid": stream_msid, "fmtParams": fmt}})
}

/// The MCP `sr` message for `r` on the line whose answer `x-source-streamid` is `stream_msid`.
pub fn sr_message(r: &Request, stream_msid: u32) -> String {
    let source = r.source.map_or(-1, i64::from);
    json!({"type": "sr", "controlVideoStreaming": control_video_streaming(next_sequence(), source, stream_msid, fmt_params(r.max_fs, r.fps))}).to_string()
}

/// The `applyChannelParameters` body asking for `source` (`-1` = stop) on `mid`, whose
/// answer `x-source-streamid` is `stream_msid`.
pub fn source_request_body(mid: &str, seq: u32, source: i64, stream_msid: u32, fmt: Value) -> Value {
    let parameter = json!({"controlVideoStreaming": control_video_streaming(seq, source, stream_msid, fmt)});
    json!({"applyChannelParameters": {"multiChannelParameter": {"mids": [mid], "mediaParameter": parameter.to_string()}}})
}

/// POSTs `r` to `callAcceptance.links.applyChannelParameters`; `stream_msid` is the answer's
/// `x-source-streamid` of `r.mid`. Returns the response (200 `{code:0,…}` when applied).
pub async fn send_request(session: &Session, call: &Call, r: &Request, stream_msid: u32) -> Result<Value> {
    let url = call
        .acceptance
        .as_ref()
        .and_then(|a| a.links.get("applyChannelParameters")?.as_str())
        .ok_or(Error::Other("call: no applyChannelParameters link".into()))?;
    let source = r.source.map_or(-1, i64::from);
    post(session, &call.chain_id, url, &source_request_body(&r.mid, next_sequence(), source, stream_msid, fmt_params(r.max_fs, r.fps))).await
}

/// The older form of the same request (the web client's path when
/// `useApplyChannelParametersForSourceRequests` is off): POST `callAcceptance.links
/// .controlVideoStreaming`, `fmtParams` as an fmtp string, `control` start or stop.
pub fn legacy_request_body(seq: u32, source: i64, stream_msid: u32, max_fs: u32, fps: u32) -> Value {
    let f = &fmt_params(max_fs, fps)[0];
    let fmt = format!("max-fs={};max-mbps={};max-fps={}", f["max-fs"], f["max-mbps"], f["max-fps"]);
    let control = if source < 0 { "stop" } else { "start" };
    json!({"controlVideoStreaming": {"sequenceNumber": seq, "globalTimeStamp": global_timestamp(),
        "controlInfo": [{"control": control, "sourceId": source, "streamMsid": stream_msid, "fmtParams": fmt}]}})
}

/// `Date.toString()`-like, which the web client sends; the MP is not known to read it.
fn global_timestamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    secs.to_string()
}

/// POSTs `r` in the older form to `callAcceptance.links.controlVideoStreaming`.
pub async fn send_legacy_request(session: &Session, call: &Call, r: &Request, stream_msid: u32) -> Result<Value> {
    let url = call
        .acceptance
        .as_ref()
        .and_then(|a| a.links.get("controlVideoStreaming")?.as_str())
        .ok_or(Error::Other("call: no controlVideoStreaming link".into()))?;
    let source = r.source.map_or(-1, i64::from);
    post(session, &call.chain_id, url, &legacy_request_body(next_sequence(), source, stream_msid, r.max_fs, r.fps)).await
}

/// What the call screen wants to see: a source and the size it is drawn at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Want {
    pub source: u32,
    pub max_fs: u32,
}

/// A request to send: `source` `None` stops the line.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub mid: String,
    pub source: Option<u32>,
    pub max_fs: u32,
    pub fps: u32,
}

/// Which source each receive line carries.
#[derive(Debug, Default, Clone)]
pub struct Subscriptions {
    lines: BTreeMap<String, Want>,
}

impl Subscriptions {
    /// The line showing `source`.
    pub fn mid_of(&self, source: u32) -> Option<&str> {
        self.lines.iter().find(|(_, w)| w.source == source).map(|(m, _)| m.as_str())
    }

    /// Requests for every line as it is now (after MCP failed: again over HTTP).
    pub fn all(&self) -> Vec<Request> {
        self.lines.iter().map(|(m, w)| Request { mid: m.clone(), source: Some(w.source), max_fs: w.max_fs, fps: fps_for(m, w.max_fs) }).collect()
    }

    /// `source` per line.
    pub fn lines(&self) -> impl Iterator<Item = (&str, u32)> {
        self.lines.iter().map(|(m, w)| (m.as_str(), w.source))
    }

    /// Moves to `cameras` (at most nine, in display order) and `share`: sources that stay
    /// keep their line (only a size change is re-sent), lines of sources gone are stopped
    /// first, then new sources take the first free camera line.
    pub fn update(&mut self, cameras: &[Want], share: Option<Want>) -> Vec<Request> {
        let mut out = Vec::new();
        let cameras = &cameras[..cameras.len().min(CAMERA_MIDS.len())];
        // Stops.
        let keep = |mid: &str, w: &Want| if mid == SHARE_MID { share.is_some_and(|s| s.source == w.source) } else { cameras.iter().any(|c| c.source == w.source) };
        let gone: Vec<String> = self.lines.iter().filter(|(m, w)| !keep(m, w)).map(|(m, _)| m.clone()).collect();
        for mid in gone {
            let w = self.lines.remove(&mid).unwrap();
            out.push(Request { fps: fps_for(&mid, w.max_fs), mid, source: None, max_fs: w.max_fs });
        }
        // Changes and new ones.
        let wanted = cameras.iter().map(|c| (false, *c)).chain(share.map(|s| (true, s)));
        for (is_share, w) in wanted {
            let current = if is_share { self.lines.get(SHARE_MID).map(|_| SHARE_MID.to_string()) } else { self.mid_of(w.source).map(str::to_string) };
            let mid = match current {
                Some(mid) if self.lines[&mid] == w => continue,
                Some(mid) => mid,
                None if is_share => SHARE_MID.to_string(),
                None => match CAMERA_MIDS.iter().find(|m| !self.lines.contains_key(**m)) {
                    Some(m) => m.to_string(),
                    None => continue,
                },
            };
            self.lines.insert(mid.clone(), w);
            out.push(Request { fps: fps_for(&mid, w.max_fs), mid, source: Some(w.source), max_fs: w.max_fs });
        }
        out
    }
}

/// 15 fps for a share (the web client's sharing `max-fps` 1500) and tiny camera tiles, 30
/// for the other cameras (3000).
fn fps_for(mid: &str, max_fs: u32) -> u32 {
    if mid == SHARE_MID || max_fs <= FS_180P { 15 } else { 30 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(source: u32, max_fs: u32) -> Want {
        Want { source, max_fs }
    }

    #[test]
    fn request_body_matches_the_web_client() {
        let b = source_request_body("2", 7, 1003, 203, fmt_params(FS_720P, 30));
        assert_eq!(b["applyChannelParameters"]["multiChannelParameter"]["mids"], json!(["2"]));
        let p: Value = serde_json::from_str(b["applyChannelParameters"]["multiChannelParameter"]["mediaParameter"].as_str().unwrap()).unwrap();
        assert_eq!(
            p,
            json!({"controlVideoStreaming": {"sequenceNumber": 7, "controlInfo": {"sourceId": 1003, "streamMsid": 203,
                "fmtParams": [{"max-fs": 3600, "max-mbps": 108000, "max-fps": 3000, "profile-level-id": "64001f"}]}}})
        );
        // 360p30 rounds 27600 up to 33750; 1080p15 (a share) 122400 up to 135000.
        assert_eq!(fmt_params(FS_360P, 30)[0]["max-mbps"], 33750);
        assert_eq!(fmt_params(FS_1080P, 15)[0]["max-mbps"], 135000);
        assert_eq!(fmt_params(FS_1080P, 15)[0]["max-fps"], 1500);
        let sr: Value = serde_json::from_str(&sr_message(&Request { mid: "11".into(), source: Some(212), max_fs: FS_1080P, fps: 15 }, 425)).unwrap();
        assert_eq!(sr["type"], "sr");
        assert_eq!(sr["controlVideoStreaming"]["controlInfo"]["sourceId"], 212);
        assert_eq!(sr["controlVideoStreaming"]["controlInfo"]["streamMsid"], 425);
        assert_eq!(sr["controlVideoStreaming"]["controlInfo"]["fmtParams"][0]["max-fs"], 8160);
        let stop = source_request_body("2", 8, -1, 203, fmt_params(FS_720P, 30));
        assert!(stop["applyChannelParameters"]["multiChannelParameter"]["mediaParameter"].as_str().unwrap().contains(r#""sourceId":-1"#));
    }

    #[test]
    fn sizes_follow_the_tile_count_and_size() {
        assert_eq!(camera_fs(1, 900.), FS_1080P);
        assert_eq!(camera_fs(2, 900.), FS_720P);
        assert_eq!(camera_fs(3, 900.), FS_540P);
        assert_eq!(camera_fs(9, 900.), FS_360P);
        assert_eq!(camera_fs(1, 300.), FS_540P, "a small tile asks for less");
        assert_eq!(camera_fs(1, 200.), FS_360P);
        assert_eq!(camera_fs(1, 120.), FS_180P, "the strip under a share");
    }

    #[test]
    fn lines_are_kept_freed_and_reused() {
        let mut s = Subscriptions::default();
        let r = s.update(&[want(10, FS_720P), want(20, FS_720P)], None);
        assert_eq!(r.iter().map(|r| (r.mid.as_str(), r.source)).collect::<Vec<_>>(), vec![("2", Some(10)), ("3", Some(20))]);
        // Nothing changed: nothing sent.
        assert!(s.update(&[want(10, FS_720P), want(20, FS_720P)], None).is_empty());
        // 10 leaves, 30 starts its camera: 10's line is stopped, then reused.
        let r = s.update(&[want(20, FS_720P), want(30, FS_720P)], None);
        assert_eq!(r, vec![Request { mid: "2".into(), source: None, max_fs: FS_720P, fps: 30 }, Request { mid: "2".into(), source: Some(30), max_fs: FS_720P, fps: 30 }]);
        assert_eq!(s.mid_of(20), Some("3"));
        // A share goes on 11; the cameras shrink to the strip (a size change only).
        let r = s.update(&[want(20, FS_180P), want(30, FS_180P)], Some(want(212, FS_1080P)));
        assert_eq!(r.len(), 3);
        assert!(r.contains(&Request { mid: "11".into(), source: Some(212), max_fs: FS_1080P, fps: 15 }));
        assert!(r.contains(&Request { mid: "3".into(), source: Some(20), max_fs: FS_180P, fps: 15 }));
        // The share stops; then another one starts on the same line.
        let r = s.update(&[want(20, FS_180P), want(30, FS_180P)], None);
        assert_eq!(r, vec![Request { mid: "11".into(), source: None, max_fs: FS_1080P, fps: 15 }]);
        let r = s.update(&[want(20, FS_180P), want(30, FS_180P)], Some(want(312, FS_1080P)));
        assert_eq!(r, vec![Request { mid: "11".into(), source: Some(312), max_fs: FS_1080P, fps: 15 }]);
        assert_eq!(s.lines().count(), 3);
    }

    #[test]
    fn at_most_nine_cameras() {
        let mut s = Subscriptions::default();
        let many: Vec<Want> = (1..=12).map(|i| want(i, FS_360P)).collect();
        let r = s.update(&many, None);
        assert_eq!(r.len(), 9);
        assert_eq!(r.last().unwrap().mid, "10");
    }
}

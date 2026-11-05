//! MCP, the media control plane on the data channel (docs/calling.md §7 "Data channel / MCP",
//! §16). The web client opens one in-band (DCEP) SCTP channel, `main-channel`, sends `syn`
//! as soon as it opens, and the MP answers `ack` with the features both sides may use. Video
//! source requests (`sr`) go out only after that (queued until then); the HTTP form is a
//! fallback for a handshake that never completes.
//!
//! Each message is one frame: a 15-byte header (`0x10 | hdrLen >> 8`, `hdrLen & 0xff`,
//! `0x80 | dataId`, u16 sequence per dataId, u8 remaining fragments, u32 our data `sourceId`,
//! u8 recipient count, u32 recipient), then `0x01` and a JSON array of messages.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

const DATA_ID: u8 = 18;
const RECIPIENT_MP: u32 = 0xFFFF_FFFC;
/// Our data `sourceId` before it is known.
pub const UNKNOWN_SOURCE: u32 = 0xFFFF_FFFE;
const HEADER_LEN: usize = 15;
/// What we say we handle: the MP's dominant speaker history and bandwidth (ignored for now),
/// our source requests and their results (`sr_res`), the MP's requests for what we send
/// (`vdclc`, otherwise HTTP `call/controlVideoStreaming`), heartbeats both ways.
const CAPABILITIES: [&str; 6] = ["dsh", "bwe", "sr", "sr_res", "vdclc", "heartbeat"];
/// The web client gives up on the handshake after 5 s.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const HEARTBEAT: Duration = Duration::from_secs(1);

/// One frame around `json` (a JSON array of messages).
pub fn frame(seq: u16, source: u32, json: &str) -> Vec<u8> {
    let mut f = Vec::with_capacity(HEADER_LEN + 1 + json.len());
    f.extend_from_slice(&[0x10 | (HEADER_LEN >> 8) as u8, HEADER_LEN as u8, 0x80 | DATA_ID]);
    f.extend_from_slice(&seq.to_be_bytes());
    f.push(0);
    f.extend_from_slice(&source.to_be_bytes());
    f.push(1);
    f.extend_from_slice(&RECIPIENT_MP.to_be_bytes());
    f.push(0x01);
    f.extend_from_slice(json.as_bytes());
    f
}

/// The MCP messages in a received frame; empty for another dataId or a malformed frame.
pub fn parse(frame: &[u8]) -> Vec<Value> {
    if frame.len() < 3 {
        return vec![];
    }
    let header = (((frame[0] & 0x0F) as usize) << 8) | frame[1] as usize;
    let Some(body) = frame.get(header..).filter(|_| frame[2] & 0x7F == DATA_ID && header >= 11) else { return vec![] };
    match body.split_first() {
        Some((0x01, json)) => match serde_json::from_slice(json) {
            Ok(Value::Array(v)) => v,
            _ => vec![],
        },
        _ => vec![],
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum McpEvent {
    /// The MP's `ack`: `sr` can be sent. Its receive capabilities, for the log.
    Ready(Vec<String>),
    /// No usable handshake: the caller should send its source requests over HTTP.
    Unavailable(String),
}

/// The handshake, the `sr` queue and heartbeats. Returns frames to write to the channel.
pub struct Mcp {
    seq: u16,
    source: u32,
    opened: Option<Instant>,
    ready: bool,
    failed: bool,
    heartbeat: bool,
    next_heartbeat: Option<Instant>,
    queue: Vec<String>,
    /// The last `bwe`, to log only changes.
    bwe: Option<Value>,
    /// The MP's latest dominant speaker history (`dsh`), not yet taken.
    dominant: Option<Vec<u32>>,
    /// The MP's requests for our camera or share (`vdclc`): `sourceId` and `fmtParamsList`.
    requests: Vec<(u64, Vec<String>)>,
}

impl Mcp {
    /// `source`: our data line's roster `sourceId` (the answer's mid 12 `x-source-streamid`).
    pub fn new(source: Option<u32>) -> Self {
        Self { seq: 0, source: source.unwrap_or(UNKNOWN_SOURCE), opened: None, ready: false, failed: false, heartbeat: false, next_heartbeat: None, queue: vec![], bwe: None, dominant: None, requests: vec![] }
    }

    fn next(&mut self, messages: &[String]) -> Vec<u8> {
        let f = frame(self.seq, self.source, &format!("[{}]", messages.join(",")));
        self.seq = self.seq.wrapping_add(1);
        f
    }

    /// The channel opened: `syn`.
    pub fn on_open(&mut self, now: Instant) -> Vec<u8> {
        self.opened = Some(now);
        self.next(&[json!({"type": "syn", "client_capabilities": CAPABILITIES}).to_string()])
    }

    /// A frame from the MP: frames to send back, and what changed.
    pub fn on_data(&mut self, data: &[u8], now: Instant) -> (Vec<Vec<u8>>, Option<McpEvent>) {
        let mut out = Vec::new();
        let mut event = None;
        for m in parse(data) {
            match m.get("type").and_then(Value::as_str) {
                Some("ack") if !self.ready => {
                    let caps = |k: &str| -> Vec<String> {
                        m.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default()
                    };
                    log::info!("mcp: {m}");
                    let receive = caps("receive_capabilities");
                    self.heartbeat = caps("send_capabilities").iter().chain(&receive).any(|c| c == "heartbeat");
                    if receive.iter().any(|c| c == "sr") {
                        self.ready = true;
                        let queued = std::mem::take(&mut self.queue);
                        if !queued.is_empty() {
                            out.push(self.next(&queued));
                        }
                        self.next_heartbeat = self.heartbeat.then_some(now);
                        event = Some(McpEvent::Ready(receive));
                    } else {
                        self.failed = true;
                        event = Some(McpEvent::Unavailable(format!("ack without sr: {m}")));
                    }
                }
                Some("heartbeat") => log::trace!("mcp: {m}"),
                // The dominant speakers, newest first, as roster audio `sourceId`s.
                Some("dsh") => {
                    log::info!("mcp: {m}");
                    let history = m.get("history").and_then(Value::as_array).map(|h| h.iter().filter_map(|v| v.as_u64().map(|v| v as u32)).collect());
                    self.dominant = history.or(self.dominant.take());
                }
                // The MP's estimate of our downlink, which caps the video it forwards to us.
                Some("bwe") if self.bwe.as_ref() != Some(&m) => {
                    log::info!("mcp: {m}");
                    self.bwe = Some(m);
                }
                Some("bwe") => {}
                // What to send for one of our sources, as the HTTP callback says it (the web
                // client turns that into this shape); no reply.
                Some("vdclc") => {
                    log::info!("mcp: {m}");
                    let source = m.get("sourceId").and_then(|s| s.as_u64().or_else(|| s.as_str()?.parse().ok()));
                    let params = m.get("fmtParamsList").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).map(String::from).collect());
                    if let (Some(source), Some(params)) = (source, params) {
                        self.requests.push((source, params));
                    }
                }
                Some(_) => log::info!("mcp: {m}"),
                None => {}
            }
        }
        (out, event)
    }

    /// The dominant speaker history from the last `dsh`, once.
    pub fn take_dominant(&mut self) -> Option<Vec<u32>> {
        self.dominant.take()
    }

    /// The MP's `vdclc` requests since the last call, oldest first.
    pub fn take_requests(&mut self) -> Vec<(u64, Vec<String>)> {
        std::mem::take(&mut self.requests)
    }

    /// Queues or sends one `sr` message (its JSON object); `None` when MCP is unavailable.
    pub fn send(&mut self, message: String) -> Option<Vec<Vec<u8>>> {
        if self.failed {
            return None;
        }
        if !self.ready {
            self.queue.push(message);
            return Some(vec![]);
        }
        Some(vec![self.next(&[message])])
    }

    /// Heartbeats once agreed, and the handshake timeout.
    pub fn tick(&mut self, now: Instant) -> (Vec<Vec<u8>>, Option<McpEvent>) {
        if !self.ready && !self.failed && self.opened.is_some_and(|t| now.duration_since(t) >= HANDSHAKE_TIMEOUT) {
            self.failed = true;
            self.queue.clear();
            return (vec![], Some(McpEvent::Unavailable("no ack in 5 s".into())));
        }
        match self.next_heartbeat {
            Some(at) if now >= at => {
                self.next_heartbeat = Some(now + HEARTBEAT);
                (vec![self.next(&[json!({"type": "heartbeat", "state": 0}).to_string()])], None)
            }
            _ => (vec![], None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn frames_match_the_web_client() {
        // The web client's default `syn` before the roster: 73 bytes (§16).
        let f = frame(0, UNKNOWN_SOURCE, r#"[{"type":"syn","client_capabilities":["dsh","bwe","sr"]}]"#);
        assert_eq!(f.len(), 73);
        assert_eq!(hex(&f[..16]), "100f920000" .to_owned() + "00fffffffe01fffffffc01");
        // Its 48-byte heartbeat.
        assert_eq!(frame(5, 426, r#"[{"type":"heartbeat","state":0}]"#).len(), 48);
        assert_eq!(parse(&f), vec![json!({"type": "syn", "client_capabilities": ["dsh", "bwe", "sr"]})]);
        // Another dataId, or no 0x01 marker: not MCP.
        let mut other = f.clone();
        other[2] = 0x80 | 32;
        assert!(parse(&other).is_empty());
        assert!(parse(&f[..15]).is_empty());
    }

    #[test]
    fn requests_wait_for_the_ack() {
        let t0 = Instant::now();
        let mut m = Mcp::new(Some(426));
        let syn = m.on_open(t0);
        assert_eq!(parse(&syn)[0]["type"], "syn");
        assert_eq!(&syn[6..10], &426u32.to_be_bytes());
        assert_eq!(m.send(r#"{"type":"sr","n":1}"#.into()), Some(vec![]), "queued");
        let ack = frame(0, 1, r#"[{"type":"ack","send_capabilities":["dsh","bwe","heartbeat"],"receive_capabilities":["sr","heartbeat"]}]"#);
        let (out, ev) = m.on_data(&ack, t0);
        assert_eq!(ev, Some(McpEvent::Ready(vec!["sr".into(), "heartbeat".into()])));
        assert_eq!(out.len(), 1);
        assert_eq!(parse(&out[0]), vec![json!({"type": "sr", "n": 1})]);
        assert_eq!(u16::from_be_bytes([out[0][3], out[0][4]]), 1, "seq counts from the syn");
        // Then straight out, and heartbeats every second.
        assert_eq!(m.send(r#"{"type":"sr","n":2}"#.into()).unwrap().len(), 1);
        assert_eq!(parse(&m.tick(t0).0[0])[0]["type"], "heartbeat");
        assert!(m.tick(t0 + Duration::from_millis(500)).0.is_empty());
        assert_eq!(m.tick(t0 + HEARTBEAT).0.len(), 1);
    }

    #[test]
    fn no_ack_means_http() {
        let t0 = Instant::now();
        let mut m = Mcp::new(None);
        m.on_open(t0);
        m.send("{}".into());
        assert_eq!(m.tick(t0 + Duration::from_secs(4)).1, None);
        assert!(matches!(m.tick(t0 + HANDSHAKE_TIMEOUT).1, Some(McpEvent::Unavailable(_))));
        assert_eq!(m.send("{}".into()), None);
        // An ack without sr is as bad.
        let mut m = Mcp::new(None);
        m.on_open(t0);
        let ack = frame(0, 1, r#"[{"type":"ack","send_capabilities":[],"receive_capabilities":["dsh"]}]"#);
        assert!(matches!(m.on_data(&ack, t0).1, Some(McpEvent::Unavailable(_))));
    }

    #[test]
    fn video_requests_over_mcp() {
        let t0 = Instant::now();
        let mut m = Mcp::new(Some(426));
        assert!(parse(&m.on_open(t0))[0]["client_capabilities"].as_array().unwrap().contains(&json!("vdclc")));
        let f = frame(0, 1, r#"[{"type":"vdclc","sourceId":212,"fmtParamsList":["KeyFrame=1;max-br=378;max-fps=1500;max-fs=8160"]},{"type":"vdclc","sourceId":"202","fmtParamsList":[]}]"#);
        let (out, ev) = m.on_data(&f, t0);
        assert!(out.is_empty() && ev.is_none(), "no reply");
        assert_eq!(m.take_requests(), vec![(212, vec!["KeyFrame=1;max-br=378;max-fps=1500;max-fs=8160".to_string()]), (202, vec![])]);
        assert!(m.take_requests().is_empty());
    }

    #[test]
    fn dominant_speaker_history() {
        let t0 = Instant::now();
        let mut m = Mcp::new(Some(426));
        assert_eq!(m.take_dominant(), None);
        m.on_data(&frame(0, 1, r#"[{"type":"dsh","history":[840,201]}]"#), t0);
        assert_eq!(m.take_dominant(), Some(vec![840, 201]));
        assert_eq!(m.take_dominant(), None, "taken once");
    }
}

//! Call media (M10): ICE, DTLS-SRTP and RTP with the Teams media processor (MP), on str0m.
//!
//! str0m is sans-IO; [`Media::start`] runs it on its own thread with one UDP socket (our
//! single host candidate). Our MS-SDP offer stays the M9 builder in `teams_core::calling`;
//! it carries str0m's ICE credentials and DTLS fingerprint ([`Media::local`]). The MP's
//! answer is read by [`msdp::parse_answer`] and applied through str0m's Direct API, so no
//! standard SDP is exchanged with str0m. Audio (M11, [`audio`]): Opus both ways, a jitter
//! buffer and the devices through cpal. Screen sharing (M12): [`screen`] captures and encodes,
//! this thread packetizes ([`h264`]) and adapts ([`share`]) on mid 11. Video in (§16):
//! [`video`] depacketizes and decodes what the MP sends on mids 2–11. Our camera (§17):
//! [`webcam`] captures and encodes, [`camera`] adapts, mid 1. docs/calling.md §7, §9, §13–§17.

pub mod audio;
pub mod camera;
pub mod depacketize;
pub mod h264;
pub mod jitter;
pub mod mcp;
pub mod msdp;
pub mod opus;
#[cfg(target_os = "macos")]
pub mod screen;
#[cfg(target_os = "linux")]
#[path = "screen_linux.rs"]
pub mod screen;
pub mod share;
#[cfg(target_os = "macos")]
pub mod decode;
#[cfg(not(target_os = "macos"))]
#[path = "decode_sw.rs"]
pub mod decode;
pub mod effects;
pub mod segment;
pub mod speakers;
pub mod video;
#[cfg(target_os = "macos")]
pub mod webcam;
#[cfg(target_os = "linux")]
#[path = "webcam_linux.rs"]
pub mod webcam;
#[cfg(not(target_os = "macos"))]
pub mod encode_sw;
#[cfg(target_os = "linux")]
mod hw;
#[cfg(target_os = "linux")]
pub use hw::probe_child as va_probe_child;
#[cfg(target_os = "macos")]
mod vpio;

use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use str0m::bwe::{Bitrate, BweKind};
use str0m::channel::{ChannelConfig, ChannelId};
use str0m::ice::IceCreds;
use str0m::media::{KeyframeRequestKind, MediaKind, Pt};
use str0m::net::{Protocol, Receive};
use str0m::rtp::{Extension, RtpWrite, Ssrc};
use str0m::{Candidate, Event, Input, Output, Rtc};

/// The audio m-line (mid 0 in our offer).
const AUDIO_MID: &str = "0";
/// Opus, the same PT in our offer and the MP's answer.
const OPUS_PT: u8 = 111;
/// A 20 ms Opus frame of silence (TOC 0xF8: CELT fullband 20 ms, mono, one frame).
pub(crate) const OPUS_SILENCE: [u8; 3] = [0xF8, 0xFF, 0xFE];
const FRAME: Duration = Duration::from_millis(20);
/// The sharing m-line, and the MP's H.264 and RTX payload types on it (the MP answers with
/// its own PTs, the same in every answer so far: §7). str0m's codec config is fixed when the
/// engine is built, before the answer, so they are registered up front and checked later.
const SHARE_MID: &str = "11";
/// The data channel's m-line.
const DATA_MID: &str = "12";
const SHARE_PT: u8 = 107;
const SHARE_RTX_PT: u8 = 99;
/// Our camera's m-line; the MP answers the same H.264 PT 107 on it.
const CAMERA_MID: &str = "1";
const CAMERA_RID: &str = "1";
/// Our offer's H.264 PTs (packetization-mode 1) and their RTX: what the MP sends to us with.
const RECV_H264: [(u8, u8, u32); 3] = [(102, 103, 0x64001f), (108, 106, 0x42e01f), (116, 117, 0x4d001f)];
/// RTP payload budget per packet: under str0m's 1150-byte datagram target, after the RTP
/// header, extensions and the SRTP tag.
const VIDEO_MTU: usize = 1000;
const STATS_EVERY: Duration = Duration::from_secs(5);

/// What goes in our offer.
#[derive(Debug, Clone)]
pub struct Local {
    pub addr: SocketAddr,
    pub ufrag: String,
    pub pwd: String,
    /// `AA:BB:…` (SHA-256, without the `sha-256 ` prefix, as the offer builder wants it).
    pub fingerprint: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub udp_in: u64,
    pub udp_in_bytes: u64,
    pub udp_out: u64,
    /// Media thread loop turns (wakeups: packets, timers, encoded frames).
    pub wakeups: u64,
    /// Decrypted RTP packets on the audio line, and their payload bytes.
    pub audio_in: u64,
    pub audio_in_bytes: u64,
    /// Decrypted RTP packets on any other line (video, sharing).
    pub other_rtp_in: u64,
    pub audio_out: u64,
    pub audio: audio::AudioStats,
    pub share: ShareStats,
    pub camera: camera::CameraStats,
}

/// Screen sharing counters (cumulative while a share runs) and the latest estimates.
#[derive(Debug, Clone, Copy, Default)]
pub struct ShareStats {
    pub active: bool,
    /// Frames SCK delivered with new content, and unchanged (idle) ones.
    pub captured: u64,
    pub idle: u64,
    pub frames: u64,
    pub keyframes: u64,
    /// Keyframes of settled content (quality refresh), not asked for by the MP.
    pub refreshes: u64,
    pub packets: u64,
    pub bytes: u64,
    pub encode_errors: u64,
    pub dropped: u64,
    /// PLI and FIR received for our sharing SSRC (all, before throttling).
    pub keyframe_requests: u64,
    /// From str0m's egress stats of mid 11: NACKs received, and whether the MP's RTCP
    /// receiver reports for our SSRC arrive (`remote_packets` is what it says it got).
    pub nacks: u64,
    pub remote_reports: bool,
    pub remote_lost: u64,
    /// The MP's highest received sequence number (RR) for our SSRC, and our last one sent.
    pub remote_seq: u64,
    pub last_seq: u64,
    pub rtt_ms: u32,
    pub twcc_bps: u64,
    pub remb_bps: u64,
    pub target_bps: u32,
    pub target_fps: u32,
    /// Encoded frames dropped before the MP's first request.
    pub unasked: u64,
}

#[derive(Debug, Clone)]
pub enum MediaEvent {
    /// ICE connection state (`Checking`, `Connected`, `Disconnected`, ...).
    Ice(String),
    /// ICE connected and DTLS established; `remote` is where we last sent, `dtls` the version.
    Connected { remote: Option<SocketAddr>, dtls: String },
    Stats(Stats),
    /// We started or stopped talking (mic level, unmuted).
    Speaking(bool),
    /// A device could not be opened; the call goes on without it.
    AudioError(String),
    /// The capture stopped by itself (the shared window closed, permission revoked).
    ShareStopped(String),
    /// The MCP handshake on the data channel finished, or failed (source requests then go
    /// over HTTP).
    Mcp(mcp::McpEvent),
    /// The roster audio `sourceId`s talking now (the CSRCs of the MP's audio), on change.
    Talking(Vec<u32>),
    /// Received video, per line (mid), every [`STATS_EVERY`].
    VideoStats(Vec<(String, video::VideoStats)>),
    /// The engine stopped on its own (an error or ICE gave up).
    Closed(String),
}

/// A str0m instance and its socket, before the answer is known.
pub struct Media {
    rtc: Rtc,
    socket: UdpSocket,
    local: SocketAddr,
    audio_ssrc: u32,
    /// Our mid 11 SSRC and its RTX SSRC (the offer's `ssrc-group:FID`).
    share_ssrc: (u32, u32),
    /// The answer has our H.264 PT on mid 11.
    share_ok: bool,
    /// Our mid 1 SSRC and its RTX SSRC (the offer's `ssrc-group:FID`).
    camera_ssrc: (u32, u32),
    /// Where received video goes ([`Media::with_video`]); without it video is not received.
    video: Option<Arc<video::VideoFrames>>,
    /// The MP's video SSRC per receive line (from the answer's `ssrc-group:FID`).
    video_ssrcs: HashMap<Ssrc, String>,
    /// The data channel (MCP), opened with video in.
    mcp: Option<(ChannelId, mcp::Mcp)>,
    /// Encoders wake the media thread through this ([`share::Waker`]).
    wake: share::Waker,
}

impl Media {
    /// `socket` is our host candidate; `audio_ssrc` is the one in the offer's `x-ssrc-range`,
    /// `share_ssrc` the mid 11 SSRC and its RTX SSRC, `camera_ssrc` the same for mid 1.
    pub fn new(socket: UdpSocket, audio_ssrc: u32, share_ssrc: (u32, u32), camera_ssrc: (u32, u32)) -> Result<Self, String> {
        let local = socket.local_addr().map_err(|e| e.to_string())?;
        // RTP mode: we write and count packets ourselves. Extension ids as in our offer
        // (§7). BWE (TWCC) starts at the web client's `sendSideBWSeed`.
        let mut config = Rtc::builder()
            .set_rtp_mode(true)
            .clear_extension_map()
            .set_extension(2, Extension::AbsoluteSendTime)
            .set_extension(3, Extension::TransportSequenceNumber)
            .set_extension(4, Extension::RtpMid)
            .set_extension(10, Extension::RtpStreamId)
            .set_extension(11, Extension::RepairedRtpStreamId)
            .set_local_ice_credentials(IceCreds::new())
            .enable_bwe(Some(Bitrate::bps(share::START_BITRATE as u64)))
            .set_stats_interval(Some(STATS_EVERY))
            .clear_codecs()
            .enable_opus(true, false);
        config.codec_config().add_h264(SHARE_PT.into(), Some(SHARE_RTX_PT.into()), true, 0x42e01f);
        // Video in: the MP sends with the PTs of our offer, not of its answer (§16).
        for (pt, rtx, profile) in RECV_H264 {
            config.codec_config().add_h264(pt.into(), Some(rtx.into()), true, profile);
        }
        let mut rtc = config.build(Instant::now());
        // No video yet: keep the estimator from probing for bandwidth nobody uses.
        rtc.bwe().set_bitrate(Bitrate::ZERO, Bitrate::kbps(64));
        rtc.add_local_candidate(Candidate::host(local, "udp").map_err(|e| e.to_string())?);
        let wake = UdpSocket::bind((local.ip(), 0)).and_then(|w| w.connect(local).map(|_| w)).map_err(|e| format!("wake socket: {e}"))?;
        let wake = share::Waker(Some(Arc::new(wake)));
        Ok(Self { rtc, socket, local, audio_ssrc, share_ssrc, share_ok: false, camera_ssrc, video: None, video_ssrcs: HashMap::new(), mcp: None, wake })
    }

    /// Receive video on mids 2–11 into `frames` (§16).
    pub fn with_video(mut self, frames: Arc<video::VideoFrames>) -> Self {
        self.video = Some(frames);
        self
    }

    pub fn local(&mut self) -> Local {
        let api = self.rtc.direct_api();
        let creds = api.local_ice_credentials();
        let fp = api.local_dtls_fingerprint().to_string();
        Local {
            addr: self.local,
            ufrag: creds.ufrag,
            pwd: creds.pass,
            fingerprint: fp.split_once(' ').map(|(_, hex)| hex.to_string()).unwrap_or(fp),
        }
    }

    /// Applies the MP's answer and runs the engine on its own thread until [`Running::stop`].
    /// We are ICE-controlling (the offerer) and the DTLS client (the MP answers `passive`).
    /// `audio`: the devices, opening since Join (no audio until they are open: silence
    /// unmuted, nothing muted); `controls` are shared with the caller and with `audio`
    /// (volume, mute cue and mic level live).
    pub fn start(
        mut self,
        answer: &msdp::Answer,
        audio: audio::Opening,
        controls: Arc<audio::Controls>,
        on_event: impl FnMut(MediaEvent) + Send + 'static,
    ) -> Result<Running, String> {
        let candidates: Vec<Candidate> = answer
            .candidates
            .iter()
            .filter_map(|c| Candidate::from_sdp_string(c).ok())
            .filter(|c| c.proto() == Protocol::Udp && c.addr().is_ipv4() == self.local.is_ipv4())
            .collect();
        if candidates.is_empty() {
            return Err("answer: no UDP candidate we can reach".into());
        }
        let fingerprint = answer.fingerprint.parse().map_err(|e| format!("answer fingerprint: {e}"))?;
        for c in candidates {
            self.rtc.add_remote_candidate(c);
        }
        let mut api = self.rtc.direct_api();
        api.set_ice_controlling(true);
        api.set_remote_ice_credentials(IceCreds { ufrag: answer.ufrag.clone(), pass: answer.pwd.clone() });
        api.set_remote_fingerprint(fingerprint);
        api.start_dtls(answer.setup != "active").map_err(|e| e.to_string())?;
        api.declare_media(AUDIO_MID.into(), MediaKind::Audio);
        api.declare_stream_tx(self.audio_ssrc.into(), None, AUDIO_MID.into(), None);
        if let Some((first, last)) = answer.line(AUDIO_MID).and_then(|l| l.ssrc_range) {
            for ssrc in first..=last.min(first + 16) {
                api.expect_stream_rx(ssrc.into(), None, AUDIO_MID.into(), None);
            }
        }
        // Sharing: our stream on mid 11, sent only while sharing (§5f: the server learns it
        // from updateMediaDescriptions, the SDP line is negotiated up front).
        let share = answer.line(SHARE_MID);
        self.share_ok = share.is_some_and(|l| l.pt("H264") == Some(SHARE_PT));
        let share_source = share.and_then(|l| l.stream_id);
        if !self.share_ok {
            log::warn!("media: sharing unavailable, mid {SHARE_MID} answers {:?}", share.map(|l| &l.codecs));
        }
        api.declare_media(SHARE_MID.into(), MediaKind::Video);
        let tx = api.declare_stream_tx(self.share_ssrc.0.into(), Some(self.share_ssrc.1.into()), SHARE_MID.into(), None);
        tx.set_rtx_cache(1024, Duration::from_secs(3), None);
        // The camera: our stream on mid 1, sent only while it is on (the same reinviteless way).
        let camera_ok = answer.line(CAMERA_MID).is_some_and(|l| l.pt("H264") == Some(SHARE_PT));
        if !camera_ok {
            log::warn!("media: camera unavailable, mid {CAMERA_MID} answers {:?}", answer.line(CAMERA_MID).map(|l| &l.codecs));
        }
        api.declare_media(CAMERA_MID.into(), MediaKind::Video);
        // One simulcast layer, RID "1": the MP addresses mid 1's layers by RID (§17).
        let tx = api.declare_stream_tx(self.camera_ssrc.0.into(), Some(self.camera_ssrc.1.into()), CAMERA_MID.into(), Some(CAMERA_RID.into()));
        tx.set_rtx_cache(1024, Duration::from_secs(3), None);
        // Video in: each receive line's SSRC and RTX SSRC (str0m NACKs and unwraps RTX).
        if self.video.is_some() {
            for mid in video::RECV_MIDS {
                let Some((ssrc, rtx)) = answer.line(mid).and_then(|l| l.fid) else { continue };
                if mid != SHARE_MID {
                    api.declare_media(mid.into(), MediaKind::Video);
                }
                api.expect_stream_rx(ssrc.into(), Some(rtx.into()), mid.into(), None);
                self.video_ssrcs.insert(ssrc.into(), mid.to_string());
            }
            // The MP's downlink estimate (what it forwards to us) needs our transport-cc
            // feedback, as a browser always sends.
            api.enable_twcc_feedback();
            // MCP: we are the DTLS client, so the SCTP client too; one in-band channel.
            api.start_sctp(true);
            let id = api.create_data_channel(ChannelConfig { label: "main-channel".into(), ordered: true, ..Default::default() });
            self.mcp = Some((id, mcp::Mcp::new(answer.line(DATA_MID).and_then(|l| l.stream_id))));
        }
        #[cfg(unix)]
        self.socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        let wake = self.wake.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let (share_tx, share_rx) = std::sync::mpsc::channel();
        let (camera_tx, camera_rx) = std::sync::mpsc::channel();
        let (mcp_tx, mcp_rx) = std::sync::mpsc::channel();
        let share_ok = self.share_ok;
        let requests = Requests { share: share_tx.clone(), share_source, camera: camera_tx.clone() };
        let thread = std::thread::Builder::new()
            .name("media".into())
            .spawn({
                let (stop, controls, requests) = (stop.clone(), controls.clone(), requests.clone());
                move || self.run(&stop, audio, controls, share_rx, camera_rx, requests, mcp_rx, on_event)
            })
            .map_err(|e| e.to_string())?;
        Ok(Running { stop, controls, share: share_tx, share_ok, requests, camera: camera_tx, camera_ok, mcp: mcp_tx, wake, thread: Some(thread) })
    }

    /// The canonical str0m loop: drain `poll_output` to a timeout, then wait for one input
    /// (a packet, the timeout or our next audio frame) and feed it.
    fn run(
        mut self,
        stop: &AtomicBool,
        opening: audio::Opening,
        controls: Arc<audio::Controls>,
        share_cmds: Receiver<ShareCmd>,
        camera_cmds: Receiver<CameraCmd>,
        requests: Requests,
        mcp_cmds: Receiver<String>,
        mut on_event: impl FnMut(MediaEvent),
    ) -> Stats {
        let mut stats = Stats::default();
        let mut sharing: Option<Sharing> = None;
        // The MP's last request for our share (max-br, max-fps). It stands for the next share
        // in the call: the MP may not ask again when its viewers stayed subscribed (seen live
        // with the official client: every re-share stayed unasked, the viewer on a frozen frame).
        let mut share_request: Option<(Option<u32>, Option<u32>)> = None;
        let mut share_layers: Option<Vec<camera::Layer>> = None;
        let mut cam: Option<Camera> = None;
        let started = Instant::now();
        let mut opening = Some(opening);
        let mut pipeline: Option<audio::Pipeline> = None;
        let (mut first_in, mut first_out) = (false, false);
        let mut speaking = false;
        let mut receive = self.video.clone().map(video::Receive::new);
        let mut talking = speakers::Speakers::default();
        // Debug aid: incoming RTP by (SSRC, PT), from the clear SRTP header.
        let mut seen: HashMap<(u32, u8), u64> = HashMap::new();
        let mut buf = vec![0u8; 2000];
        let woken_by = self.wake.0.as_ref().and_then(|w| w.local_addr().ok());
        let mut connected = false;
        let mut next_frame = Instant::now();
        let mut next_stats = Instant::now() + STATS_EVERY;
        let mut remote = None;
        let mut audio_rtp = AudioRtp::new(rand::random(), rand::random());
        // Mid 11's numbering outlives each share (one SSRC and SRTP context for the call).
        let mut share_rtp = share::RtpClock::new(rand::random(), rand::random(), Instant::now());
        // The same for mid 1 across camera-ons.
        let mut camera_rtp = share::RtpClock::new(rand::random(), rand::random(), Instant::now());
        while !stop.load(Ordering::Relaxed) {
            stats.wakeups += 1;
            if let Some(o) = opening.take_if(|o| o.is_ready()) {
                match o.finish() {
                    Ok((p, errors)) => {
                        errors.into_iter().for_each(|e| on_event(MediaEvent::AudioError(e)));
                        pipeline = Some(p);
                    }
                    Err(e) => on_event(MediaEvent::AudioError(e)),
                }
                log::info!(target: "join", "media: +{} ms audio devices ready", started.elapsed().as_millis());
            }
            let timeout = loop {
                match self.rtc.poll_output() {
                    Ok(Output::Timeout(t)) => break t,
                    Ok(Output::Transmit(t)) => {
                        if self.socket.send_to(&t.contents, t.destination).is_ok() {
                            stats.udp_out += 1;
                            remote = Some(t.destination);
                        }
                    }
                    Ok(Output::Event(e)) => match e {
                        Event::IceConnectionStateChange(s) => {
                            log::info!(target: "join", "media: +{} ms ICE {s:?}", started.elapsed().as_millis());
                            on_event(MediaEvent::Ice(format!("{s:?}")))
                        }
                        Event::Connected => {
                            log::info!(target: "join", "media: +{} ms DTLS connected", started.elapsed().as_millis());
                            connected = true;
                            next_frame = Instant::now();
                            let dtls = self.rtc.direct_api().dtls_protocol_version().map(|v| format!("{v:?}")).unwrap_or_default();
                            on_event(MediaEvent::Connected { remote, dtls });
                        }
                        Event::KeyframeRequest(r) if r.mid == CAMERA_MID.into() => {
                            stats.camera.keyframe_requests += 1;
                            if let Some(c) = &mut cam {
                                c.adapter.request_keyframe();
                            }
                        }
                        Event::KeyframeRequest(r) if r.mid == SHARE_MID.into() => {
                            stats.share.keyframe_requests += 1;
                            if let Some(sh) = &mut sharing {
                                sh.adapter.request_keyframe();
                            }
                        }
                        Event::EgressBitrateEstimate(BweKind::Twcc { estimate, .. }) => {
                            stats.share.twcc_bps = estimate.as_u64();
                            if let Some(sh) = &mut sharing {
                                sh.adapter.on_twcc(estimate.as_u64());
                            }
                            if let Some(c) = &mut cam {
                                c.adapter.on_twcc(estimate.as_u64());
                            }
                        }
                        Event::EgressBitrateEstimate(BweKind::Remb { estimate, mid }) if mid == CAMERA_MID.into() => {
                            stats.camera.remb_bps = estimate.as_u64();
                            if let Some(c) = &mut cam {
                                c.adapter.on_remb(estimate.as_u64());
                            }
                        }
                        Event::MediaEgressStats(e) if e.mid == CAMERA_MID.into() => {
                            stats.camera.nacks = e.nacks;
                            stats.camera.remote_reports |= e.remote.is_some();
                            stats.camera.remote_lost = e.remote.as_ref().map(|r| r.packets_lost).unwrap_or(0);
                            stats.camera.remote_seq = e.remote.as_ref().map(|r| *r.maximum_sequence_number).unwrap_or(0);
                            stats.camera.rtt_ms = e.rtt.map(|d| d.as_millis() as u32).unwrap_or(0);
                        }
                        Event::EgressBitrateEstimate(BweKind::Remb { estimate, mid }) if mid == SHARE_MID.into() => {
                            stats.share.remb_bps = estimate.as_u64();
                            if let Some(sh) = &mut sharing {
                                sh.adapter.on_remb(estimate.as_u64());
                            }
                        }
                        Event::MediaEgressStats(e) if e.mid == SHARE_MID.into() => {
                            stats.share.nacks = e.nacks;
                            stats.share.remote_reports |= e.remote.is_some();
                            stats.share.remote_lost = e.remote.as_ref().map(|r| r.packets_lost).unwrap_or(0);
                            stats.share.remote_seq = e.remote.as_ref().map(|r| *r.maximum_sequence_number).unwrap_or(0);
                            stats.share.rtt_ms = e.rtt.map(|d| d.as_millis() as u32).unwrap_or(0);
                        }
                        Event::ChannelOpen(id, _) if self.mcp.as_ref().is_some_and(|(c, _)| *c == id) => {
                            let frame = self.mcp.as_mut().map(|(_, m)| m.on_open(Instant::now()));
                            self.write_mcp(frame.into_iter().collect());
                        }
                        Event::ChannelData(d) if self.mcp.as_ref().is_some_and(|(c, _)| *c == d.id) => {
                            if let Some((out, ev)) = self.mcp.as_mut().map(|(_, m)| m.on_data(&d.data, Instant::now())) {
                                if let Some(history) = self.mcp.as_mut().and_then(|(_, m)| m.take_dominant()) {
                                    talking.on_dominant(&history);
                                }
                                for (source, params) in self.mcp.as_mut().map(|(_, m)| m.take_requests()).unwrap_or_default() {
                                    requests.route(source, params.iter().map(|p| camera::Layer::parse(p)).collect());
                                }
                                self.write_mcp(out);
                                ev.into_iter().for_each(|e| on_event(MediaEvent::Mcp(e)));
                            }
                        }
                        Event::RtpPacket(p) => {
                            if p.header.payload_type == Pt::from(OPUS_PT) || self.audio_rx(p.header.ssrc) {
                                stats.audio_in += 1;
                                stats.audio_in_bytes += p.payload.len() as u64;
                                talking.on_packet(&p.header.csrc[..p.header.csrc_count.min(15)], Instant::now());
                                if let Some(pl) = pipeline.as_mut().filter(|_| p.header.payload_type == Pt::from(OPUS_PT)) {
                                    pl.receive(*p.seq_no, &p.payload);
                                }
                            } else if let (Some(rx), Some(mid)) = (&mut receive, self.video_ssrcs.get(&p.header.ssrc)) {
                                let csrc = (p.header.csrc_count > 0).then_some(p.header.csrc[0]);
                                rx.on_packet(mid, *p.seq_no, p.header.timestamp, p.header.marker, csrc, &p.payload, Instant::now());
                            } else {
                                stats.other_rtp_in += 1;
                            }
                        }
                        _ => {}
                    },
                    Err(e) => {
                        on_event(MediaEvent::Closed(e.to_string()));
                        return stats;
                    }
                }
            };
            if !self.rtc.is_alive() {
                on_event(MediaEvent::Closed("ICE disconnected".into()));
                return stats;
            }
            let now = Instant::now();
            let video_was = (sharing.is_some(), cam.is_some());
            match share_cmds.try_recv() {
                Ok(ShareCmd::Start(mut sh)) => {
                    stats.share = ShareStats { active: true, ..Default::default() };
                    if let Some((max_br, max_fps)) = share_request {
                        sh.adapter.on_request(max_br, max_fps, true);
                    }
                    sharing = Some(*sh);
                }
                Ok(ShareCmd::Stop) => {
                    sharing = None;
                    stats.share.active = false;
                }
                Ok(ShareCmd::Request(layers)) => {
                    let top = |f: fn(&camera::Layer) -> Option<u32>| layers.iter().filter_map(f).max();
                    share_request = Some((top(|l| l.max_br), top(|l| l.max_fps)));
                    let keyframe = camera::wants_keyframe(share_layers.as_deref(), &layers);
                    if let Some(sh) = &mut sharing {
                        sh.adapter.on_request(top(|l| l.max_br), top(|l| l.max_fps), keyframe);
                        let t = sh.adapter.target();
                        log::info!("media: share request: max-fs {:?}, now {} kbit/s at {} fps", top(|l| l.max_fs), t.bitrate / 1000, t.fps);
                    }
                    share_layers = Some(layers);
                }
                Err(_) => {}
            }
            match camera_cmds.try_recv() {
                Ok(CameraCmd::Start(c)) => {
                    stats.camera.active = true;
                    cam = Some(*c);
                }
                Ok(CameraCmd::Stop) => {
                    cam = None;
                    stats.camera.active = false;
                }
                Ok(CameraCmd::Request(layers)) => {
                    stats.camera.requests += 1;
                    if let Some(other) = layers.iter().filter_map(|l| l.ssrc).find(|s| *s != self.camera_ssrc.0) {
                        log::warn!("media: the MP asks for our camera on SSRC {other}, we send {}", self.camera_ssrc.0);
                    }
                    if let Some(c) = &mut cam {
                        c.adapter.on_request(&layers);
                        let t = c.adapter.target();
                        log::info!("media: camera request: max-fs {}, now {} kbit/s at {} fps", c.adapter.max_fs(), t.bitrate / 1000, t.fps);
                    }
                }
                Err(_) => {}
            }
            if video_was != (sharing.is_some(), cam.is_some()) {
                // Probe up to what the video sent needs; the estimate drives the encoders.
                // No video: keep the estimator from probing for bandwidth nobody uses.
                let max = sharing.as_ref().map_or(0, |sh| sh.adapter.max_bitrate()) + cam.as_ref().map_or(0, |_| camera::MAX_BITRATE);
                let min = if max > 0 { Bitrate::bps(share::MIN_BITRATE as u64) } else { Bitrate::ZERO };
                self.rtc.bwe().set_bitrate(min, if max > 0 { Bitrate::bps(max as u64) } else { Bitrate::kbps(64) });
            }
            if let Some(c) = &mut cam {
                let target = c.adapter.target();
                c.controls.max_fs.store(c.adapter.max_fs(), Ordering::Relaxed);
                c.controls.rate.bitrate.store(target.bitrate, Ordering::Relaxed);
                c.controls.rate.fps.store(target.fps, Ordering::Relaxed);
                if c.adapter.take_keyframe(now) {
                    c.controls.rate.keyframe.store(true, Ordering::Relaxed);
                }
                (stats.camera.target_bps, stats.camera.target_fps) = (target.bitrate, target.fps);
                if let Ok(frame) = c.frames.try_recv() {
                    let n = send_h264(&mut self.rtc, self.camera_ssrc.0, &mut camera_rtp, &frame, now);
                    stats.camera.frames += 1;
                    stats.camera.keyframes += frame.keyframe as u64;
                    stats.camera.packets += n as u64;
                    stats.camera.last_seq = camera_rtp.last_seq();
                    stats.camera.bytes += frame.data.len() as u64;
                    continue;
                }
            }
            if let Some(sh) = &mut sharing {
                let target = sh.adapter.target();
                sh.controls.bitrate.store(target.bitrate, Ordering::Relaxed);
                sh.controls.fps.store(target.fps, Ordering::Relaxed);
                if sh.adapter.take_keyframe(now) {
                    sh.controls.keyframe.store(true, Ordering::Relaxed);
                }
                (stats.share.target_bps, stats.share.target_fps) = (target.bitrate, target.fps);
                if let Some(why) = sh.capture_stopped() {
                    log::warn!("media: the share's capture stopped: {why}");
                    on_event(MediaEvent::ShareStopped(why));
                    sharing = None;
                    stats.share.active = false;
                    continue;
                }
                // One encoded frame per drain, like the audio frame below; none before the MP
                // asks for the share, like the web client (§19).
                if let Ok(frame) = sh.frames.try_recv() {
                    if !sh.adapter.asked() {
                        stats.share.unasked += 1;
                        // About 10 s at the unasked 5 fps: nothing reaches the viewers.
                        if stats.share.unasked == 50 {
                            log::warn!("media: the MP has not asked for our share yet, its frames are dropped");
                        }
                        continue;
                    }
                    let n = sh.send(&mut self.rtc, self.share_ssrc.0, &mut share_rtp, &frame, now);
                    stats.share.frames += 1;
                    stats.share.keyframes += frame.keyframe as u64;
                    stats.share.packets += n as u64;
                    stats.share.last_seq = share_rtp.last_seq();
                    stats.share.bytes += frame.data.len() as u64;
                    continue;
                }
            }
            if let Some(t) = talking.poll(now) {
                on_event(MediaEvent::Talking(t));
            }
            if let Some((_, m)) = &mut self.mcp {
                let (mut out, ev) = m.tick(now);
                while let Ok(msg) = mcp_cmds.try_recv() {
                    match m.send(msg) {
                        Some(frames) => out.extend(frames),
                        None => on_event(MediaEvent::Mcp(mcp::McpEvent::Unavailable("not connected".into()))),
                    }
                }
                self.write_mcp(out);
                ev.into_iter().for_each(|e| on_event(MediaEvent::Mcp(e)));
            }
            if let Some(rx) = &mut receive {
                rx.tick(now);
                for mid in rx.keyframe_requests() {
                    if let Some(s) = self.rtc.direct_api().stream_rx_by_mid(mid.as_str().into(), None) {
                        s.request_keyframe(KeyframeRequestKind::Pli);
                    }
                }
            }
            if now >= next_stats {
                next_stats = now + STATS_EVERY;
                if let Some(rx) = &receive {
                    on_event(MediaEvent::VideoStats(rx.stats()));
                }
                if !seen.is_empty() {
                    let mut v: Vec<_> = seen.drain().collect();
                    v.sort();
                    log::debug!("media: rtp in (ssrc, pt) -> packets: {v:?}");
                }
                if let Some(p) = &mut pipeline {
                    stats.audio = p.take_stats();
                }
                if let Some(sh) = &sharing {
                    sh.capture_stats(&mut stats.share);
                }
                if let Some(c) = &cam {
                    c.capture_stats(&mut stats.camera);
                }
                on_event(MediaEvent::Stats(stats));
            }
            // One mutation per drain: our audio frame, a packet, or the timeout.
            if connected && now >= next_frame {
                next_frame += FRAME;
                let packet = match &mut pipeline {
                    Some(p) => {
                        p.playout();
                        let (packet, talking) = p.next_packet();
                        if talking != speaking {
                            speaking = talking;
                            on_event(MediaEvent::Speaking(talking));
                        }
                        packet
                    }
                    // No devices (yet): silence, nothing while muted.
                    None => (!controls.muted.load(Ordering::Relaxed)).then(|| OPUS_SILENCE.to_vec()),
                };
                if let Some(packet) = packet {
                    let (seq, ts, marker) = audio_rtp.send();
                    if let Some(tx) = self.rtc.direct_api().stream_tx(&Ssrc::from(self.audio_ssrc)) {
                            tx.write_rtp(RtpWrite::new(OPUS_PT.into(), seq.into(), ts, now, packet).marker(marker));
                        stats.audio_out += 1;
                        if !std::mem::replace(&mut first_out, true) {
                            log::info!(target: "join", "media: +{} ms first RTP out", started.elapsed().as_millis());
                        }
                    }
                }
                audio_rtp.tick();
                continue;
            }
            let mut wake = timeout.min(next_stats);
            if connected {
                wake = wake.min(next_frame);
            }
            // Encoded frames come with a wake datagram ([`share::FrameTx`]), so no polling.
            let wait = wake.saturating_duration_since(now).clamp(Duration::from_millis(1), Duration::from_millis(50));
            let input = match recv(&self.socket, &mut buf, wait) {
                Ok((_, source)) if Some(source) == woken_by => continue,
                Ok((n, source)) => {
                    stats.udp_in += 1;
                    stats.udp_in_bytes += n as u64;
                    // RTP, not RTCP (PT 64–95 with the marker bit) nor STUN/DTLS.
                    let rtp = n >= 12 && buf[0] >> 6 == 2 && !(64..96).contains(&(buf[1] & 0x7F));
                    if rtp && !std::mem::replace(&mut first_in, true) {
                        log::info!(target: "join", "media: +{} ms first RTP in", started.elapsed().as_millis());
                    }
                    if rtp && log::log_enabled!(log::Level::Debug) {
                        *seen.entry((u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]), buf[1] & 0x7F)).or_default() += 1;
                    }
                    let Ok(contents) = buf[..n].try_into() else { continue };
                    Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: self.local, contents })
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => Input::Timeout(Instant::now()),
                Err(e) => {
                    on_event(MediaEvent::Closed(e.to_string()));
                    return stats;
                }
            };
            if let Err(e) = self.rtc.handle_input(input) {
                log::debug!("media: input rejected: {e}");
            }
        }
        let _ = self.rtc.close();
        if let Some(p) = &mut pipeline {
            stats.audio = p.take_stats();
        }
        stats
    }

    fn write_mcp(&mut self, frames: Vec<Vec<u8>>) {
        let Some(id) = self.mcp.as_ref().map(|(c, _)| *c) else { return };
        for f in frames {
            match self.rtc.channel(id) {
                Some(mut ch) => {
                    if let Err(e) = ch.write(true, &f) {
                        log::warn!("mcp: write: {e}");
                    }
                }
                None => log::warn!("mcp: channel not open"),
            }
        }
    }

    fn audio_rx(&mut self, ssrc: Ssrc) -> bool {
        self.rtc.direct_api().stream_rx_by_mid(AUDIO_MID.into(), None).is_some_and(|s| s.ssrc() == ssrc)
    }
}

/// Where the MP's requests for what we send go (HTTP `call/controlVideoStreaming` or MCP
/// `vdclc`), by the `sourceId` they name: our share's (the answer's mid 11
/// `x-source-streamid`) to the share, any other to the camera.
#[derive(Clone)]
struct Requests {
    share: Sender<ShareCmd>,
    share_source: Option<u32>,
    camera: Sender<CameraCmd>,
}

impl Requests {
    fn route(&self, source: u64, layers: Vec<camera::Layer>) {
        if self.share_source.is_some_and(|s| s as u64 == source) {
            let _ = self.share.send(ShareCmd::Request(layers));
        } else {
            let _ = self.camera.send(CameraCmd::Request(layers));
        }
    }
}

enum ShareCmd {
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    Start(Box<Sharing>),
    Stop,
    /// The MP's `controlVideoStreaming` for our share.
    Request(Vec<camera::Layer>),
}

/// One share on the media thread: the capture, its encoded frames and the adapter.
struct Sharing {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    capture: screen::Capture,
    frames: Receiver<share::Encoded>,
    controls: Arc<share::Controls>,
    adapter: share::Adapter,
}

impl Sharing {
    /// Packetizes one access unit onto our mid 11 stream; returns the packet count.
    fn send(&mut self, rtc: &mut Rtc, ssrc: u32, rtp: &mut share::RtpClock, frame: &share::Encoded, now: Instant) -> usize {
        send_h264(rtc, ssrc, rtp, frame, now)
    }

    fn capture_stopped(&self) -> Option<String> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        return self.capture.stopped();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        None
    }

    #[allow(unused_variables)]
    fn capture_stats(&self, s: &mut ShareStats) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let c = self.capture.stats();
            s.captured = c.complete.load(Ordering::Relaxed);
            s.idle = c.idle.load(Ordering::Relaxed);
            s.encode_errors = c.encode_errors.load(Ordering::Relaxed);
            s.dropped = c.dropped.load(Ordering::Relaxed);
            s.refreshes = c.refreshes.load(Ordering::Relaxed);
        }
    }
}

/// One datagram, waiting at most `wait`: the socket is non-blocking and `poll` waits, so a
/// wait costs no `setsockopt` (a read timeout per wait did, hundreds of times a second).
#[cfg(unix)]
fn recv(socket: &UdpSocket, buf: &mut [u8], wait: Duration) -> std::io::Result<(usize, SocketAddr)> {
    use std::os::fd::AsRawFd;
    match socket.recv_from(buf) {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
            let mut fd = libc::pollfd { fd: socket.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let ms = wait.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32;
            if unsafe { libc::poll(&mut fd, 1, ms) } > 0 { socket.recv_from(buf) } else { Err(e) }
        }
        r => r,
    }
}

#[cfg(not(unix))]
fn recv(socket: &UdpSocket, buf: &mut [u8], wait: Duration) -> std::io::Result<(usize, SocketAddr)> {
    socket.set_read_timeout(Some(wait))?;
    socket.recv_from(buf)
}

/// Packetizes one H.264 access unit onto our stream `ssrc` (PT 107); returns the packet count.
/// Our Opus numbering: the timestamp follows the 20 ms clock whether a frame is sent or
/// not (muted frames are not), the sequence number only counts sent packets, and the first
/// packet after a gap carries the marker bit (start of a talkspurt, RFC 3551 §4.1).
struct AudioRtp {
    seq: u64,
    ts: u32,
    last_sent: Option<u32>,
}

impl AudioRtp {
    fn new(seq: u16, ts: u32) -> Self {
        Self { seq: seq as u64, ts, last_sent: None }
    }

    /// (sequence number, timestamp, marker) for this frame's packet.
    fn send(&mut self) -> (u64, u32, bool) {
        let marker = self.last_sent.is_some_and(|t| t.wrapping_add(960) != self.ts);
        self.last_sent = Some(self.ts);
        self.seq += 1;
        (self.seq - 1, self.ts, marker)
    }

    /// The end of a 20 ms frame, sent or not.
    fn tick(&mut self) {
        self.ts = self.ts.wrapping_add(960);
    }
}

fn send_h264(rtc: &mut Rtc, ssrc: u32, rtp: &mut share::RtpClock, frame: &share::Encoded, now: Instant) -> usize {
    let nalus = h264::avcc_nalus(&frame.data);
    let payloads = h264::packetize(&nalus, VIDEO_MTU);
    let ts = rtp.timestamp(frame.at);
    let mut api = rtc.direct_api();
    let Some(tx) = api.stream_tx(&Ssrc::from(ssrc)) else { return 0 };
    let n = payloads.len();
    for (i, p) in payloads.into_iter().enumerate() {
        tx.write_rtp(RtpWrite::new(SHARE_PT.into(), rtp.next_seq().into(), ts, now, p).marker(i + 1 == n).nackable(true));
    }
    n
}

enum CameraCmd {
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    Start(Box<Camera>),
    Stop,
    /// The MP's `controlVideoStreaming` for our camera.
    Request(Vec<camera::Layer>),
}

/// Our camera on the media thread: the capture, its encoded frames and the adapter.
struct Camera {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    capture: webcam::Capture,
    frames: Receiver<share::Encoded>,
    controls: Arc<camera::Controls>,
    adapter: camera::Adapter,
}

impl Camera {
    #[allow(unused_variables)]
    fn capture_stats(&self, s: &mut camera::CameraStats) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let c = self.capture.stats();
            s.captured = c.complete.load(Ordering::Relaxed);
            s.encode_errors = c.encode_errors.load(Ordering::Relaxed);
            s.dropped = c.dropped.load(Ordering::Relaxed);
        }
    }
}

/// The media thread; stopping it closes DTLS and returns the final counters.
pub struct Running {
    stop: Arc<AtomicBool>,
    controls: Arc<audio::Controls>,
    share: Sender<ShareCmd>,
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    share_ok: bool,
    /// Routes the MP's requests for our share and camera.
    requests: Requests,
    camera: Sender<CameraCmd>,
    camera_ok: bool,
    /// MCP messages (JSON objects) for the data channel.
    mcp: Sender<String>,
    wake: share::Waker,
    thread: Option<JoinHandle<Stats>>,
}

/// Turns the camera on from any thread ([`Running::camera_start`]).
pub struct CameraStart {
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    camera_ok: bool,
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    wake: share::Waker,
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    camera: Sender<CameraCmd>,
}

impl CameraStart {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn run(self, source: &webcam::Source, preview: camera::PreviewSlot) -> Result<(), String> {
        if !self.camera_ok {
            return Err("the media processor did not accept H.264 on the camera line".into());
        }
        let controls = Arc::new(camera::Controls::default());
        let (tx, frames) = std::sync::mpsc::channel();
        let capture = webcam::Capture::start(source, controls.clone(), share::FrameTx::new(tx, self.wake), preview)?;
        let cam = Camera { capture, frames, controls, adapter: camera::Adapter::default() };
        self.camera.send(CameraCmd::Start(Box::new(cam))).map_err(|_| "media stopped".to_string())
    }
}

impl Running {
    /// Starts capturing and sending `source` on mid 11 within the `quality` caps and returns
    /// the encoded size. The signaling (`Call::start_sharing`) follows once this succeeds.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn start_share(&self, source: &screen::Source, quality: share::Quality) -> Result<(u32, u32), String> {
        if !self.share_ok {
            return Err("the media processor did not accept H.264 on the sharing line".into());
        }
        let controls = Arc::new(share::Controls::default());
        let (tx, frames) = std::sync::mpsc::channel();
        let capture = screen::Capture::start(source, quality.max_size, controls.clone(), share::FrameTx::new(tx, self.wake.clone()))?;
        let size = capture.size;
        let sharing = Sharing {
            capture,
            frames,
            controls,
            adapter: share::Adapter::new(share::ceiling(size, quality.max_fps), quality.max_fps),
        };
        self.share.send(ShareCmd::Start(Box::new(sharing))).map_err(|_| "media stopped".to_string())?;
        Ok(size)
    }

    /// Stops the capture (on the media thread, which drops it).
    pub fn stop_share(&self) {
        let _ = self.share.send(ShareCmd::Stop);
    }

    /// Turns the camera on: captures `source` and sends it on mid 1, with the mirrored preview
    /// in `preview`. The signaling (`Call::start_camera`) follows once this succeeds.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn start_camera(&self, source: &webcam::Source, preview: camera::PreviewSlot) -> Result<(), String> {
        self.camera_start().run(source, preview)
    }

    /// [`Self::start_camera`] for another thread: opening the device takes about a second.
    pub fn camera_start(&self) -> CameraStart {
        CameraStart { camera_ok: self.camera_ok, wake: self.wake.clone(), camera: self.camera.clone() }
    }

    /// Turns the camera off: the media thread drops the capture, which stops the device.
    pub fn stop_camera(&self) {
        let _ = self.camera.send(CameraCmd::Stop);
    }

    /// The MP's layer request (`call/controlVideoStreaming`) for our share or camera, by the
    /// `sourceId` it names.
    pub fn video_request(&self, source: u64, layers: Vec<camera::Layer>) {
        self.requests.route(source, layers);
    }

    /// Sends one MCP message (a JSON object, e.g. a source request) once the handshake is
    /// done; [`MediaEvent::Mcp`] says when it can't be.
    pub fn send_mcp(&self, message: String) {
        let _ = self.mcp.send(message);
    }

    /// Muted, we send no audio packets (the server learns it from `updateEndpointState`).
    pub fn set_muted(&self, muted: bool) {
        self.controls.muted.store(muted, Ordering::Relaxed);
    }

    /// Echo cancellation reopens the devices on the next frame; noise suppression is instant.
    pub fn set_processing(&self, p: audio::Processing) {
        self.controls.set_processing(p);
    }

    /// Another mic and speaker (cpal ids): reopened on the next frame.
    pub fn set_devices(&self, mic: Option<String>, speaker: Option<String>) {
        *self.controls.devices.lock().unwrap() = Some((mic, speaker));
    }

    pub fn stop(mut self) -> Stats {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().and_then(|t| t.join().ok()).unwrap_or_default()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_rtp_after_a_mute_gap() {
        let mut rtp = AudioRtp::new(u16::MAX, u32::MAX - 959);
        assert_eq!(rtp.send(), (65_535, u32::MAX - 959, false));
        rtp.tick();
        assert_eq!(rtp.send(), (65_536, 0, false));
        rtp.tick();
        // 50 frames muted (1 s): nothing sent, the timestamp keeps up with the clock.
        for _ in 0..50 {
            rtp.tick();
        }
        assert_eq!(rtp.send(), (65_537, 51 * 960, true));
        rtp.tick();
        assert!(!rtp.send().2);
    }

    #[test]
    fn an_encoded_frame_wakes_the_wait() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        #[cfg(unix)]
        socket.set_nonblocking(true).unwrap();
        let local = socket.local_addr().unwrap();
        let wake = UdpSocket::bind("127.0.0.1:0").unwrap();
        wake.connect(local).unwrap();
        let woken_by = wake.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let frames = share::FrameTx::new(tx, share::Waker(Some(Arc::new(wake))));
        let mut buf = [0u8; 64];
        // Nothing to read: the wait times out.
        let t = Instant::now();
        assert!(recv(&socket, &mut buf, Duration::from_millis(20)).is_err());
        assert!(t.elapsed() >= Duration::from_millis(15));
        // A frame from another thread ends a long wait at once, with an empty datagram.
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            frames.send(share::Encoded { data: vec![1], keyframe: true, at: Instant::now() });
        });
        let t = Instant::now();
        let (n, from) = recv(&socket, &mut buf, Duration::from_secs(5)).unwrap();
        assert!(t.elapsed() < Duration::from_secs(1));
        assert_eq!((n, from), (0, woken_by));
        assert_eq!(rx.try_recv().unwrap().data, vec![1]);
        sender.join().unwrap();
    }
}

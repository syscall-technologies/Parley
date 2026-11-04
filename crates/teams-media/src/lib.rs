//! Call media (M10): ICE, DTLS-SRTP and RTP with the Teams media processor (MP), on str0m.
//!
//! str0m is sans-IO; [`Media::start`] runs it on its own thread with one UDP socket (our
//! single host candidate). Our MS-SDP offer stays the M9 builder in `teams_core::calling`;
//! it carries str0m's ICE credentials and DTLS fingerprint ([`Media::local`]). The MP's
//! answer is read by [`msdp::parse_answer`] and applied through str0m's Direct API, so no
//! standard SDP is exchanged with str0m. Audio (M11, [`audio`]): Opus both ways, a jitter
//! buffer and the devices through cpal. docs/calling.md §7, §9, §13 and §14.

pub mod audio;
pub mod jitter;
pub mod msdp;
pub mod opus;

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use str0m::ice::IceCreds;
use str0m::media::{MediaKind, Pt};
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
    /// Decrypted RTP packets on the audio line, and their payload bytes.
    pub audio_in: u64,
    pub audio_in_bytes: u64,
    /// Decrypted RTP packets on any other line (video, sharing).
    pub other_rtp_in: u64,
    pub audio_out: u64,
    pub audio: audio::AudioStats,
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
    /// The engine stopped on its own (an error or ICE gave up).
    Closed(String),
}

/// A str0m instance and its socket, before the answer is known.
pub struct Media {
    rtc: Rtc,
    socket: UdpSocket,
    local: SocketAddr,
    audio_ssrc: u32,
}

impl Media {
    /// `socket` is our host candidate; `audio_ssrc` is the one in the offer's `x-ssrc-range`.
    pub fn new(socket: UdpSocket, audio_ssrc: u32) -> Result<Self, String> {
        let local = socket.local_addr().map_err(|e| e.to_string())?;
        // RTP mode: we write and count packets ourselves (no codecs yet). Extension ids
        // as in our offer (§7).
        let mut rtc = Rtc::builder()
            .set_rtp_mode(true)
            .clear_extension_map()
            .set_extension(2, Extension::AbsoluteSendTime)
            .set_extension(3, Extension::TransportSequenceNumber)
            .set_extension(4, Extension::RtpMid)
            .set_local_ice_credentials(IceCreds::new())
            .build(Instant::now());
        rtc.add_local_candidate(Candidate::host(local, "udp").map_err(|e| e.to_string())?);
        Ok(Self { rtc, socket, local, audio_ssrc })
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
    /// The audio devices are opened on that thread.
    pub fn start(
        mut self,
        answer: &msdp::Answer,
        audio: audio::AudioConfig,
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
        self.socket.set_read_timeout(Some(Duration::from_millis(1))).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let controls = Arc::new(audio::Controls::default());
        let thread = std::thread::Builder::new()
            .name("media".into())
            .spawn({
                let (stop, controls) = (stop.clone(), controls.clone());
                move || self.run(&stop, audio, controls, on_event)
            })
            .map_err(|e| e.to_string())?;
        Ok(Running { stop, controls, thread: Some(thread) })
    }

    /// The canonical str0m loop: drain `poll_output` to a timeout, then wait for one input
    /// (a packet, the timeout or our next audio frame) and feed it.
    fn run(mut self, stop: &AtomicBool, config: audio::AudioConfig, controls: Arc<audio::Controls>, mut on_event: impl FnMut(MediaEvent)) -> Stats {
        let mut stats = Stats::default();
        let mut pipeline = match audio::Pipeline::new(&config, controls) {
            Ok((p, errors)) => {
                errors.into_iter().for_each(|e| on_event(MediaEvent::AudioError(e)));
                Some(p)
            }
            Err(e) => {
                on_event(MediaEvent::AudioError(e));
                None
            }
        };
        let mut speaking = false;
        let mut buf = vec![0u8; 2000];
        let mut connected = false;
        let mut next_frame = Instant::now();
        let mut next_stats = Instant::now() + STATS_EVERY;
        let mut remote = None;
        let (mut seq, mut ts) = (rand::random::<u16>() as u64, rand::random::<u32>());
        while !stop.load(Ordering::Relaxed) {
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
                        Event::IceConnectionStateChange(s) => on_event(MediaEvent::Ice(format!("{s:?}"))),
                        Event::Connected => {
                            connected = true;
                            next_frame = Instant::now();
                            let dtls = self.rtc.direct_api().dtls_protocol_version().map(|v| format!("{v:?}")).unwrap_or_default();
                            on_event(MediaEvent::Connected { remote, dtls });
                        }
                        Event::RtpPacket(p) => {
                            if p.header.payload_type == Pt::from(OPUS_PT) || self.audio_rx(p.header.ssrc) {
                                stats.audio_in += 1;
                                stats.audio_in_bytes += p.payload.len() as u64;
                                if let Some(pl) = pipeline.as_mut().filter(|_| p.header.payload_type == Pt::from(OPUS_PT)) {
                                    pl.receive(*p.seq_no, &p.payload);
                                }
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
            if now >= next_stats {
                next_stats = now + STATS_EVERY;
                if let Some(p) = &mut pipeline {
                    stats.audio = p.take_stats();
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
                    None => OPUS_SILENCE.to_vec(),
                };
                if let Some(tx) = self.rtc.direct_api().stream_tx(&Ssrc::from(self.audio_ssrc)) {
                    tx.write_rtp(RtpWrite::new(OPUS_PT.into(), seq.into(), ts, now, packet));
                    stats.audio_out += 1;
                }
                seq += 1;
                ts = ts.wrapping_add(960);
                continue;
            }
            let mut wake = timeout.min(next_stats);
            if connected {
                wake = wake.min(next_frame);
            }
            let wait = wake.saturating_duration_since(now).clamp(Duration::from_millis(1), Duration::from_millis(50));
            let _ = self.socket.set_read_timeout(Some(wait));
            let input = match self.socket.recv_from(&mut buf) {
                Ok((n, source)) => {
                    stats.udp_in += 1;
                    stats.udp_in_bytes += n as u64;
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

    fn audio_rx(&mut self, ssrc: Ssrc) -> bool {
        self.rtc.direct_api().stream_rx_by_mid(AUDIO_MID.into(), None).is_some_and(|s| s.ssrc() == ssrc)
    }
}

/// The media thread; stopping it closes DTLS and returns the final counters.
pub struct Running {
    stop: Arc<AtomicBool>,
    controls: Arc<audio::Controls>,
    thread: Option<JoinHandle<Stats>>,
}

impl Running {
    /// Muted, we send silence (the server learns it from `updateEndpointState`).
    pub fn set_muted(&self, muted: bool) {
        self.controls.muted.store(muted, Ordering::Relaxed);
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

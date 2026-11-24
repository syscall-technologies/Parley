//! Received video (docs/calling.md §16): the MP sends each subscribed camera on one of our
//! receive lines (mids 2–10) and a share on mid 11. The media thread depacketizes
//! ([`crate::depacketize`]) and asks for keyframes (PLI; str0m NACKs on its own); a decode
//! thread turns access units into frames ([`crate::decode`]); the UI reads the latest frame of
//! each line from [`VideoFrames`]. Nothing queues: a frame not yet drawn is replaced by the
//! next one, and an access unit the decoder can't take now is dropped (and a keyframe asked
//! for). Lines the UI doesn't show are not decoded.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::depacketize::{AccessUnit, Depacketizer};

/// Our receive lines: main-video 2–10 (2–6 with RTX, 7–10 recvonly) and the share on 11.
pub const RECV_MIDS: [&str; 10] = ["2", "3", "4", "5", "6", "7", "8", "9", "10", "11"];
pub const SHARE_MID: &str = "11";
/// Access units waiting for the decoder, all lines together.
const DECODE_QUEUE: usize = 4;

/// The latest decoded frame of a line.
#[derive(Clone, Debug)]
pub struct Slot {
    #[cfg(target_os = "macos")]
    pub frame: crate::decode::Frame,
    /// The RTP CSRC of the frame's packets: the sender's roster `sourceId` (§16).
    pub csrc: Option<u32>,
    pub decoded: u64,
}

/// Shared between the decode thread (writes) and the UI (reads, and says what it shows).
pub struct VideoFrames {
    slots: Mutex<HashMap<String, Slot>>,
    visible: Mutex<HashSet<String>>,
    dirty: AtomicBool,
    /// Called from the decode thread when a frame lands and the UI has none pending.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    wake: Box<dyn Fn() + Send + Sync>,
}

impl VideoFrames {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self { slots: Mutex::default(), visible: Mutex::default(), dirty: AtomicBool::new(false), wake: Box::new(wake) })
    }

    /// The latest frames by mid; clears the pending wake.
    pub fn take(&self) -> HashMap<String, Slot> {
        self.dirty.store(false, Ordering::Relaxed);
        self.slots.lock().unwrap().clone()
    }

    /// The lines the UI shows; the others are not decoded (and their frames dropped).
    pub fn set_visible(&self, mids: impl IntoIterator<Item = String>) {
        let mids: HashSet<String> = mids.into_iter().collect();
        self.slots.lock().unwrap().retain(|m, _| mids.contains(m));
        *self.visible.lock().unwrap() = mids;
    }

    fn is_visible(&self, mid: &str) -> bool {
        self.visible.lock().unwrap().contains(mid)
    }

    /// A line stopped (unsubscribed, the sender left): forget its picture.
    pub fn clear(&self, mid: &str) {
        self.slots.lock().unwrap().remove(mid);
    }

    #[cfg(target_os = "macos")]
    fn put(&self, mid: &str, frame: crate::decode::Frame, csrc: Option<u32>) {
        {
            let mut slots = self.slots.lock().unwrap();
            let decoded = slots.get(mid).map_or(0, |s| s.decoded) + 1;
            slots.insert(mid.to_string(), Slot { frame, csrc, decoded });
        }
        if !self.dirty.swap(true, Ordering::Relaxed) {
            (self.wake)();
        }
    }
}

/// Per-line counters for the stats line.
#[derive(Debug, Clone, Copy, Default)]
pub struct VideoStats {
    pub packets: u64,
    pub frames: u64,
    pub decoded: u64,
    pub lost: u64,
    pub skipped: u64,
    /// Access units dropped: the line is not shown, or the decoder was busy.
    pub dropped: u64,
    pub keyframe_requests: u64,
    pub width: u32,
    pub height: u32,
}

struct Line {
    depack: Depacketizer,
    csrc: Option<u32>,
    shown: bool,
    stats: VideoStats,
}

// Built only by the macOS decode path (VideoToolbox).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct Job {
    mid: String,
    au: AccessUnit,
    csrc: Option<u32>,
}

/// The media thread's side: one depacketizer per line, and the decode thread's queue.
pub(crate) struct Receive {
    lines: HashMap<String, Line>,
    jobs: SyncSender<Job>,
    frames: Arc<VideoFrames>,
    /// Lines whose decoder failed: they need a keyframe.
    broken: Arc<Mutex<HashSet<String>>>,
    sizes: Arc<Mutex<HashMap<String, (u32, u32, u64)>>>,
}

impl Receive {
    pub(crate) fn new(frames: Arc<VideoFrames>) -> Self {
        let (jobs, rx) = std::sync::mpsc::sync_channel(DECODE_QUEUE);
        let broken = Arc::new(Mutex::new(HashSet::new()));
        let sizes = Arc::new(Mutex::new(HashMap::new()));
        let (f, b, s) = (frames.clone(), broken.clone(), sizes.clone());
        let _ = std::thread::Builder::new().name("video-decode".into()).spawn(move || decode_thread(rx, f, b, s));
        Self { lines: HashMap::new(), jobs, frames, broken, sizes }
    }

    pub(crate) fn on_packet(&mut self, mid: &str, seq: u64, ts: u32, marker: bool, csrc: Option<u32>, payload: &[u8], now: Instant) {
        let shown = self.frames.is_visible(mid);
        let line = self.lines.entry(mid.to_string()).or_insert_with(|| Line { depack: Depacketizer::new(), csrc: None, shown, stats: VideoStats::default() });
        line.stats.packets += 1;
        if csrc.is_some() && csrc != line.csrc {
            // Another source on this line (the MP switched the subscription): start clean.
            if line.csrc.is_some() {
                line.depack.resync();
            }
            line.csrc = csrc;
        }
        line.depack.push(seq, ts, marker, payload);
        self.drain(mid, now);
    }

    /// Gives up stale gaps on every line; call on each media tick.
    pub(crate) fn tick(&mut self, now: Instant) {
        let mids: Vec<String> = self.lines.keys().cloned().collect();
        for mid in mids {
            self.drain(&mid, now);
        }
    }

    fn drain(&mut self, mid: &str, now: Instant) {
        let shown = self.frames.is_visible(mid);
        let Some(line) = self.lines.get_mut(mid) else { return };
        if shown && !line.shown {
            // Shown again: the decoder missed frames, start from a keyframe.
            line.depack.resync();
        }
        line.shown = shown;
        if self.broken.lock().unwrap().remove(mid) {
            line.depack.resync();
        }
        while let Some(au) = line.depack.pop(now) {
            line.stats.frames += 1;
            if !shown {
                line.stats.dropped += 1;
                continue;
            }
            match self.jobs.try_send(Job { mid: mid.to_string(), au, csrc: line.csrc }) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                    line.stats.dropped += 1;
                    line.depack.resync();
                    break;
                }
            }
        }
    }

    /// Lines that need a keyframe now (PLI), each once.
    pub(crate) fn keyframe_requests(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        for (mid, line) in &mut self.lines {
            if line.depack.take_keyframe_request() && line.shown {
                line.stats.keyframe_requests += 1;
                out.push(mid.clone());
            }
        }
        out
    }

    pub(crate) fn stats(&self) -> Vec<(String, VideoStats)> {
        let sizes = self.sizes.lock().unwrap();
        let mut v: Vec<(String, VideoStats)> = self
            .lines
            .iter()
            .map(|(mid, l)| {
                let mut s = l.stats;
                let d = l.depack.stats;
                (s.lost, s.skipped) = (d.lost, d.skipped);
                if let Some(&(w, h, n)) = sizes.get(mid) {
                    (s.width, s.height, s.decoded) = (w, h, n);
                }
                (mid.clone(), s)
            })
            .collect();
        v.sort_by_key(|(m, _)| m.parse::<u32>().unwrap_or(0));
        v
    }
}

#[cfg(target_os = "macos")]
fn decode_thread(
    jobs: Receiver<Job>,
    frames: Arc<VideoFrames>,
    broken: Arc<Mutex<HashSet<String>>>,
    sizes: Arc<Mutex<HashMap<String, (u32, u32, u64)>>>,
) {
    let mut decoders: HashMap<String, crate::decode::Decoder> = HashMap::new();
    while let Ok(job) = jobs.recv() {
        let decoder = decoders.entry(job.mid.clone()).or_default();
        match decoder.decode(&job.au) {
            Ok(Some(frame)) => {
                let (w, h) = frame.size();
                sizes.lock().unwrap().entry(job.mid.clone()).and_modify(|e| *e = (w, h, e.2 + 1)).or_insert((w, h, 1));
                frames.put(&job.mid, frame, job.csrc);
            }
            Ok(None) => {}
            Err(e) => {
                log::debug!("video: mid {}: {e}", job.mid);
                broken.lock().unwrap().insert(job.mid);
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn decode_thread(jobs: Receiver<Job>, _: Arc<VideoFrames>, _: Arc<Mutex<HashSet<String>>>, _: Arc<Mutex<HashMap<String, (u32, u32, u64)>>>) {
    while jobs.recv().is_ok() {}
}

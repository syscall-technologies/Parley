//! H.264 from RTP (RFC 6184, packetization-mode 1) into access units, for received video
//! (docs/calling.md §16). str0m (RTP mode) hands us packets in arrival order, RTX already
//! unwrapped onto the main sequence numbers, and sends the NACKs itself; this buffers them by
//! sequence number, waits a little for a missing one to be repaired, and gives up after
//! [`LOSS_WAIT`]: the access unit is dropped, a keyframe is asked for, and nothing more comes
//! out until an IDR (decoding P-frames with a missing reference only smears the picture).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How long a gap may wait for a retransmission (NACK, about one RTT on the MP: 10–50 ms).
pub const LOSS_WAIT: Duration = Duration::from_millis(150);
/// Packets buffered at most; beyond that a gap is a loss at once.
const MAX_PACKETS: usize = 2048;

const STAP_A: u8 = 24;
const FU_A: u8 = 28;
const NAL_IDR: u8 = 5;

/// One H.264 access unit, NAL units without start codes or length prefixes.
#[derive(Debug, Clone, PartialEq)]
pub struct AccessUnit {
    pub nalus: Vec<Vec<u8>>,
    /// Has an IDR slice.
    pub keyframe: bool,
    pub rtp_ts: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DepacketizerStats {
    pub frames: u64,
    /// Access units given up on (a packet never came, or a malformed one).
    pub lost: u64,
    /// Complete access units dropped while waiting for a keyframe.
    pub skipped: u64,
}

struct Packet {
    ts: u32,
    marker: bool,
    payload: Vec<u8>,
}

#[derive(Default)]
pub struct Depacketizer {
    packets: BTreeMap<u64, Packet>,
    /// The first sequence number of the next access unit; `None` before the first packet.
    next: Option<u64>,
    /// Since when `next` (or a packet after it) has been missing.
    gap_since: Option<Instant>,
    /// Packets were taken out: `next` can no longer move back for a reordered first packet.
    started: bool,
    /// Drop everything but an IDR.
    need_keyframe: bool,
    /// A keyframe should be requested (PLI), taken by [`Depacketizer::take_keyframe_request`].
    request: bool,
    pub stats: DepacketizerStats,
}

impl Depacketizer {
    pub fn new() -> Self {
        // The stream may start anywhere: wait for an IDR.
        Self { need_keyframe: true, ..Default::default() }
    }

    /// `seq` is str0m's extended sequence number (repairs carry the original one).
    pub fn push(&mut self, seq: u64, ts: u32, marker: bool, payload: &[u8]) {
        if payload.is_empty() {
            return; // padding
        }
        match self.next {
            Some(n) if seq < n && self.started => return, // late: its access unit is out or given up
            Some(n) if seq >= n => {}
            _ => self.next = Some(seq),
        }
        self.packets.entry(seq).or_insert_with(|| Packet { ts, marker, payload: payload.to_vec() });
    }

    /// The next complete access unit, in order. Call until `None` after each push and
    /// periodically, so that a gap older than [`LOSS_WAIT`] is given up.
    pub fn pop(&mut self, now: Instant) -> Option<AccessUnit> {
        loop {
            let next = self.next?;
            // Walk from `next` to a marker without a hole.
            let mut end = None;
            let mut seq = next;
            while let Some(p) = self.packets.get(&seq) {
                if p.marker {
                    end = Some(seq);
                    break;
                }
                seq += 1;
            }
            let Some(end) = end else {
                // `seq` is missing. Wait for it while packets after it are young enough.
                let after = self.packets.range(seq + 1..).next().is_some();
                if !after {
                    self.gap_since = None;
                    // A stream that never sets the marker must not grow the buffer without end.
                    if self.packets.len() < MAX_PACKETS {
                        return None;
                    }
                    self.lose(seq);
                    continue;
                }
                let since = *self.gap_since.get_or_insert(now);
                if now.duration_since(since) < LOSS_WAIT && self.packets.len() < MAX_PACKETS {
                    return None;
                }
                self.lose(seq);
                continue;
            };
            self.gap_since = None;
            self.started = true;
            let packets: Vec<Packet> = (next..=end).filter_map(|s| self.packets.remove(&s)).collect();
            self.next = Some(end + 1);
            let Some(au) = assemble(&packets) else {
                self.stats.lost += 1;
                self.need_keyframe = true;
                self.request = true;
                continue;
            };
            if self.need_keyframe && !au.keyframe {
                self.stats.skipped += 1;
                self.request = true;
                continue;
            }
            self.need_keyframe = false;
            self.stats.frames += 1;
            return Some(au);
        }
    }

    /// Gives up the access unit with the hole at `missing`: resumes after the first marker
    /// past it (the end of that access unit, or of a later one), then waits for an IDR.
    fn lose(&mut self, missing: u64) {
        self.started = true;
        self.stats.lost += 1;
        self.need_keyframe = true;
        self.request = true;
        self.gap_since = None;
        match self.packets.range(missing..).find(|(_, p)| p.marker).map(|(s, _)| *s) {
            Some(m) => {
                self.packets.retain(|s, _| *s > m);
                self.next = Some(m + 1);
            }
            None => {
                // No end seen yet: keep the packets, start again at the next one buffered
                // (a fragment without its start is rejected by `assemble`).
                self.packets.retain(|s, _| *s > missing);
                self.next = self.packets.keys().next().copied().or(Some(missing + 1));
            }
        }
    }

    /// Starts over from the next packet and waits for an IDR (another source on the line,
    /// or frames the decoder missed). The counters are kept.
    pub fn resync(&mut self) {
        *self = Self { request: true, stats: self.stats, ..Self::new() };
    }

    /// A keyframe is needed (loss, a start mid-stream); asks once per call.
    pub fn take_keyframe_request(&mut self) -> bool {
        std::mem::take(&mut self.request)
    }

    /// Waiting for an IDR (after a loss, or at the start).
    pub fn needs_keyframe(&self) -> bool {
        self.need_keyframe
    }
}

/// The NAL units of one access unit's packets; `None` when a packet is malformed or a
/// fragment is missing its start or end.
fn assemble(packets: &[Packet]) -> Option<AccessUnit> {
    let mut nalus = Vec::new();
    let mut fu: Option<Vec<u8>> = None;
    for p in packets {
        let d = &p.payload;
        match d[0] & 0x1F {
            1..=23 => {
                if fu.is_some() {
                    return None;
                }
                nalus.push(d.clone());
            }
            STAP_A => {
                if fu.is_some() {
                    return None;
                }
                let mut rest = &d[1..];
                while rest.len() >= 2 {
                    let len = u16::from_be_bytes([rest[0], rest[1]]) as usize;
                    let nalu = rest.get(2..2 + len).filter(|n| !n.is_empty())?;
                    nalus.push(nalu.to_vec());
                    rest = &rest[2 + len..];
                }
            }
            FU_A => {
                let header = *d.get(1)?;
                let (start, end) = (header & 0x80 != 0, header & 0x40 != 0);
                if start {
                    if fu.is_some() {
                        return None;
                    }
                    fu = Some(vec![(d[0] & 0xE0) | (header & 0x1F)]);
                }
                fu.as_mut()?.extend_from_slice(&d[2..]);
                if end {
                    nalus.push(fu.take()?);
                }
            }
            _ => return None, // STAP-B, MTAP, FU-B: mode 2 only
        }
    }
    if fu.is_some() || nalus.is_empty() {
        return None;
    }
    let keyframe = nalus.iter().any(|n| n[0] & 0x1F == NAL_IDR);
    Some(AccessUnit { nalus, keyframe, rtp_ts: packets[0].ts })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::h264::packetize;

    const SPS: [u8; 4] = [0x67, 0x42, 0xC0, 0x1F];
    const PPS: [u8; 2] = [0x68, 0xCE];

    /// An access unit's packets as our own packetizer makes them: (payload, marker).
    fn packets(nalus: &[&[u8]], mtu: usize) -> Vec<(Vec<u8>, bool)> {
        let p = packetize(nalus, mtu);
        let n = p.len();
        p.into_iter().enumerate().map(|(i, x)| (x, i + 1 == n)).collect()
    }

    fn idr(len: usize) -> Vec<u8> {
        std::iter::once(0x65).chain((0..len).map(|i| i as u8)).collect()
    }

    fn slice(len: usize) -> Vec<u8> {
        std::iter::once(0x41).chain((0..len).map(|i| (i * 7) as u8)).collect()
    }

    /// Pushes `frames` (each a list of NAL units) from sequence number `seq0`, in `order`
    /// (indexes into the flat packet list), and pops everything.
    fn run(frames: &[Vec<Vec<u8>>], order: Option<Vec<usize>>, drop: &[usize], now: Instant) -> (Vec<AccessUnit>, Depacketizer) {
        let mut flat = Vec::new();
        for (f, nalus) in frames.iter().enumerate() {
            let refs: Vec<&[u8]> = nalus.iter().map(Vec::as_slice).collect();
            for (p, marker) in packets(&refs, 100) {
                flat.push((f as u32 * 3000, p, marker));
            }
        }
        let order = order.unwrap_or_else(|| (0..flat.len()).collect());
        let mut d = Depacketizer::new();
        let mut out = Vec::new();
        for i in order.into_iter().filter(|i| !drop.contains(i)) {
            let (ts, p, m) = &flat[i];
            d.push(1000 + i as u64, *ts, *m, p);
            out.extend(std::iter::from_fn(|| d.pop(now)));
        }
        (out, d)
    }

    #[test]
    fn single_nalus_and_fu_a_reassemble() {
        let frames = vec![vec![SPS.to_vec(), PPS.to_vec(), idr(450)], vec![slice(30)], vec![slice(250)]];
        let (out, d) = run(&frames, None, &[], Instant::now());
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].nalus, frames[0]);
        assert!(out[0].keyframe && !out[1].keyframe);
        assert_eq!(out[2].nalus, frames[2], "FU-A fragments rebuilt with the NAL header");
        assert_eq!((out[1].rtp_ts, out[2].rtp_ts), (3000, 6000));
        assert_eq!(d.stats, DepacketizerStats { frames: 3, lost: 0, skipped: 0 });
    }

    #[test]
    fn reordered_packets_wait_for_the_hole() {
        let frames = vec![vec![idr(450)], vec![slice(250)]];
        // idr(450) is 5 FU-A packets (0–4), slice(250) 3 (5–7). Shuffle within and across.
        let (out, d) = run(&frames, Some(vec![1, 0, 3, 2, 6, 4, 5, 7]), &[], Instant::now());
        assert_eq!(out.iter().map(|a| a.nalus.clone()).collect::<Vec<_>>(), frames.concat().into_iter().map(|n| vec![n]).collect::<Vec<_>>());
        assert_eq!(d.stats.lost, 0);
    }

    #[test]
    fn a_loss_waits_then_skips_to_the_next_keyframe() {
        let t0 = Instant::now();
        let frames = vec![vec![idr(150)], vec![slice(250)], vec![slice(30)], vec![SPS.to_vec(), PPS.to_vec(), idr(50)]];
        // Packets: idr 0–1, slice 2–4, slice 5, keyframe 6–8. Lose 3 (middle of frame 1).
        let (out, mut d) = run(&frames, None, &[3], t0);
        assert_eq!(out.len(), 1, "frame 1 waits for its hole, holding the rest back");
        assert!(d.pop(t0 + Duration::from_millis(100)).is_none(), "still within LOSS_WAIT");
        let out: Vec<_> = std::iter::from_fn(|| d.pop(t0 + LOSS_WAIT)).collect();
        assert_eq!(out.len(), 1, "frame 2 (a P-frame) is skipped, the keyframe comes out");
        assert!(out[0].keyframe);
        assert!(d.take_keyframe_request());
        assert!(!d.take_keyframe_request(), "asked once");
        assert_eq!((d.stats.lost, d.stats.skipped, d.stats.frames), (1, 1, 2));
    }

    #[test]
    fn a_late_repair_fills_the_hole_in_time() {
        let t0 = Instant::now();
        let frames = vec![vec![idr(150)], vec![slice(250)]];
        let (out, mut d) = run(&frames, None, &[3], t0);
        assert_eq!(out.len(), 1);
        assert!(d.pop(t0 + Duration::from_millis(40)).is_none());
        // The RTX repair arrives (str0m gives it the original sequence number).
        let refs = [frames[1][0].as_slice()];
        let p = packets(&refs, 100);
        d.push(1003, 3000, p[1].1, &p[1].0);
        let au = d.pop(t0 + Duration::from_millis(50)).unwrap();
        assert_eq!(au.nalus, frames[1]);
        assert!(!d.take_keyframe_request());
        // A duplicate of an already-delivered packet is ignored.
        d.push(1003, 3000, false, &p[1].0);
        assert!(d.pop(t0 + Duration::from_secs(1)).is_none());
    }

    #[test]
    fn a_start_mid_stream_waits_for_an_idr() {
        let frames = vec![vec![slice(250)], vec![slice(30)], vec![idr(30)]];
        // The first packet (the FU-A start) never came: we join mid-fragment.
        let (out, mut d) = run(&frames, None, &[0], Instant::now());
        let later: Vec<_> = std::iter::from_fn(|| d.pop(Instant::now() + LOSS_WAIT)).collect();
        let all: Vec<_> = out.into_iter().chain(later).collect();
        assert_eq!(all.len(), 1);
        assert!(all[0].keyframe);
        assert!(d.take_keyframe_request());
    }

    #[test]
    fn a_stream_without_markers_stays_bounded() {
        let (mut d, now) = (Depacketizer::new(), Instant::now());
        for seq in 0..20_000 {
            d.push(seq, 0, false, &[0x7C, 0x05, 0xAA]);
            assert!(d.pop(now).is_none());
            assert!(d.packets.len() <= MAX_PACKETS);
        }
        assert!(d.stats.lost > 0);
    }

    #[test]
    fn stap_a_unpacks() {
        let mut stap = vec![0x78];
        for n in [&SPS[..], &PPS[..], &idr(5)[..]] {
            stap.extend_from_slice(&(n.len() as u16).to_be_bytes());
            stap.extend_from_slice(n);
        }
        let mut d = Depacketizer::new();
        d.push(7, 90, true, &stap);
        let au = d.pop(Instant::now()).unwrap();
        assert_eq!(au.nalus, vec![SPS.to_vec(), PPS.to_vec(), idr(5)]);
        assert!(au.keyframe);
        // A truncated STAP-A is a loss.
        d.push(8, 180, true, &stap[..stap.len() - 2]);
        assert!(d.pop(Instant::now()).is_none());
        assert_eq!(d.stats.lost, 1);
    }
}

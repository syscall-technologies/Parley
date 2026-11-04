//! Receive-side jitter buffer for one audio stream, keyed by the extended RTP sequence
//! number (str0m unwraps the 16-bit one). Pure logic; the caller decodes what it says.
//!
//! It waits until `depth` packets are buffered, then hands out one packet per pop in
//! sequence order. A missing packet is recovered from the next one's inband FEC when
//! that one is already here, else concealed (Opus PLC). After [`MAX_CONCEAL`] misses on
//! an empty buffer (the sender stopped, or DTX) it goes quiet and waits for `depth`
//! packets again.

use std::collections::BTreeMap;

/// 100 ms of concealment before we give up and play silence.
pub const MAX_CONCEAL: u32 = 5;

#[derive(Debug, PartialEq)]
pub enum Playout {
    Packet(Vec<u8>),
    /// The packet after the missing one: decode its FEC copy.
    Fec(Vec<u8>),
    Conceal,
    Silence,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct JitterStats {
    pub late: u64,
    pub overflow: u64,
}

pub struct JitterBuffer {
    packets: BTreeMap<u64, Vec<u8>>,
    /// The next sequence number to play, once playing.
    next: Option<u64>,
    depth: usize,
    max: usize,
    misses: u32,
    pub stats: JitterStats,
}

impl JitterBuffer {
    /// `depth` packets are buffered before playing (the added delay), at most `max`.
    pub fn new(depth: usize, max: usize) -> Self {
        Self { packets: BTreeMap::new(), next: None, depth, max, misses: 0, stats: JitterStats::default() }
    }

    pub fn len(&self) -> usize {
        self.packets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }

    pub fn push(&mut self, seq: u64, payload: Vec<u8>) {
        if self.next.is_some_and(|n| seq < n) {
            self.stats.late += 1;
            return;
        }
        self.packets.insert(seq, payload);
        // The sender's clock runs faster than ours, or a burst: drop the oldest.
        while self.packets.len() > self.max {
            let (first, _) = self.packets.pop_first().unwrap();
            self.stats.overflow += 1;
            if let Some(n) = &mut self.next {
                *n = (*n).max(first + 1);
            }
        }
    }

    pub fn pop(&mut self) -> Playout {
        let Some(n) = self.next else {
            if self.packets.len() < self.depth {
                return Playout::Silence;
            }
            let (&first, _) = self.packets.first_key_value().unwrap();
            self.next = Some(first + 1);
            self.misses = 0;
            return Playout::Packet(self.packets.remove(&first).unwrap());
        };
        // Skip a gap longer than the concealment window (a sender restart).
        let n = match self.packets.first_key_value() {
            Some((&first, _)) if first > n + MAX_CONCEAL as u64 => first,
            _ => n,
        };
        self.next = Some(n + 1);
        if let Some(p) = self.packets.remove(&n) {
            self.misses = 0;
            return Playout::Packet(p);
        }
        self.misses += 1;
        if let Some(p) = self.packets.get(&(n + 1)) {
            return Playout::Fec(p.clone());
        }
        if self.misses > MAX_CONCEAL && self.packets.is_empty() {
            self.next = None;
            return Playout::Silence;
        }
        Playout::Conceal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(seq: u64) -> Vec<u8> {
        vec![seq as u8]
    }

    #[test]
    fn waits_for_depth_then_plays_in_order() {
        let mut jb = JitterBuffer::new(3, 10);
        jb.push(101, p(101));
        jb.push(100, p(100));
        assert_eq!(jb.pop(), Playout::Silence);
        jb.push(102, p(102));
        assert_eq!(jb.pop(), Playout::Packet(p(100)));
        jb.push(104, p(104));
        jb.push(103, p(103));
        for s in 101..=104 {
            assert_eq!(jb.pop(), Playout::Packet(p(s)));
        }
    }

    #[test]
    fn loss_uses_fec_when_the_next_packet_is_here_else_plc() {
        let mut jb = JitterBuffer::new(1, 10);
        jb.push(10, p(10));
        assert_eq!(jb.pop(), Playout::Packet(p(10)));
        jb.push(12, p(12));
        assert_eq!(jb.pop(), Playout::Fec(p(12)));
        assert_eq!(jb.pop(), Playout::Packet(p(12)));
        jb.push(15, p(15));
        assert_eq!(jb.pop(), Playout::Conceal);
        assert_eq!(jb.pop(), Playout::Fec(p(15)));
        assert_eq!(jb.pop(), Playout::Packet(p(15)));
    }

    #[test]
    fn late_packets_are_dropped() {
        let mut jb = JitterBuffer::new(1, 10);
        jb.push(5, p(5));
        jb.pop();
        jb.pop(); // 6 concealed
        jb.push(6, p(6));
        assert_eq!(jb.stats.late, 1);
        assert!(jb.is_empty());
    }

    #[test]
    fn goes_quiet_after_the_sender_stops_and_reprimes() {
        let mut jb = JitterBuffer::new(2, 10);
        jb.push(1, p(1));
        jb.push(2, p(2));
        jb.pop();
        jb.pop();
        for _ in 0..MAX_CONCEAL {
            assert_eq!(jb.pop(), Playout::Conceal);
        }
        assert_eq!(jb.pop(), Playout::Silence);
        // DTX: the sequence continues where it stopped, the buffer primes again.
        jb.push(3, p(3));
        assert_eq!(jb.pop(), Playout::Silence);
        jb.push(4, p(4));
        assert_eq!(jb.pop(), Playout::Packet(p(3)));
    }

    #[test]
    fn skips_long_gaps_and_caps_the_buffer() {
        let mut jb = JitterBuffer::new(1, 3);
        jb.push(1, p(1));
        jb.pop();
        jb.push(500, p(500));
        assert_eq!(jb.pop(), Playout::Packet(p(500)));
        for s in 501..=505 {
            jb.push(s, p(s));
        }
        assert_eq!((jb.len(), jb.stats.overflow), (3, 2));
        assert_eq!(jb.pop(), Playout::Packet(p(503)));
    }
}

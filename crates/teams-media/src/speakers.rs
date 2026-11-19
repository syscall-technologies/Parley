//! Who is talking (docs/calling.md §16): the MP sends one audio stream and lists the sources
//! mixed into each packet as CSRCs, which are roster audio `sourceId`s (the web client reads
//! them with `getContributingSources()`). It lists every source that sends packets, silence
//! included, so the ring follows the MP's dominant speaker (MCP `dsh`, its own voice
//! detection, newest first) while that source is still in the CSRCs, i.e. sent audio in the
//! last [`HOLD`]. Without a `dsh` (no MCP), every listed source counts.

use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const HOLD: Duration = Duration::from_millis(400);

#[derive(Default)]
pub struct Speakers {
    seen: HashMap<u32, Instant>,
    dominant: Option<u32>,
    talking: Vec<u32>,
}

impl Speakers {
    pub fn on_packet(&mut self, csrcs: &[u32], now: Instant) {
        for c in csrcs {
            self.seen.insert(*c, now);
        }
    }

    /// The MP's dominant speaker history (`dsh`), newest first.
    pub fn on_dominant(&mut self, history: &[u32]) {
        if let Some(d) = history.first() {
            self.dominant = Some(*d);
        }
    }

    /// The talking sources (sorted) when they changed since the last call.
    pub fn poll(&mut self, now: Instant) -> Option<Vec<u32>> {
        self.seen.retain(|_, at| now.duration_since(*at) < HOLD);
        let mut talking: Vec<u32> = self.seen.keys().copied().filter(|s| self.dominant.is_none_or(|d| d == *s)).collect();
        talking.sort_unstable();
        (talking != self.talking).then(|| {
            self.talking = talking.clone();
            talking
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talking_sources_hold_then_drop() {
        let t0 = Instant::now();
        let mut s = Speakers::default();
        assert_eq!(s.poll(t0), None, "nobody, unchanged");
        s.on_packet(&[414], t0);
        assert_eq!(s.poll(t0), Some(vec![414]));
        s.on_packet(&[414, 201], t0 + Duration::from_millis(20));
        assert_eq!(s.poll(t0 + Duration::from_millis(20)), Some(vec![201, 414]));
        assert_eq!(s.poll(t0 + Duration::from_millis(300)), None, "held");
        s.on_packet(&[201], t0 + Duration::from_millis(380));
        assert_eq!(s.poll(t0 + Duration::from_millis(20) + HOLD), Some(vec![201]), "414 not heard for 400 ms");
        assert_eq!(s.poll(t0 + Duration::from_secs(1)), Some(vec![]));
    }

    /// Our test endpoints: every source sends packets (silence or a tone), so all are in the
    /// CSRCs; the MP's dominant speaker picks the one actually talking.
    #[test]
    fn the_dominant_speaker_rings_while_heard() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut s = Speakers::default();
        s.on_packet(&[201, 414, 840], t0);
        assert_eq!(s.poll(t0), Some(vec![201, 414, 840]), "no dsh yet: everyone heard");
        s.on_dominant(&[840, 201]);
        assert_eq!(s.poll(at(20)), Some(vec![840]), "the newest dominant speaker only");
        s.on_dominant(&[201, 840]);
        s.on_packet(&[201, 414, 840], at(40));
        assert_eq!(s.poll(at(40)), Some(vec![201]), "the talk moves on");
        s.on_dominant(&[]);
        assert_eq!(s.poll(at(60)), None, "an empty history keeps the last one");
        // A real client stops sending in silence (DTX): it drops out of the CSRCs, the ring goes.
        s.on_packet(&[414], at(300));
        assert_eq!(s.poll(at(40) + HOLD), Some(vec![]));
        s.on_packet(&[201], at(500));
        assert_eq!(s.poll(at(500)), Some(vec![201]), "and comes back when it talks again");
    }
}

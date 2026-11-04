//! Who is talking, from the CSRCs of the MP's audio (docs/calling.md §16): the MP sends one
//! audio stream and lists the sources mixed into each packet as CSRCs, which are roster
//! audio `sourceId`s (the web client reads them with `getContributingSources()` for its
//! active speaker). A source counts as talking while it was listed in the last [`HOLD`].

use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const HOLD: Duration = Duration::from_millis(400);

#[derive(Default)]
pub struct Speakers {
    seen: HashMap<u32, Instant>,
    talking: Vec<u32>,
}

impl Speakers {
    pub fn on_packet(&mut self, csrcs: &[u32], now: Instant) {
        for c in csrcs {
            self.seen.insert(*c, now);
        }
    }

    /// The talking sources (sorted) when they changed since the last call.
    pub fn poll(&mut self, now: Instant) -> Option<Vec<u32>> {
        self.seen.retain(|_, at| now.duration_since(*at) < HOLD);
        let mut talking: Vec<u32> = self.seen.keys().copied().collect();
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
}

//! H.264 decode where there is no VideoToolbox (Linux): OpenH264 (Cisco, BSD-2), built from
//! source by the `openh264` crate, in software. Frames come out as BGRA rows, what gpui's
//! image element uploads. Same API as the macOS `decode` (docs/calling.md §31).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use openh264::decoder::Decoder as OpenH264;
use openh264::formats::YUVSource;

use crate::depacketize::AccessUnit;

/// Numbers the decoders (and captures), so the UI can tell one stream's frames from another's.
static NEXT_SOURCE: AtomicU64 = AtomicU64::new(1);

pub fn next_source() -> u64 {
    NEXT_SOURCE.fetch_add(1, Ordering::Relaxed)
}

/// A decoded picture: BGRA rows without padding, from the stream `source`.
#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<Vec<u8>>,
    pub source: u64,
}

impl Frame {
    /// A black frame of this size (tests).
    pub fn blank(width: u32, height: u32) -> Option<Frame> {
        let mut bgra = vec![0u8; width as usize * height as usize * 4];
        bgra.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        Some(Frame { width, height, bgra: Arc::new(bgra), source: next_source() })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The luma (BT.601) as a binary PGM (P5), for checking a picture offline (probe).
    pub fn luma_pgm(&self) -> Vec<u8> {
        let mut out = format!("P5\n{} {}\n255\n", self.width, self.height).into_bytes();
        out.extend(self.bgra.chunks_exact(4).map(|p| ((29 * p[0] as u32 + 150 * p[1] as u32 + 77 * p[2] as u32) >> 8) as u8));
        out
    }
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame({}x{} from {})", self.width, self.height, self.source)
    }
}

/// One stream's decoder; made at the first access unit.
pub struct Decoder {
    inner: Option<OpenH264>,
    source: u64,
    annex_b: Vec<u8>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Self {
        Self { inner: None, source: next_source(), annex_b: Vec::new() }
    }

    /// One access unit in; a frame out when it completes one. An error means the stream needs
    /// a keyframe (the caller resyncs).
    pub fn decode(&mut self, au: &AccessUnit) -> Result<Option<Frame>, String> {
        if self.inner.is_none() {
            self.inner = Some(OpenH264::new().map_err(|e| e.to_string())?);
        }
        self.annex_b.clear();
        for n in &au.nalus {
            self.annex_b.extend_from_slice(&[0, 0, 0, 1]);
            self.annex_b.extend_from_slice(n);
        }
        let decoder = self.inner.as_mut().unwrap();
        let Some(yuv) = decoder.decode(&self.annex_b).map_err(|e| e.to_string())? else { return Ok(None) };
        let (w, h) = yuv.dimensions();
        let mut bgra = vec![0u8; w * h * 4];
        yuv.write_rgba8(&mut bgra);
        rgba_to_bgra(&mut bgra);
        Ok(Some(Frame { width: w as u32, height: h as u32, bgra: Arc::new(bgra), source: self.source }))
    }
}

/// In place, a word at a time (a per-byte swap took ~30 ms per 720p frame unoptimised).
fn rgba_to_bgra(pixels: &mut [u8]) {
    for p in pixels.as_chunks_mut::<4>().0 {
        let v = u32::from_le_bytes(*p);
        *p = ((v & 0xFF00_FF00) | ((v >> 16) & 0xFF) | ((v & 0xFF) << 16)).to_le_bytes();
    }
}

#[cfg(test)]
mod tests {
    use openh264::encoder::Encoder;
    use openh264::formats::YUVBuffer;

    use super::*;

    /// Annex B → NAL units without start codes (what the depacketizer hands over).
    fn nalus(annex_b: &[u8]) -> Vec<Vec<u8>> {
        let mut out: Vec<Vec<u8>> = Vec::new();
        let mut i = 0;
        while i + 3 <= annex_b.len() {
            if annex_b[i..].starts_with(&[0, 0, 1]) {
                out.push(Vec::new());
                i += 3;
                continue;
            }
            if let Some(n) = out.last_mut() {
                n.push(annex_b[i]);
            }
            i += 1;
        }
        if let Some(n) = out.last_mut() {
            n.extend_from_slice(&annex_b[i..]);
        }
        // A 4-byte start code leaves its leading zero on the previous unit.
        out.iter_mut().for_each(|n| {
            if n.last() == Some(&0) {
                n.pop();
            }
        });
        out.into_iter().filter(|n| !n.is_empty()).collect()
    }

    #[test]
    fn decodes_what_openh264_encodes_at_720p() {
        let (w, h) = (1280usize, 720usize);
        let mut enc = Encoder::new().unwrap();
        let mut dec = Decoder::new();
        let (mut decoded, mut spent) = (0, std::time::Duration::ZERO);
        for n in 0..30 {
            // A grey picture with a bright bar that moves.
            let mut yuv = vec![128u8; w * h * 3 / 2];
            for y in 0..h {
                for x in (n * 20)..(n * 20 + 80) {
                    yuv[y * w + x] = 235;
                }
            }
            let bits = enc.encode(&YUVBuffer::from_vec(yuv, w, h)).unwrap().to_vec();
            let au = AccessUnit { nalus: nalus(&bits), keyframe: n == 0, rtp_ts: n as u32 * 3000 };
            let started = std::time::Instant::now();
            if let Some(frame) = dec.decode(&au).unwrap() {
                spent += started.elapsed();
                assert_eq!(frame.size(), (w as u32, h as u32));
                let luma = frame.luma_pgm();
                let header = luma.len() - w * h;
                // Studio-range 235 and 128 come back as full-range ~255 and ~130.
                let (bar, rest) = (luma[header + 10 * w + n * 20 + 40], luma[header + 10 * w + 1000]);
                assert!(bar > 220 && (115..145).contains(&rest), "bar {bar}, rest {rest}");
                decoded += 1;
            }
        }
        assert_eq!(decoded, 30);
        eprintln!("720p decode + BGRA: {:.1} ms/frame", spent.as_secs_f64() * 1000. / decoded as f64);
    }
}

//! A thin safe wrapper over libopus (`opusic-sys`, linked statically against the system
//! libopus, see `.cargo/config.toml`): 48 kHz mono, the only format we use.

use opusic_sys as ffi;

pub const RATE: u32 = 48_000;
/// 20 ms at 48 kHz.
pub const FRAME_SAMPLES: usize = 960;

pub struct Encoder(*mut ffi::OpusEncoder);
pub struct Decoder(*mut ffi::OpusDecoder);

// libopus state has no thread affinity; we only need to move it to the media thread.
unsafe impl Send for Encoder {}
unsafe impl Send for Decoder {}

fn check(code: i32) -> Result<i32, String> {
    if code < 0 {
        let msg = unsafe { std::ffi::CStr::from_ptr(ffi::opus_strerror(code)) };
        Err(format!("opus: {}", msg.to_string_lossy()))
    } else {
        Ok(code)
    }
}

impl Encoder {
    /// VoIP mode, 32 kbit/s, inband FEC on (it only kicks in with a non-zero expected loss).
    pub fn new() -> Result<Self, String> {
        let mut err = 0;
        let st = unsafe { ffi::opus_encoder_create(RATE as i32, 1, ffi::OPUS_APPLICATION_VOIP, &mut err) };
        check(err)?;
        let enc = Self(st);
        unsafe {
            check(ffi::opus_encoder_ctl(enc.0, ffi::OPUS_SET_BITRATE_REQUEST, 32_000i32))?;
            check(ffi::opus_encoder_ctl(enc.0, ffi::OPUS_SET_INBAND_FEC_REQUEST, 1i32))?;
            check(ffi::opus_encoder_ctl(enc.0, ffi::OPUS_SET_PACKET_LOSS_PERC_REQUEST, 10i32))?;
        }
        Ok(enc)
    }

    /// One 20 ms frame ([`FRAME_SAMPLES`] samples) to one packet.
    pub fn encode(&mut self, pcm: &[f32]) -> Result<Vec<u8>, String> {
        let mut out = vec![0u8; 1275];
        let n = check(unsafe { ffi::opus_encode_float(self.0, pcm.as_ptr(), pcm.len() as i32, out.as_mut_ptr(), out.len() as i32) })?;
        out.truncate(n as usize);
        Ok(out)
    }
}

impl Decoder {
    pub fn new() -> Result<Self, String> {
        let mut err = 0;
        let st = unsafe { ffi::opus_decoder_create(RATE as i32, 1, &mut err) };
        check(err)?;
        Ok(Self(st))
    }

    /// Decodes `packet` (or, with `fec`, the redundant copy of the packet before it) and
    /// appends the samples to `out`. `None` conceals one lost 20 ms frame (PLC).
    pub fn decode(&mut self, packet: Option<&[u8]>, fec: bool, out: &mut Vec<f32>) -> Result<usize, String> {
        // Room for the longest Opus packet (120 ms); PLC and FEC produce exactly 20 ms.
        let max = if packet.is_some() && !fec { 5760 } else { FRAME_SAMPLES };
        let start = out.len();
        out.resize(start + max, 0.0);
        let (data, len) = packet.map_or((std::ptr::null(), 0), |p| (p.as_ptr(), p.len() as i32));
        let n = check(unsafe { ffi::opus_decode_float(self.0, data, len, out[start..].as_mut_ptr(), max as i32, fec as i32) });
        out.truncate(start + *n.as_ref().unwrap_or(&0) as usize);
        n.map(|n| n as usize)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { ffi::opus_encoder_destroy(self.0) }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { ffi::opus_decoder_destroy(self.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_plc_and_fec() {
        let mut enc = Encoder::new().unwrap();
        let mut dec = Decoder::new().unwrap();
        let tone: Vec<f32> = (0..FRAME_SAMPLES).map(|i| 0.3 * (i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin()).collect();
        let packets: Vec<Vec<u8>> = (0..10).map(|_| enc.encode(&tone).unwrap()).collect();
        assert!(packets.iter().all(|p| p.len() > 3 && p.len() < 200));
        let mut out = Vec::new();
        for p in &packets[..8] {
            assert_eq!(dec.decode(Some(p), false, &mut out).unwrap(), FRAME_SAMPLES);
        }
        // The decoded tone has energy (Opus adds delay, so look at the last frame).
        let rms = (out[out.len() - FRAME_SAMPLES..].iter().map(|s| s * s).sum::<f32>() / FRAME_SAMPLES as f32).sqrt();
        assert!(rms > 0.1, "rms {rms}");
        assert_eq!(dec.decode(None, false, &mut out).unwrap(), FRAME_SAMPLES);
        assert_eq!(dec.decode(Some(&packets[9]), true, &mut out).unwrap(), FRAME_SAMPLES);
        assert_eq!(out.len(), 10 * FRAME_SAMPLES);
    }
}

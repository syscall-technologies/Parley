//! H.264 encode on the GPU with VA-API (Linux): ChromeOS's stateless encoder (`cros-codecs`, over
//! `cros-libva`, BSD-3) in Constrained Baseline, constant bitrate, no periodic keyframes, the
//! bitrate and frame rate changed live (`tune`). [`crate::encode_sw::Encoder`] uses it when a
//! VA-API device can encode H.264 and falls back to OpenH264 otherwise (docs/calling.md §30).
//! libva itself is loaded at run time ([`va`]): Parley starts where there is none.

use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use cros_codecs::backend::vaapi::encoder::VaapiBackend;
use cros_codecs::codec::h264::parser::{Level, Nalu, NaluType, Parser, Profile, Sps};
use cros_codecs::codec::h264::synthesizer::Synthesizer;
use cros_codecs::encoder::stateless::h264::StatelessEncoder;
use cros_codecs::encoder::{FrameMetadata, PredictionStructure, RateControl, Tunings, VideoEncoder};
use cros_codecs::libva::{Display, Image, Surface, VAEntrypoint, VAProfile, VA_RT_FORMAT_YUV420};
use cros_codecs::video_frame::{ReadMapping, VideoFrame, WriteMapping};
use cros_codecs::{BlockingMode, Fourcc, FrameLayout, PlaneLayout, Resolution};

/// An NV12 frame (rows without padding) on its way into a VA surface.
#[derive(Debug)]
struct Frame {
    width: u32,
    height: u32,
    nv12: Vec<u8>,
}

impl VideoFrame for Frame {
    type MemDescriptor = ();
    type NativeHandle = Surface<()>;

    fn fourcc(&self) -> Fourcc {
        Fourcc::from(b"NV12")
    }

    fn resolution(&self) -> Resolution {
        Resolution { width: self.width, height: self.height }
    }

    fn get_plane_size(&self) -> Vec<usize> {
        let (w, h) = (self.width as usize, self.height as usize);
        vec![w * h, w * h / 2]
    }

    fn get_plane_pitch(&self) -> Vec<usize> {
        vec![self.width as usize, self.width as usize]
    }

    fn map<'a>(&'a self) -> Result<Box<dyn ReadMapping<'a> + 'a>, String> {
        Err("not mappable".into())
    }

    fn map_mut<'a>(&'a mut self) -> Result<Box<dyn WriteMapping<'a> + 'a>, String> {
        Err("not mappable".into())
    }

    /// A new surface with the frame written into it.
    fn to_native_handle(&self, display: &Rc<Display>) -> Result<Surface<()>, String> {
        let (w, h) = (self.width as usize, self.height as usize);
        // The encoder works in whole macroblocks: the surface is the coded size, the rows past
        // ours are cropped away by the SPS.
        let surface = display
            .create_surfaces(VA_RT_FORMAT_YUV420, Some(u32::from(self.fourcc())), self.width.next_multiple_of(16), self.height.next_multiple_of(16), None, vec![()])
            .map_err(|e| format!("vaCreateSurfaces: {e}"))?
            .pop()
            .ok_or("no surface")?;
        {
            let mut image = Image::derive_from(&surface, (self.width.next_multiple_of(16), self.height.next_multiple_of(16))).map_err(|e| format!("vaDeriveImage: {e}"))?;
            let va = *image.image();
            let (pitch, offset) = (va.pitches, va.offsets);
            let data = image.as_mut();
            // Y rows, then the CbCr rows, at the surface's pitches.
            for (row, src) in self.nv12.chunks_exact(w).take(h * 3 / 2).enumerate() {
                let (plane, r) = if row < h { (0, row) } else { (1, row - h) };
                data[offset[plane] as usize + r * pitch[plane] as usize..][..w].copy_from_slice(src);
            }
        }
        surface.sync().map_err(|e| format!("vaSyncSurface: {e}"))?;
        Ok(surface)
    }
}

type Backend = VaapiBackend<(), Surface<()>>;

/// One stream's VA-API encoder at a fixed size. Not `Send` (the display is an `Rc`): it lives on
/// the thread that encodes.
pub struct Encoder {
    inner: StatelessEncoder<Frame, Backend>,
    display: Rc<Display>,
    size: (u32, u32),
    tunings: Tunings,
    timestamp: u64,
    /// The VUI colour description (H.264 Table E-3/E-4/E-5): 6 for BT.601, 1 for BT.709.
    colour: u8,
    low_power: bool,
}

impl Encoder {
    pub fn new(size: (u32, u32), bitrate: u32, fps: u32, content: crate::encode_sw::Content) -> Result<Self, String> {
        let colour = match content {
            crate::encode_sw::Content::Camera => 6,
            crate::encode_sw::Content::Screen => 1,
        };
        va::load()?;
        works()?;
        let display = Display::open().ok_or("no VA-API device")?;
        // By capability, whatever the driver (iHD, i965, radeonsi): the full encoder, else the
        // low-power one (the only H.264 encoder on recent Intel GPUs).
        let entrypoints = display.query_config_entrypoints(VAProfile::VAProfileH264ConstrainedBaseline).map_err(|e| format!("entrypoints: {e}"))?;
        let low_power = match (entrypoints.contains(&VAEntrypoint::VAEntrypointEncSlice), entrypoints.contains(&VAEntrypoint::VAEntrypointEncSliceLP)) {
            (true, _) => false,
            (false, true) => true,
            _ => return Err("the VA-API device has no Constrained Baseline H.264 encoder".into()),
        };
        let tunings = Tunings { rate_control: RateControl::ConstantBitrate(bitrate.max(1) as u64), framerate: fps.max(1), min_quality: 1, max_quality: 51 };
        let inner = start(&display, size, &tunings, low_power)?;
        Ok(Self { inner, display, size, tunings, timestamp: 0, colour, low_power })
    }

    pub fn set_rate(&mut self, bitrate: u32, fps: u32) -> Result<(), String> {
        let tunings = Tunings { rate_control: RateControl::ConstantBitrate(bitrate.max(1) as u64), framerate: fps.max(1), ..self.tunings.clone() };
        if tunings != self.tunings {
            self.inner.tune(tunings.clone()).map_err(|e| format!("tune: {e:?}"))?;
            self.tunings = tunings;
        }
        Ok(())
    }

    /// One NV12 frame of our size in; Annex B out (SPS and PPS before keyframes).
    pub fn encode(&mut self, nv12: Vec<u8>, keyframe: bool) -> Result<Vec<u8>, String> {
        let (w, h) = self.size;
        let layout = FrameLayout {
            format: (Fourcc::from(b"NV12"), 0),
            size: Resolution { width: w, height: h },
            planes: vec![PlaneLayout { buffer_index: 0, offset: 0, stride: w as usize }, PlaneLayout { buffer_index: 0, offset: (w * h) as usize, stride: w as usize }],
        };
        // cros-codecs makes an IDR only at the start of a sequence (a forced keyframe is a plain I
        // frame, which a receiver that lost its references can't start from): a fresh one.
        if keyframe && self.timestamp > 0 {
            self.inner = start(&self.display, self.size, &self.tunings, self.low_power)?;
        }
        self.timestamp += 1;
        let meta = FrameMetadata { timestamp: self.timestamp, layout, force_keyframe: keyframe };
        self.inner.encode(meta, Frame { width: w, height: h, nv12 }).map_err(|e| format!("encode: {e:?}"))?;
        // Blocking mode with no reordering: the frame's output is ready now.
        let mut out = Vec::new();
        while let Some(coded) = self.inner.poll().map_err(|e| format!("poll: {e:?}"))? {
            out.extend_from_slice(&coded.bitstream);
        }
        if out.is_empty() {
            return Err("no output".into());
        }
        if out.windows(5).any(|w| w == [0, 0, 0, 1, 0x67]) || out.windows(4).any(|w| w == [0, 0, 1, 0x67]) {
            return fix_sps(&out, self.colour);
        }
        Ok(out)
    }
}

/// A stateless H.264 encoder: Constrained Baseline, keyframes only when asked for (PLI/FIR, a new
/// request), like the other encoders.
fn start(display: &Rc<Display>, size: (u32, u32), tunings: &Tunings, low_power: bool) -> Result<StatelessEncoder<Frame, Backend>, String> {
    let config = cros_codecs::encoder::h264::EncoderConfig {
        resolution: Resolution { width: size.0, height: size.1 },
        profile: Profile::Baseline,
        // What OpenH264 picks: 3.1 up to 720p, 4 above.
        level: if size.0 * size.1 <= 1280 * 720 { Level::L3_1 } else { Level::L4 },
        pred_structure: PredictionStructure::LowDelay { limit: u16::MAX },
        initial_tunings: tunings.clone(),
    };
    let coded = Resolution { width: size.0.next_multiple_of(16), height: size.1.next_multiple_of(16) };
    StatelessEncoder::new_vaapi(display.clone(), config, Fourcc::from(b"NV12"), coded, low_power, BlockingMode::Blocking).map_err(|e| format!("VA-API H.264 encoder: {e:?}"))
}

/// cros-codecs's SPS has neither the Constrained Baseline flags (the stream is: CAVLC, no B
/// frames, one slice group) nor a colour description: rewritten with constraint_set0/1 (like
/// OpenH264's) and the matrix, studio range. It is sent again after each tune, and without timing
/// info it stays the same when the frame rate changes: a changed SPS on a P frame is a new sequence to
/// a decoder (OpenH264 errors until the next IDR).
fn fix_sps(annex_b: &[u8], colour: u8) -> Result<Vec<u8>, String> {
    let mut cursor = std::io::Cursor::new(annex_b);
    let mut out = Vec::with_capacity(annex_b.len() + 8);
    while let Ok(nalu) = Nalu::next(&mut cursor) {
        if nalu.header.type_ != NaluType::Sps {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(nalu.as_ref());
            continue;
        }
        let sps = Parser::default().parse_sps(&nalu)?.clone();
        let mut sps: Sps = Rc::try_unwrap(sps).map_err(|_| "SPS still shared")?;
        (sps.constraint_set0_flag, sps.constraint_set1_flag) = (true, true);
        sps.vui_parameters_present_flag = true;
        let vui = &mut sps.vui_parameters;
        vui.timing_info_present_flag = false;
        (vui.video_signal_type_present_flag, vui.video_format, vui.video_full_range_flag) = (true, 5, false);
        vui.colour_description_present_flag = true;
        (vui.colour_primaries, vui.transfer_characteristics, vui.matrix_coefficients) = (colour, colour, colour);
        Synthesizer::<Sps, _>::synthesize(nalu.header.ref_idc, &sps, &mut out, true).map_err(|e| format!("SPS: {e}"))?;
    }
    Ok(out)
}

/// Set in the child process [`works`] starts.
const PROBE_ENV: &str = "PARLEY_VA_PROBE";

/// For the top of `main`: in the child [`works`] starts, try a VA-API encode (a keyframe, a rate
/// change, a forced IDR) and exit 0 if it worked.
pub fn probe_child() {
    if std::env::var_os(PROBE_ENV).is_none() {
        return;
    }
    // A driver that aborts here is expected: no core dump, no crash reporter.
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) };
    let tried = Encoder::new((640, 360), 500_000, 30, crate::encode_sw::Content::Camera).and_then(|mut enc| {
        for n in 0..3 {
            enc.encode(vec![128; 640 * 360 * 3 / 2], n != 1)?;
            enc.set_rate(400_000, 15)?;
        }
        Ok(())
    });
    std::process::exit(if tried.is_ok() { 0 } else { 1 });
}

/// Whether a VA-API encoder works here, tried once in a child process (this executable again,
/// see [`probe_child`]): a driver may abort rather than fail (i965's full H.264 encoder on the
/// X270's Kaby Lake asserts), which would take Parley down mid-call. Unit tests skip it (their
/// executable is the test harness).
fn works() -> Result<(), String> {
    static WORKS: OnceLock<Result<(), String>> = OnceLock::new();
    if cfg!(test) || std::env::var_os(PROBE_ENV).is_some() {
        return Ok(());
    }
    WORKS
        .get_or_init(|| {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let null = std::process::Stdio::null;
            let mut child = std::process::Command::new(exe).env(PROBE_ENV, "1").stdin(null()).stdout(null()).stderr(null()).spawn().map_err(|e| format!("test encode: {e}"))?;
            let started = Instant::now();
            loop {
                match child.try_wait().map_err(|e| e.to_string())? {
                    Some(status) if status.success() => return Ok(()),
                    Some(status) => return Err(format!("the driver failed a test encode in a child process ({status})")),
                    // A hung driver counts as a broken one.
                    None if started.elapsed() > Duration::from_secs(10) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("the driver hung in a test encode".into());
                    }
                    None => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        })
        .clone()
}

/// libva opened at run time, so a machine without it (or without libva-drm) still starts and
/// uses OpenH264. Parley defines the libva functions cros-libva calls as jumps through pointers
/// that [`load`] fills from `libva-drm.so.2` (which brings `libva.so.2`); the linker resolves
/// cros-libva's references to these, and with `--as-needed` neither library is a load-time
/// dependency (`ldd` shows it; a new libva call there means a new name here).
mod va {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The jump of one function through its slot, in the instruction set's own form.
    #[cfg(target_arch = "x86_64")]
    macro_rules! jump {
        () => { "jmp qword ptr [rip + {slot}]" };
    }
    #[cfg(target_arch = "aarch64")]
    macro_rules! jump {
        () => { "adrp x16, {slot}\nldr x16, [x16, :lo12:{slot}]\nbr x16" };
    }

    macro_rules! functions {
        ($($name:ident),* $(,)?) => {
            #[allow(non_upper_case_globals)]
            mod slot {
                $(pub static $name: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);)*
            }
            // Hidden: they bind cros-libva's calls at link time but aren't exported, so a libva
            // something else in the process loads (GStreamer in WebKitGTK) never lands here.
            // Only reached after [`load`] succeeded: VA is used through a `Display`, opened after.
            $(core::arch::global_asm!(
                concat!(".globl ", stringify!($name), "\n.hidden ", stringify!($name), "\n.type ", stringify!($name), ",%function\n", stringify!($name), ":\n", jump!()),
                slot = sym slot::$name,
            );)*
            static NAMES: &[(&std::ffi::CStr, &AtomicUsize)] = &[$((
                // SAFETY: a literal with one NUL, at the end.
                unsafe { std::ffi::CStr::from_bytes_with_nul_unchecked(concat!(stringify!($name), "\0").as_bytes()) },
                &slot::$name,
            )),*];
        };
    }

    functions!(
        vaBeginPicture, vaCreateBuffer, vaCreateConfig, vaCreateContext, vaCreateSurfaces, vaDeriveImage, vaDestroyBuffer,
        vaDestroyConfig, vaDestroyContext, vaDestroyImage, vaDestroySurfaces, vaEndPicture, vaErrorStr, vaGetDisplayDRM,
        vaInitialize, vaMapBuffer, vaMaxNumEntrypoints, vaPutImage, vaQueryConfigEntrypoints, vaQuerySurfaceStatus,
        vaRenderPicture, vaSyncSurface, vaTerminate, vaUnmapBuffer,
    );

    /// Opens libva once; why not, if it can't.
    pub fn load() -> Result<(), String> {
        static LOADED: OnceLock<Result<(), String>> = OnceLock::new();
        LOADED
            .get_or_init(|| unsafe {
                let lib = libc::dlopen(c"libva-drm.so.2".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
                if lib.is_null() {
                    let why = libc::dlerror();
                    return Err(if why.is_null() { "no libva-drm.so.2".into() } else { std::ffi::CStr::from_ptr(why).to_string_lossy().into_owned() });
                }
                for (name, slot) in NAMES {
                    let f = libc::dlsym(lib, name.as_ptr());
                    if f.is_null() {
                        return Err(format!("libva has no {name:?}"));
                    }
                    slot.store(f as usize, Ordering::Relaxed);
                }
                Ok(())
            })
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use crate::depacketize::AccessUnit;

    /// Skipped (passes) where there is no VA-API H.264 encoder (CI, the Mac).
    #[test]
    fn hardware_encodes_baseline_that_openh264_decodes() {
        let (w, h) = (640u32, 360u32);
        let mut enc = match super::Encoder::new((w, h), 600_000, 30, crate::encode_sw::Content::Camera) {
            Ok(e) => e,
            Err(e) => return eprintln!("no VA-API encoder here: {e}"),
        };
        let mut dec = crate::decode::Decoder::new();
        for n in 0..6u32 {
            // Grey with a bright bar moving right, studio range.
            let mut nv12 = vec![128u8; (w * h * 3 / 2) as usize];
            for row in 0..h as usize {
                nv12[row * w as usize..][(n as usize * 40)..(n as usize * 40 + 64)].fill(235);
            }
            let annex_b = enc.encode(nv12, n == 0 || n == 4).unwrap();
            let data = crate::encode_sw::avcc(&annex_b);
            let nalus: Vec<Vec<u8>> = crate::h264::avcc_nalus(&data).into_iter().map(<[u8]>::to_vec).collect();
            let key = nalus.iter().any(|u| u[0] & 0x1F == 5);
            assert_eq!(key, n == 0 || n == 4, "keyframes only when asked (frame {n})");
            if n == 0 {
                // SPS profile_idc 66 with constraint_set1: Constrained Baseline.
                let sps = nalus.iter().find(|u| u[0] & 0x1F == 7).expect("SPS before the keyframe");
                assert_eq!((sps[1], sps[2] & 0xC0, sps[3]), (66, 0xC0, 31));
            }
            let frame = dec.decode(&AccessUnit { nalus, keyframe: key, rtp_ts: n * 3000 }).unwrap().expect("a frame");
            assert_eq!(frame.size(), (w, h), "cropped to our size");
            let luma = frame.luma_pgm();
            let px = |x: usize| luma[luma.len() - (w * h) as usize + 100 * w as usize + x];
            assert!(px(n as usize * 40 + 32) > 200 && px(600) < 160, "bar {} rest {}", px(n as usize * 40 + 32), px(600));
            enc.set_rate(400_000 + n * 50_000, 30 - n).unwrap();
        }
    }
}

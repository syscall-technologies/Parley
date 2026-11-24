//! Camera effects (portable Rust, any platform): brightness, soft focus, background blur and
//! background image. They work on the captured NV12 planes between the capture and the
//! encoder, so the self view and what we send both show them; the mirror is the self view's
//! alone. The capture asks [`current`] every frame, and [`Processor`] does nothing (not even
//! a copy) while every effect is off. docs/calling.md §27.
//!
//! The person mask comes from MediaPipe's selfie segmenter (landscape, 256×144, Apache-2.0,
//! `assets/README.md`), run on the CPU by our own small runtime ([`crate::segment`]).

use std::sync::{Arc, Mutex};

/// The camera settings the capture applies.
#[derive(Debug, Clone, PartialEq)]
pub struct Effects {
    /// Mirror our self view (Teams' default). Never changes what others see.
    pub mirror: bool,
    /// Teams' "Adjust brightness": lifts a dark picture, leaves a bright one alone.
    pub brightness: bool,
    /// Soft focus strength, 0 (off) to 100.
    pub soft_focus: u8,
    pub background: Background,
}

impl Default for Effects {
    fn default() -> Self {
        Self { mirror: true, brightness: false, soft_focus: 0, background: Background::None }
    }
}

impl Effects {
    /// Whether the frames need processing at all (the mirror is the preview's own copy).
    pub fn any(&self) -> bool {
        self.brightness || self.soft_focus > 0 || self.background != Background::None
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Background {
    None,
    Blur,
    Image(Arc<Rgb>),
}

/// A decoded picture, 8-bit RGB rows without padding.
#[derive(Debug, PartialEq)]
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

static CURRENT: Mutex<Option<Arc<Effects>>> = Mutex::new(None);

/// What the next captured frames get (the app sets it from Settings, live).
pub fn set(effects: Effects) {
    *CURRENT.lock().unwrap() = Some(Arc::new(effects));
}

pub fn current() -> Arc<Effects> {
    CURRENT.lock().unwrap().clone().unwrap_or_default()
}

/// One NV12 frame: a luma plane and an interleaved CbCr plane at half size.
pub struct Planes<'a> {
    pub y: &'a [u8],
    pub y_stride: usize,
    pub uv: &'a [u8],
    pub uv_stride: usize,
    pub width: usize,
    pub height: usize,
    /// 0–255 (`420f`) rather than 16–235 (`420v`).
    pub full_range: bool,
}

pub struct PlanesMut<'a> {
    pub y: &'a mut [u8],
    pub y_stride: usize,
    pub uv: &'a mut [u8],
    pub uv_stride: usize,
}

use crate::segment::{self, H as MASK_H, W as MASK_W};

/// The effects' state across frames: the brightness gain, the segmenter and its last mask,
/// the scaled background picture and scratch buffers.
#[derive(Default)]
pub struct Processor {
    /// Smoothed brightness gamma (1 = none) and its lookup table.
    gamma: f32,
    lut: Vec<u8>,
    model: Option<Result<segment::Net, ()>>,
    /// The person mask at the model's size, smoothed over frames (0 background, 255 person).
    mask: Vec<u8>,
    /// The mask at luma and chroma size.
    mask_y: Vec<u8>,
    mask_uv: Vec<u8>,
    /// The background image scaled and converted for one frame size: Y, Cb, Cr planes.
    picture: Option<(Arc<Rgb>, usize, usize, bool, Vec<u8>, Vec<u8>, Vec<u8>)>,
    input: Vec<f32>,
    scratch: Vec<u8>,
    small: Vec<u8>,
    planes: [Vec<u8>; 2],
}

impl Processor {
    /// Writes `src` with `fx` applied into `dst` (same size). Call only when `fx.any()`.
    pub fn process(&mut self, fx: &Effects, src: &Planes, dst: &mut PlanesMut) {
        let (w, h) = (src.width & !1, src.height & !1);
        // Luma through the brightness curve (or as is), chroma as is.
        let lut = self.brightness_lut(fx.brightness, src);
        for row in 0..h {
            let (s, d) = (&src.y[row * src.y_stride..][..w], &mut dst.y[row * dst.y_stride..][..w]);
            match lut {
                Some(lut) => d.iter_mut().zip(s).for_each(|(d, s)| *d = lut[*s as usize]),
                None => d.copy_from_slice(s),
            }
        }
        for row in 0..h / 2 {
            dst.uv[row * dst.uv_stride..][..w].copy_from_slice(&src.uv[row * src.uv_stride..][..w]);
        }
        if fx.soft_focus > 0 {
            soft_focus(dst.y, dst.y_stride, w, h, fx.soft_focus, &mut self.small, &mut self.scratch);
        }
        if fx.background != Background::None && self.segment(src) {
            upscale(&self.mask, MASK_W, MASK_H, &mut self.mask_y, w, h);
            upscale(&self.mask, MASK_W, MASK_H, &mut self.mask_uv, w / 2, h / 2);
            match &fx.background {
                Background::Blur => self.blur_background(dst, w, h),
                Background::Image(rgb) => self.image_background(rgb, dst, w, h, src.full_range),
                Background::None => {}
            }
        }
    }

    /// The brightness table for this frame, `None` when it would change nothing. The gamma
    /// eases towards what brings the mean luma to 45 % (only ever brightening), so the
    /// picture doesn't pump when someone moves.
    fn brightness_lut(&mut self, on: bool, src: &Planes) -> Option<&[u8]> {
        if !on {
            self.gamma = 1.0;
            return None;
        }
        let (lo, span) = if src.full_range { (0.0, 255.0) } else { (16.0, 219.0) };
        let (mut sum, mut n) = (0u64, 0u64);
        for row in (0..src.height).step_by(8) {
            for &v in src.y[row * src.y_stride..][..src.width].iter().step_by(8) {
                sum += v as u64;
                n += 1;
            }
        }
        let mean = ((sum as f32 / n.max(1) as f32 - lo) / span).clamp(0.02, 1.0);
        let want = brightness_gamma(mean);
        let gamma = if self.gamma == 0.0 { want } else { self.gamma + (want - self.gamma) * 0.1 };
        if (gamma - self.gamma).abs() > 0.002 || self.lut.is_empty() {
            self.gamma = gamma;
            self.lut = (0..256).map(|v| {
                let x = ((v as f32 - lo) / span).clamp(0.0, 1.0);
                if (v as f32) < lo { v as u8 } else { (lo + x.powf(gamma) * span).round().min(255.0) as u8 }
            }).collect();
        }
        Some(&self.lut)
    }

    /// Runs the segmenter on `src` and blends its answer into [`Self::mask`]; false if the
    /// model can't run (logged once, the background stays).
    fn segment(&mut self, src: &Planes) -> bool {
        let model = self.model.get_or_insert_with(|| segment::Net::load().inspect_err(|e| log::warn!("effects: {e}")).map_err(|_| ()));
        let Ok(model) = model else { return false };
        model_input(src, &mut self.input);
        let person = model.run(&self.input);
        let fresh = self.mask.len() != MASK_W * MASK_H;
        self.mask.resize(MASK_W * MASK_H, 0);
        for (m, &p) in self.mask.iter_mut().zip(person) {
            let p = mask_curve(p);
            // Half the old mask: less flicker at the edges, little lag.
            *m = if fresh { p } else { ((*m as u16 + p as u16 + 1) / 2) as u8 };
        }
        true
    }

    fn blur_background(&mut self, dst: &mut PlanesMut, w: usize, h: usize) {
        // Each plane shrunk 8× (luma) or 4× (chroma), blurred there and blown back up: a wide,
        // cheap blur.
        let (cw, ch) = (w / 2, h / 2);
        deinterleave(dst.uv, dst.uv_stride, cw, ch, &mut self.planes);
        blur_plane(dst.y, dst.y_stride, w, h, 8, &mut self.small, &mut self.scratch);
        composite(dst.y, dst.y_stride, 1, 0, &self.scratch, w, h, &self.mask_y);
        for (c, plane) in self.planes.iter().enumerate() {
            blur_plane(plane, cw, cw, ch, 4, &mut self.small, &mut self.scratch);
            composite(dst.uv, dst.uv_stride, 2, c, &self.scratch, cw, ch, &self.mask_uv);
        }
    }

    fn image_background(&mut self, rgb: &Arc<Rgb>, dst: &mut PlanesMut, w: usize, h: usize, full_range: bool) {
        if !self.picture.as_ref().is_some_and(|p| Arc::ptr_eq(&p.0, rgb) && (p.1, p.2, p.3) == (w, h, full_range)) {
            let (y, cb, cr) = picture_planes(rgb, w, h, full_range);
            self.picture = Some((rgb.clone(), w, h, full_range, y, cb, cr));
        }
        let Some((_, _, _, _, y, cb, cr)) = &self.picture else { return };
        composite(dst.y, dst.y_stride, 1, 0, y, w, h, &self.mask_y);
        composite(dst.uv, dst.uv_stride, 2, 0, cb, w / 2, h / 2, &self.mask_uv);
        composite(dst.uv, dst.uv_stride, 2, 1, cr, w / 2, h / 2, &self.mask_uv);
    }
}

/// The gamma that brings a mean luma of `mean` (0–1) up to 45 %: between 0.55 (a very dark
/// room) and 1 (already bright enough).
fn brightness_gamma(mean: f32) -> f32 {
    if mean >= 0.45 { 1.0 } else { (0.45f32.ln() / mean.ln()).clamp(0.55, 1.0) }
}

/// The model's probability to a mask value with firmer edges: below 0.25 background, above
/// 0.75 person, a smooth ramp between.
fn mask_curve(p: f32) -> u8 {
    let t = ((p - 0.25) / 0.5).clamp(0.0, 1.0);
    (t * t * (3.0 - 2.0 * t) * 255.0).round() as u8
}

/// `src` shrunk to the model's 256×144 as planar RGB in 0–1 (BT.709), nearest sample.
fn model_input(src: &Planes, out: &mut Vec<f32>) {
    out.resize(3 * MASK_W * MASK_H, 0.0);
    let (lo, span) = if src.full_range { (0.0, 255.0) } else { (16.0, 219.0) };
    let cspan = if src.full_range { 255.0 } else { 224.0 };
    let n = MASK_W * MASK_H;
    for my in 0..MASK_H {
        let y = (my * 2 + 1) * src.height / (MASK_H * 2);
        for mx in 0..MASK_W {
            let x = (mx * 2 + 1) * src.width / (MASK_W * 2);
            let l = (src.y[y * src.y_stride + x] as f32 - lo) / span;
            let at = (y / 2) * src.uv_stride + (x & !1);
            let (cb, cr) = ((src.uv[at] as f32 - 128.0) / cspan, (src.uv[at + 1] as f32 - 128.0) / cspan);
            let i = my * MASK_W + mx;
            out[i] = (l + 1.5748 * cr).clamp(0.0, 1.0);
            out[n + i] = (l - 0.1873 * cb - 0.4681 * cr).clamp(0.0, 1.0);
            out[2 * n + i] = (l + 1.8556 * cb).clamp(0.0, 1.0);
        }
    }
}

/// Soft focus: the luma pulled towards a 4×-shrunk blur of itself where they differ a little
/// (skin), not where they differ a lot (edges, eyes, hair), by up to 60 % at full strength.
fn soft_focus(y: &mut [u8], stride: usize, w: usize, h: usize, strength: u8, small: &mut Vec<u8>, blurred: &mut Vec<u8>) {
    let (sw, sh) = (w / 4, h / 4);
    shrink(y, stride, w, h, 4, small);
    box_blur(small, sw, sh, 1);
    upscale(small, sw, sh, blurred, w, h);
    let s = strength.min(100) as i32 * 154 / 100; // 0–154 of 256
    for row in 0..h {
        let line = &mut y[row * stride..][..w];
        for (v, &b) in line.iter_mut().zip(&blurred[row * w..][..w]) {
            let d = b as i32 - *v as i32;
            // Full weight up to a difference of 8, none from 32.
            let edge = (32 - d.abs()).clamp(0, 24) * 256 / 24;
            *v = (*v as i32 + (d * s * edge >> 16)) as u8;
        }
    }
}

/// `plane` blurred wide into `out` (`w`×`h`, no padding): shrunk by `factor`, two box passes,
/// scaled back up.
fn blur_plane(plane: &[u8], stride: usize, w: usize, h: usize, factor: usize, small: &mut Vec<u8>, out: &mut Vec<u8>) {
    let (sw, sh) = (w / factor, h / factor);
    shrink(plane, stride, w, h, factor, small);
    box_blur(small, sw, sh, 2);
    box_blur(small, sw, sh, 2);
    upscale(small, sw, sh, out, w, h);
}

/// Averages each `factor`×`factor` block of `src` into `out` (`w / factor` × `h / factor`).
fn shrink(src: &[u8], stride: usize, w: usize, h: usize, factor: usize, out: &mut Vec<u8>) {
    let (sw, sh) = (w / factor, h / factor);
    out.clear();
    out.resize(sw * sh, 0);
    let mut sums = vec![0u32; sw];
    let area = (factor * factor) as u32;
    for oy in 0..sh {
        sums.iter_mut().for_each(|s| *s = 0);
        for row in oy * factor..(oy + 1) * factor {
            let line = &src[row * stride..][..sw * factor];
            for (s, block) in sums.iter_mut().zip(line.chunks_exact(factor)) {
                *s += block.iter().map(|&v| v as u32).sum::<u32>();
            }
        }
        for (o, s) in out[oy * sw..][..sw].iter_mut().zip(&sums) {
            *o = ((s + area / 2) / area) as u8;
        }
    }
}

/// A separable box blur of radius `r` in place, edges clamped.
fn box_blur(p: &mut [u8], w: usize, h: usize, r: usize) {
    if w == 0 || h == 0 {
        return;
    }
    let mut line = Vec::with_capacity(w.max(h));
    let n = (2 * r + 1) as u32;
    let mut pass = |get: &dyn Fn(&[u8], usize) -> u8, len: usize, p: &mut [u8], put: &dyn Fn(&mut [u8], usize, u8)| {
        line.clear();
        line.extend((0..len).map(|i| get(p, i)));
        let at = |i: isize| line[i.clamp(0, len as isize - 1) as usize] as u32;
        let mut sum: u32 = (-(r as isize)..=r as isize).map(at).sum();
        for i in 0..len {
            put(p, i, ((sum + n / 2) / n) as u8);
            sum = sum + at(i as isize + r as isize + 1) - at(i as isize - r as isize);
        }
    };
    for row in 0..h {
        pass(&|p, i| p[row * w + i], w, p, &|p, i, v| p[row * w + i] = v);
    }
    for col in 0..w {
        pass(&|p, i| p[i * w + col], h, p, &|p, i, v| p[i * w + col] = v);
    }
}

/// Bilinear scaling of `src` (`sw`×`sh`) to `out` (`w`×`h`, centres aligned, edges clamped),
/// in 8-bit fixed point.
fn upscale(src: &[u8], sw: usize, sh: usize, out: &mut Vec<u8>, w: usize, h: usize) {
    out.clear();
    out.resize(w * h, 0);
    if sw == 0 || sh == 0 {
        return;
    }
    // For each output column: the left source column and the right one's weight (0–256).
    let coord = |i: usize, n: usize, sn: usize| {
        let f = ((i as f32 + 0.5) * sn as f32 / n as f32 - 0.5).max(0.0);
        let i0 = (f as usize).min(sn - 1);
        (i0, (i0 + 1).min(sn - 1), ((f - i0 as f32) * 256.0) as u32)
    };
    let cols: Vec<_> = (0..w).map(|x| coord(x, w, sw)).collect();
    for y in 0..h {
        let (y0, y1, fy) = coord(y, h, sh);
        let (r0, r1) = (&src[y0 * sw..][..sw], &src[y1 * sw..][..sw]);
        for (o, &(x0, x1, fx)) in out[y * w..][..w].iter_mut().zip(&cols) {
            let top = r0[x0] as u32 * (256 - fx) + r0[x1] as u32 * fx;
            let bottom = r1[x0] as u32 * (256 - fx) + r1[x1] as u32 * fx;
            *o = ((top * (256 - fy) + bottom * fy + (1 << 15)) >> 16) as u8;
        }
    }
}

/// Splits the interleaved CbCr plane into two planes of `cw`×`ch`.
fn deinterleave(uv: &[u8], stride: usize, cw: usize, ch: usize, out: &mut [Vec<u8>; 2]) {
    for (c, plane) in out.iter_mut().enumerate() {
        plane.clear();
        plane.extend((0..ch).flat_map(|row| uv[row * stride..][..cw * 2].iter().skip(c).step_by(2).copied()));
    }
}

/// Mixes `bg` (`w`×`h`, no padding) under the picture where the mask says background:
/// `dst[x * step + offset]` keeps `mask / 255` of itself.
#[allow(clippy::too_many_arguments)]
fn composite(dst: &mut [u8], stride: usize, step: usize, offset: usize, bg: &[u8], w: usize, h: usize, mask: &[u8]) {
    for row in 0..h {
        let line = &mut dst[row * stride..][..w * step];
        let (bg, mask) = (&bg[row * w..][..w], &mask[row * w..][..w]);
        for ((v, &b), &m) in line.iter_mut().skip(offset).step_by(step).zip(bg).zip(mask) {
            let m = m as u32;
            *v = ((*v as u32 * m + b as u32 * (255 - m) + 127) / 255) as u8;
        }
    }
}

/// The picture scaled to cover `w`×`h` (cropped to the middle) as Y, Cb and Cr planes (BT.709),
/// chroma at half size.
fn picture_planes(rgb: &Rgb, w: usize, h: usize, full_range: bool) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let (pw, ph) = (rgb.width as usize, rgb.height as usize);
    let (mut y, mut cb, mut cr) = (vec![0u8; w * h], vec![128u8; w / 2 * (h / 2)], vec![128u8; w / 2 * (h / 2)]);
    if pw == 0 || ph == 0 || rgb.pixels.len() < pw * ph * 3 {
        return (y, cb, cr);
    }
    // Cover: the scale that fills both sides, centred.
    let scale = (pw as f32 / w as f32).min(ph as f32 / h as f32);
    let (ox, oy) = ((pw as f32 - w as f32 * scale) / 2.0, (ph as f32 - h as f32 * scale) / 2.0);
    let (lo, span, cspan) = if full_range { (0.0, 255.0, 255.0) } else { (16.0, 219.0, 224.0) };
    let px = |x: usize, yy: usize| {
        let sx = ((ox + (x as f32 + 0.5) * scale) as usize).min(pw - 1);
        let sy = ((oy + (yy as f32 + 0.5) * scale) as usize).min(ph - 1);
        let p = &rgb.pixels[(sy * pw + sx) * 3..][..3];
        (p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0)
    };
    for row in 0..h {
        for x in 0..w {
            let (r, g, b) = px(x, row);
            let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            y[row * w + x] = (lo + l * span).round() as u8;
            if row % 2 == 0 && x % 2 == 0 {
                let i = row / 2 * (w / 2) + x / 2;
                if i < cb.len() {
                    cb[i] = (128.0 + (b - l) / 1.8556 * cspan).round().clamp(0.0, 255.0) as u8;
                    cr[i] = (128.0 + (r - l) / 1.5748 * cspan).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    (y, cb, cr)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Frame {
        y: Vec<u8>,
        uv: Vec<u8>,
        w: usize,
        h: usize,
    }

    impl Frame {
        fn new(w: usize, h: usize, luma: impl Fn(usize, usize) -> u8) -> Self {
            Self { y: (0..w * h).map(|i| luma(i % w, i / w)).collect(), uv: vec![128; w * h / 2], w, h }
        }
        fn planes(&self) -> Planes<'_> {
            Planes { y: &self.y, y_stride: self.w, uv: &self.uv, uv_stride: self.w, width: self.w, height: self.h, full_range: true }
        }
        fn run(&self, p: &mut Processor, fx: &Effects) -> Frame {
            let mut out = Frame { y: vec![0; self.y.len()], uv: vec![0; self.uv.len()], w: self.w, h: self.h };
            p.process(fx, &self.planes(), &mut PlanesMut { y: &mut out.y, y_stride: self.w, uv: &mut out.uv, uv_stride: self.w });
            out
        }
    }

    fn mean(v: &[u8]) -> f32 {
        v.iter().map(|&v| v as f32).sum::<f32>() / v.len() as f32
    }

    #[test]
    fn off_by_default_and_live() {
        assert!(!Effects::default().any());
        assert!(Effects::default().mirror, "the self view is mirrored, as in Teams");
        assert!(!Effects { mirror: false, ..Effects::default() }.any(), "the mirror needs no processing");
        assert!(Effects { soft_focus: 1, ..Effects::default() }.any());
        assert!(Effects { background: Background::Blur, ..Effects::default() }.any());
        set(Effects { brightness: true, ..Effects::default() });
        assert!(current().brightness);
        set(Effects::default());
        assert_eq!(*current(), Effects::default());
    }

    #[test]
    fn brightness_lifts_dark_pictures_only() {
        assert_eq!(brightness_gamma(0.6), 1.0);
        assert!(brightness_gamma(0.2) < 0.6);
        assert_eq!(brightness_gamma(0.02), 0.55, "capped");
        let fx = Effects { brightness: true, ..Effects::default() };
        let dark = Frame::new(64, 36, |x, _| 20 + x as u8);
        let mut p = Processor::default();
        let out = dark.run(&mut p, &fx);
        assert!(mean(&out.y) > mean(&dark.y) * 1.5, "{} from {}", mean(&out.y), mean(&dark.y));
        assert!(out.y.windows(2).take(63).all(|w| w[0] <= w[1]), "the order of shades is kept");
        assert_eq!(out.uv, dark.uv);
        let bright = Frame::new(64, 36, |x, _| 140 + x as u8);
        assert_eq!(bright.run(&mut Processor::default(), &fx).y, bright.y, "nothing to lift");
    }

    #[test]
    fn soft_focus_smooths_noise_and_keeps_edges() {
        // Fine noise on the left (skin), a hard black/white edge on the right.
        let f = Frame::new(64, 32, |x, y| if x < 32 { 120 + ((x * 7 + y * 13) % 5) as u8 * 3 } else if x < 48 { 20 } else { 230 });
        let out = f.run(&mut Processor::default(), &Effects { soft_focus: 100, ..Effects::default() });
        let spread = |fr: &Frame| {
            let left: Vec<u8> = (4..28).flat_map(|y| (4..20).map(move |x| (x, y))).map(|(x, y)| fr.y[y * 64 + x]).collect();
            left.iter().max().unwrap() - left.iter().min().unwrap()
        };
        assert!(spread(&out) < spread(&f), "{} < {}", spread(&out), spread(&f));
        assert_eq!((out.y[10 * 64 + 40], out.y[10 * 64 + 56]), (20, 230), "the edge stays sharp");
        let off = f.run(&mut Processor::default(), &Effects { brightness: true, ..Effects::default() });
        assert_eq!(off.y, f.y, "brightness on a mid-grey picture alone changes nothing");
    }

    #[test]
    fn scaling_and_blur() {
        let mut small = Vec::new();
        shrink(&[0, 4, 8, 12, 0, 4, 8, 12], 4, 4, 2, 2, &mut small);
        assert_eq!(small, [2, 10]);
        let mut big = Vec::new();
        upscale(&[0, 255], 2, 1, &mut big, 4, 1);
        assert_eq!(big, [0, 64, 191, 255]);
        upscale(&[7], 1, 1, &mut big, 3, 2);
        assert_eq!(big, [7; 6]);
        let mut p = vec![0, 0, 90, 0, 0];
        box_blur(&mut p, 5, 1, 1);
        assert_eq!(p, [0, 30, 30, 30, 0]);
        let mut uv = [Vec::new(), Vec::new()];
        deinterleave(&[1, 2, 3, 4, 9, 9, 5, 6, 7, 8, 9, 9], 6, 2, 2, &mut uv);
        assert_eq!(uv, [vec![1, 3, 5, 7], vec![2, 4, 6, 8]]);
    }

    #[test]
    fn composite_follows_the_mask() {
        let mut dst = vec![200, 1, 200, 1];
        composite(&mut dst, 4, 2, 0, &[0, 100], 2, 1, &[255, 0]);
        assert_eq!(dst, [200, 1, 100, 1], "person kept, background replaced, other channel untouched");
        assert_eq!((mask_curve(0.1), mask_curve(0.5), mask_curve(0.9)), (0, 128, 255));
    }

    #[test]
    fn picture_covers_the_frame() {
        // A 4×1 picture, red | green | blue | white, covering 2×2: the middle two columns.
        let rgb = Rgb { width: 4, height: 1, pixels: vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255] };
        let (y, cb, cr) = picture_planes(&rgb, 2, 2, true);
        assert_eq!(y, [182, 18, 182, 18], "green then blue");
        assert_eq!((cb.len(), cr.len()), (1, 1));
        let (y, ..) = picture_planes(&Rgb { width: 1, height: 1, pixels: vec![255, 255, 255] }, 2, 2, false);
        assert_eq!(y, [235; 4], "video range white");
    }

    #[test]
    fn segmenter_finds_nothing_in_a_flat_wall_and_runs() {
        let mut p = Processor::default();
        let wall = Frame::new(256, 144, |_, _| 128);
        let image = Arc::new(Rgb { width: 1, height: 1, pixels: vec![0, 0, 0] });
        let out = wall.run(&mut p, &Effects { background: Background::Image(image), ..Effects::default() });
        assert!(matches!(p.model, Some(Ok(_))), "the bundled model loads");
        assert_eq!(p.mask.len(), MASK_W * MASK_H);
        assert!(mean(&out.y) < 64.0, "an empty room is all background: {}", mean(&out.y));
    }

    /// Per-frame cost of each effect at 720p and 1080p: `cargo test -p teams-media --release
    /// effects::tests::cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn cost() {
        let image = Arc::new(Rgb { width: 1920, height: 1080, pixels: (0..1920 * 1080 * 3).map(|i| (i % 251) as u8).collect() });
        let cases = [
            ("brightness", Effects { brightness: true, ..Effects::default() }),
            ("soft focus", Effects { soft_focus: 50, ..Effects::default() }),
            ("blur", Effects { background: Background::Blur, ..Effects::default() }),
            ("image", Effects { background: Background::Image(image), ..Effects::default() }),
            ("all", Effects { brightness: true, soft_focus: 50, background: Background::Blur, ..Effects::default() }),
        ];
        for (w, h) in [(1280, 720), (1920, 1080)] {
            let f = Frame::new(w, h, |x, y| ((x ^ y) & 0xff) as u8);
            for (name, fx) in &cases {
                let mut p = Processor::default();
                f.run(&mut p, fx);
                let t = std::time::Instant::now();
                for _ in 0..30 {
                    f.run(&mut p, fx);
                }
                println!("{w}x{h} {name}: {:.1} ms/frame", t.elapsed().as_secs_f64() * 1000.0 / 30.0);
            }
        }
    }
}

//! A small CPU runtime for the person segmenter (MediaPipe's selfie segmenter, landscape,
//! Apache-2.0; `assets/README.md`): the ten operations that model uses, in plain portable Rust,
//! on NCHW f32 tensors. Instead of an inference library (tract added 14 MB to the binary; this
//! adds the model's 218 KB). The model file is written by `tools/segmodel/export.py`.

/// The model's input and output size.
pub const W: usize = 256;
pub const H: usize = 144;

static MODEL: &[u8] = include_bytes!("../assets/selfie_segmenter_landscape.bin");

enum Op {
    Conv { i: usize, k: usize, stride: usize, group: usize, pad: (usize, usize), w: Vec<f32>, b: Vec<f32> },
    /// Kernel 2×2, stride 2.
    Up { i: usize, w: Vec<f32>, b: Vec<f32> },
    Add(usize, usize),
    Mul(usize, usize),
    Relu(usize),
    HardSwish(usize),
    Sigmoid(usize),
    /// Over height and width, per channel.
    Mean(usize),
    /// Bilinear, half-pixel centres.
    Resize(usize),
}

pub struct Net {
    /// Each tensor's (channels, height, width).
    shapes: Vec<(usize, usize, usize)>,
    ops: Vec<(Op, usize)>,
    input: usize,
    output: usize,
    /// Every tensor's values, reused from run to run.
    values: Vec<Vec<f32>>,
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn u32(&mut self) -> Option<usize> {
        let (v, rest) = self.0.split_first_chunk::<4>()?;
        self.0 = rest;
        Some(u32::from_le_bytes(*v) as usize)
    }
    fn f16s(&mut self) -> Option<Vec<f32>> {
        let n = self.u32()?;
        let bytes = self.0.get(..n * 2)?;
        self.0 = &self.0[n * 2..];
        Some(bytes.chunks_exact(2).map(|b| f16(u16::from_le_bytes([b[0], b[1]]))).collect())
    }
}

/// IEEE half to f32.
fn f16(h: u16) -> f32 {
    let (sign, exp, frac) = ((h >> 15) as u32, ((h >> 10) & 0x1f) as u32, (h & 0x3ff) as u32);
    let bits = match exp {
        0 if frac == 0 => sign << 31,
        // Subnormal: frac × 2^-24.
        0 => return if sign == 1 { -1.0 } else { 1.0 } * frac as f32 / (1 << 24) as f32,
        31 => (sign << 31) | 0x7f80_0000 | (frac << 13),
        _ => (sign << 31) | ((exp + 112) << 23) | (frac << 13),
    };
    f32::from_bits(bits)
}

impl Net {
    /// The bundled model.
    pub fn load() -> Result<Net, String> {
        Self::parse(MODEL).ok_or_else(|| "segmenter: bad model file".to_string())
    }

    fn parse(data: &[u8]) -> Option<Net> {
        let mut r = Reader(data.strip_prefix(b"PSEG")?);
        (r.u32()? == 1).then_some(())?;
        let (tensors, count, input, output) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
        let shapes: Vec<_> = (0..tensors).map(|_| Some((r.u32()?, r.u32()?, r.u32()?))).collect::<Option<_>>()?;
        let mut ops = Vec::with_capacity(count);
        for _ in 0..count {
            let op = match r.u32()? {
                0 => {
                    let (i, k, stride, group, top, left) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?);
                    Op::Conv { i, k, stride, group, pad: (top, left), w: r.f16s()?, b: r.f16s()? }
                }
                1 => Op::Up { i: r.u32()?, w: r.f16s()?, b: r.f16s()? },
                2 => Op::Add(r.u32()?, r.u32()?),
                3 => Op::Mul(r.u32()?, r.u32()?),
                4 => Op::Relu(r.u32()?),
                5 => Op::HardSwish(r.u32()?),
                6 => Op::Sigmoid(r.u32()?),
                7 => Op::Mean(r.u32()?),
                8 => Op::Resize(r.u32()?),
                _ => return None,
            };
            ops.push((op, r.u32()?));
        }
        // Every index and weight count must fit, so `run` never goes out of bounds.
        let ok = |t: usize| t < shapes.len();
        let size = |t: usize| shapes[t].0 * shapes[t].1 * shapes[t].2;
        let valid = ok(input) && ok(output) && shapes[input] == (3, H, W) && shapes[output] == (1, H, W) && ops.iter().all(|(op, o)| {
            ok(*o) && match op {
                Op::Conv { i, k, stride, group, w, b, .. } => {
                    ok(*i) && *group > 0 && *stride > 0 && shapes[*i].0 % group == 0 && w.len() == shapes[*o].0 * shapes[*i].0 / group * k * k && b.len() == shapes[*o].0
                }
                Op::Up { i, w, b } => ok(*i) && w.len() == shapes[*i].0 * shapes[*o].0 * 4 && b.len() == shapes[*o].0 && shapes[*o].1 == shapes[*i].1 * 2 && shapes[*o].2 == shapes[*i].2 * 2,
                Op::Add(a, b) | Op::Mul(a, b) => ok(*a) && ok(*b) && size(*a) == size(*o) && (size(*b) == size(*o) || size(*b) == shapes[*o].0),
                Op::Relu(i) | Op::HardSwish(i) | Op::Sigmoid(i) => ok(*i) && size(*i) == size(*o),
                Op::Mean(i) => ok(*i) && shapes[*o].0 == shapes[*i].0,
                Op::Resize(i) => ok(*i) && shapes[*o].0 == shapes[*i].0,
            }
        });
        valid.then(|| Net { values: shapes.iter().map(|&(c, h, w)| vec![0.0; c * h * w]).collect(), shapes, ops, input, output })
    }

    /// The person probability (0–1) for each pixel of a planar RGB picture in 0–1, `W`×`H`.
    pub fn run(&mut self, rgb: &[f32]) -> &[f32] {
        self.values[self.input].copy_from_slice(&rgb[..3 * W * H]);
        for (op, o) in &self.ops {
            // The output tensor is taken out while the inputs are read.
            let mut out = std::mem::take(&mut self.values[*o]);
            let (oc, oh, ow) = self.shapes[*o];
            let v = &self.values;
            match op {
                Op::Conv { i, k, stride, group, pad, w, b } => conv(&v[*i], self.shapes[*i], &mut out, (oc, oh, ow), *k, *stride, *group, *pad, w, b),
                Op::Up { i, w, b } => up(&v[*i], self.shapes[*i], &mut out, (oc, oh, ow), w, b),
                Op::Add(a, b) => binary(&v[*a], &v[*b], &mut out, oh * ow, |x, y| x + y),
                Op::Mul(a, b) => binary(&v[*a], &v[*b], &mut out, oh * ow, |x, y| x * y),
                Op::Relu(i) => out.iter_mut().zip(&v[*i]).for_each(|(o, &x)| *o = x.max(0.0)),
                Op::HardSwish(i) => out.iter_mut().zip(&v[*i]).for_each(|(o, &x)| *o = x * (x + 3.0).clamp(0.0, 6.0) / 6.0),
                Op::Sigmoid(i) => out.iter_mut().zip(&v[*i]).for_each(|(o, &x)| *o = 1.0 / (1.0 + (-x).exp())),
                Op::Mean(i) => {
                    let (_, h, w) = self.shapes[*i];
                    out.iter_mut().zip(v[*i].chunks_exact(h * w)).for_each(|(o, c)| *o = c.iter().sum::<f32>() / (h * w) as f32);
                }
                Op::Resize(i) => resize(&v[*i], self.shapes[*i], &mut out, (oh, ow)),
            }
            self.values[*o] = out;
        }
        &self.values[self.output]
    }
}

/// `a ∘ b`, where `b` is the same size or one value per channel (`plane` values each).
fn binary(a: &[f32], b: &[f32], out: &mut [f32], plane: usize, f: impl Fn(f32, f32) -> f32) {
    if b.len() == a.len() {
        out.iter_mut().zip(a.iter().zip(b)).for_each(|(o, (&x, &y))| *o = f(x, y));
    } else {
        for ((o, a), &y) in out.chunks_exact_mut(plane).zip(a.chunks_exact(plane)).zip(b) {
            o.iter_mut().zip(a).for_each(|(o, &x)| *o = f(x, y));
        }
    }
}

/// A grouped 2-D convolution (dense with `group` 1, depthwise with `group` = channels),
/// zero padding `pad` before the first row and column. Each kernel tap adds a weighted input
/// row to the output rows of every output channel of its group, so the inner loop runs over
/// contiguous pixels (vectorised) and a strided row is gathered once.
#[allow(clippy::too_many_arguments)]
fn conv(x: &[f32], (ic, ih, iw): (usize, usize, usize), out: &mut [f32], (oc, oh, ow): (usize, usize, usize), k: usize, s: usize, group: usize, (pt, pl): (usize, usize), w: &[f32], b: &[f32]) {
    if k == 1 && s == 1 && (pt, pl) == (0, 0) && ih > 1 {
        // Pointwise: each plane is one long row.
        return conv(x, (ic, 1, ih * iw), out, (oc, 1, oh * ow), 1, 1, group, (0, 0), w, b);
    }
    let (icg, ocg) = (ic / group, oc / group);
    for co in 0..oc {
        out[co * oh * ow..][..oh * ow].fill(b[co]);
    }
    let mut gathered = vec![0f32; ow];
    for ci in 0..ic {
        let (g, cig) = (ci / icg, ci % icg);
        let plane = &x[ci * ih * iw..][..ih * iw];
        for ky in 0..k {
            for kx in 0..k {
                // Output columns whose input column `ox * s + kx - pl` is inside the picture.
                let x0 = pl.saturating_sub(kx).div_ceil(s);
                let x1 = (iw + pl).saturating_sub(kx).div_ceil(s).min(ow);
                if x0 >= x1 {
                    continue;
                }
                let first = x0 * s + kx - pl;
                for oy in 0..oh {
                    let Some(iy) = (oy * s + ky).checked_sub(pt).filter(|&iy| iy < ih) else { continue };
                    let row = &plane[iy * iw..][..iw];
                    let src: &[f32] = if s == 1 {
                        &row[first..first + x1 - x0]
                    } else {
                        gathered.iter_mut().zip(row[first..].iter().step_by(s)).take(x1 - x0).for_each(|(d, &v)| *d = v);
                        &gathered[..x1 - x0]
                    };
                    for co in g * ocg..(g + 1) * ocg {
                        let wv = w[((co * icg + cig) * k + ky) * k + kx];
                        let orow = &mut out[(co * oh + oy) * ow..][x0..x1];
                        orow.iter_mut().zip(src).for_each(|(o, &v)| *o += wv * v);
                    }
                }
            }
        }
    }
}

/// Transposed convolution, kernel 2×2 stride 2 (each input pixel becomes a 2×2 block).
/// Weights are (in, out, 2, 2).
fn up(x: &[f32], (ic, ih, iw): (usize, usize, usize), out: &mut [f32], (oc, oh, ow): (usize, usize, usize), w: &[f32], b: &[f32]) {
    for co in 0..oc {
        out[co * oh * ow..][..oh * ow].fill(b[co]);
    }
    for ci in 0..ic {
        let plane = &x[ci * ih * iw..][..ih * iw];
        for co in 0..oc {
            let t = &w[(ci * oc + co) * 4..][..4];
            let o = &mut out[co * oh * ow..][..oh * ow];
            for y in 0..ih {
                for dy in 0..2 {
                    let orow = &mut o[(2 * y + dy) * ow..][..ow];
                    for (pair, &v) in orow.chunks_exact_mut(2).zip(&plane[y * iw..][..iw]) {
                        pair[0] += t[dy * 2] * v;
                        pair[1] += t[dy * 2 + 1] * v;
                    }
                }
            }
        }
    }
}

/// Bilinear resize per channel, half-pixel centres, edges clamped.
fn resize(x: &[f32], (c, ih, iw): (usize, usize, usize), out: &mut [f32], (oh, ow): (usize, usize)) {
    let coord = |o: usize, n_out: usize, n_in: usize| {
        let f = ((o as f32 + 0.5) * n_in as f32 / n_out as f32 - 0.5).max(0.0);
        let i0 = (f as usize).min(n_in - 1);
        (i0, (i0 + 1).min(n_in - 1), f - i0 as f32)
    };
    let cols: Vec<_> = (0..ow).map(|o| coord(o, ow, iw)).collect();
    for ch in 0..c {
        let plane = &x[ch * ih * iw..][..ih * iw];
        for oy in 0..oh {
            let (y0, y1, fy) = coord(oy, oh, ih);
            for (o, &(x0, x1, fx)) in out[(ch * oh + oy) * ow..][..ow].iter_mut().zip(&cols) {
                let top = plane[y0 * iw + x0] * (1.0 - fx) + plane[y0 * iw + x1] * fx;
                let bottom = plane[y1 * iw + x0] * (1.0 - fx) + plane[y1 * iw + x1] * fx;
                *o = top * (1.0 - fy) + bottom * fy;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixture's input (`export.py --fixture`): a bright head and shoulders on a dark wall.
    fn pattern() -> Vec<f32> {
        let mut v = vec![0.0; 3 * H * W];
        for (c, tint) in [1.0f32, 0.5, -1.0].into_iter().enumerate() {
            for y in 0..H {
                for x in 0..W {
                    let (xf, yf) = (x as f32, y as f32);
                    let head = ((xf - 128.0) / 34.0).powi(2) + ((yf - 58.0) / 42.0).powi(2) < 1.0;
                    let body = ((xf - 128.0) / 90.0).powi(2) + ((yf - 160.0) / 62.0).powi(2) < 1.0;
                    v[(c * H + y) * W + x] = if head || body { 0.8 } else { 0.15 } + 0.05 * (xf * 0.3 + yf * 0.2).sin() * tint;
                }
            }
        }
        v
    }

    #[test]
    fn half_floats() {
        assert_eq!([0x3c00, 0xc000, 0x0000, 0x3555, 0x7bff, 0x0001].map(f16), [1.0, -2.0, 0.0, 0.33325195, 65504.0, 5.9604645e-8]);
    }

    #[test]
    fn matches_onnxruntime() {
        let mut net = Net::load().unwrap();
        let person = net.run(&pattern()).to_vec();
        // The fixture holds onnxruntime's logits; compare probabilities.
        let want: Vec<f32> = include_str!("../assets/segment_fixture.txt").split(' ').map(|v| 1.0 / (1.0 + (-v.parse::<f32>().unwrap()).exp())).collect();
        let got: Vec<f32> = person.iter().step_by(7).copied().collect();
        assert_eq!(got.len(), want.len());
        let worst = got.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(worst < 2e-3, "max difference {worst}");
        // The figure is found: its middle is person, the corners wall.
        assert!(person[60 * W + 128] > 0.9 && person[5 * W + 5] < 0.1, "{} {}", person[60 * W + 128], person[5 * W + 5]);
    }

    #[test]
    fn bad_files_are_refused() {
        assert!(Net::parse(b"PSEG").is_none());
        assert!(Net::parse(&MODEL[..MODEL.len() - 1]).is_none());
        let mut wrong = MODEL.to_vec();
        wrong[4] = 2;
        assert!(Net::parse(&wrong).is_none(), "another version");
    }

    /// `cargo test -p teams-media --release segment::tests::speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn speed() {
        let mut net = Net::load().unwrap();
        let input = pattern();
        net.run(&input);
        let t = std::time::Instant::now();
        for _ in 0..100 {
            net.run(&input);
        }
        println!("{:.2} ms per run", t.elapsed().as_secs_f64() * 10.0);
    }
}

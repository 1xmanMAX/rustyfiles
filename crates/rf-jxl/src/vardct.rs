//! The lossy transform: 8x8 DCT blocks of the XYB planes, quantized, and the tokens the coefficients become.
//!
//! Numbers here come from the decoder's way of undoing each step (dequantization with its default weights, the bias
//! it applies to small values, the colour-from-luma terms); the encoder just runs those steps forward.

use std::sync::OnceLock;

use crate::ans::Token;
use crate::modular::{Chan, pack_signed};

/// Blocks per group side (groups are 256 pixels).
pub const GROUP_BLOCKS: usize = 32;

/// How the decoder weighs the coefficients of the 8x8 DCT, X, Y and B (the "distance band" parameters of the
/// default library table).
pub const DCT8_BANDS: [[f32; 6]; 3] = [
    [3150.0, 0.0, -0.4, -0.4, -0.4, -2.0],
    [560.0, 0.0, -0.3, -0.3, -0.3, -0.3],
    [512.0, -2.0, -1.0, 0.0, -1.0, -2.0],
];

/// The low-frequency image's quantization factors, X, Y, B.
pub const LF_QUANT: [f32; 3] = [1.0 / 4096.0, 1.0 / 512.0, 1.0 / 256.0];
/// Where small quantized values land again (X, Y, B), and the pull toward zero of the bigger ones.
const QUANT_BIAS: [f32; 3] = [1.0 - 0.05465007330715401, 1.0 - 0.07005449891748593, 1.0 - 0.049935103337343655];
const QUANT_BIAS_NUM: f32 = 0.145;

pub const COEFF_FREQ_CONTEXT: [usize; 64] = [
    0xBAD, 0, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26, 28, 30, 30, 32, 32, 34, 34, 36, 36, 38, 38, 40, 40, 42, 42, 44,
    44, 46, 46, 46, 46, 48, 48, 48, 48, 50, 50, 50, 50, 52, 52, 52, 52, 54, 54, 54, 54, 56, 56, 56, 56, 58, 58, 58, 58, 60, 60,
    60, 60,
];

pub const COEFF_NUM_NONZERO_CONTEXT: [usize; 64] = [
    0xBAD, 0, 62, 124, 124, 186, 186, 186, 186, 246, 246, 246, 246, 304, 304, 304, 304, 304, 304, 304, 304, 360, 360, 360, 360,
    360, 360, 360, 360, 360, 360, 360, 360, 412, 412, 412, 412, 412, 412, 412, 412, 412, 412, 412, 412, 412, 412, 412, 412, 412,
    412, 412, 412, 412, 412, 412, 412, 412, 412, 412, 412, 412, 412, 412,
];

const NON_ZERO_BUCKETS: usize = 37;
const ZERO_DENSITY_CONTEXT_COUNT: usize = 458;
/// Block contexts we use: one for Y, one shared by X and B.
pub const NUM_BLOCK_CONTEXTS: usize = 2;
pub const NUM_AC_CONTEXTS: usize = NUM_BLOCK_CONTEXTS * (NON_ZERO_BUCKETS + ZERO_DENSITY_CONTEXT_COUNT);

struct Tables {
    /// The order the coefficients are coded in: position k holds the raster index (y * 8 + x).
    order: [u8; 64],
    /// The forward DCT's matrix: row k is the k-th basis function, scaled so the DC is the mean.
    dct: [[f32; 8]; 8],
}

/// 1 / the decoder's weight of each coefficient, from the band parameters (as the decoder reads them: the first value
/// of a channel is the weight of the DC corner, the rest are steps from one band to the next).
pub fn dct8_weights(params: &[[f32; 6]; 3]) -> [[f32; 64]; 3] {
    let mut weight = [[0f32; 64]; 3];
    let mult = |v: f32| if v > 0.0 { 1.0 + v } else { 1.0 / (1.0 - v) };
    for c in 0..3 {
        let mut bands = [0f32; 17];
        bands[0] = params[c][0];
        for i in 1..6 {
            bands[i] = bands[i - 1] * mult(params[c][i]);
        }
        let scale = 5.0 / (std::f32::consts::SQRT_2 + 1e-6);
        let rcp = scale / 7.0;
        for y in 0..8 {
            for x in 0..8 {
                let (dx, dy) = (x as f32 * rcp, y as f32 * rcp);
                let d = (dx * dx + dy * dy).sqrt();
                let idx = d.floor();
                let frac = d - idx;
                let idx = idx as usize;
                let (a, b) = (bands[idx], bands[idx + 1]);
                weight[c][y * 8 + x] = 1.0 / ((b / a).powf(frac) * a);
            }
        }
    }
    weight
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        // The decoder's natural order for a square 8x8 block: diagonals, alternating direction.
        let mut order = [0u8; 64];
        let mut cur = 1;
        for i in 0..8usize {
            for j in 0..=i {
                let (mut x, mut y) = (j, i - j);
                if i % 2 != 0 {
                    std::mem::swap(&mut x, &mut y);
                }
                if x < 1 && y < 1 {
                    order[0] = 0;
                } else {
                    order[cur] = (y * 8 + x) as u8;
                    cur += 1;
                }
            }
        }
        for ir in 1..8usize {
            let i = 8 - ir - 1;
            for j in 0..=i {
                let (mut x, mut y) = (7 - (i - j), 7 - j);
                if i % 2 != 0 {
                    std::mem::swap(&mut x, &mut y);
                }
                order[cur] = (y * 8 + x) as u8;
                cur += 1;
            }
        }
        let mut dct = [[0f32; 8]; 8];
        for (k, row) in dct.iter_mut().enumerate() {
            let s = if k == 0 { 1.0 } else { std::f64::consts::SQRT_2 };
            for (n, v) in row.iter_mut().enumerate() {
                *v = (s / 8.0 * ((2 * n + 1) as f64 * k as f64 * std::f64::consts::PI / 16.0).cos()) as f32;
            }
        }
        Tables { order, dct }
    })
}

/// Forward 8x8 DCT of `src` (row `stride`) into `out` (raster order, row = vertical frequency).
#[inline(always)]
fn dct8x8(m: &[[f32; 8]; 8], src: &[f32], stride: usize, out: &mut [f32; 64]) {
    // The basis functions are even or odd around the middle, so a pass needs sums and differences of mirrored inputs
    // and half the multiplications: m[k][7 - n] = (-1)^k m[k][n].
    // columns: t[ky][x] = sum_y m[ky][y] * src[y][x]
    let mut sum = [[0f32; 8]; 4];
    let mut dif = [[0f32; 8]; 4];
    for y in 0..4 {
        let (a, b) = (&src[y * stride..y * stride + 8], &src[(7 - y) * stride..(7 - y) * stride + 8]);
        for x in 0..8 {
            sum[y][x] = a[x] + b[x];
            dif[y][x] = a[x] - b[x];
        }
    }
    let mut t = [[0f32; 8]; 8];
    for ky in 0..8 {
        let v = if ky % 2 == 0 { &sum } else { &dif };
        for x in 0..8 {
            t[ky][x] = m[ky][0] * v[0][x] + m[ky][1] * v[1][x] + m[ky][2] * v[2][x] + m[ky][3] * v[3][x];
        }
    }
    // rows
    for ky in 0..8 {
        let r = &t[ky];
        let s = [r[0] + r[7], r[1] + r[6], r[2] + r[5], r[3] + r[4]];
        let d = [r[0] - r[7], r[1] - r[6], r[2] - r[5], r[3] - r[4]];
        for kx in 0..8 {
            let v = if kx % 2 == 0 { &s } else { &d };
            // the decoder keeps the horizontal frequency as the row of its coefficient array
            out[kx * 8 + ky] = m[kx][0] * v[0] + m[kx][1] * v[1] + m[kx][2] * v[2] + m[kx][3] * v[3];
        }
    }
}


/// Everything that is decided before the coefficients are looked at.
#[derive(Clone, Debug)]
pub struct Quant {
    /// The frame's global scale and the quant a block gets when nothing says otherwise.
    pub global_scale: u32,
    /// The low-frequency image's extra divisor.
    pub quant_lf: u32,
    /// The low-frequency image's factors for X, Y and B as the decoder will have them.
    pub lf_quant: [f32; 3],
    /// 1 / weight of every coefficient, X, Y, B (see `dct8_weights`).
    pub weight: [[f32; 64]; 3],
    /// How much of Y the decoder adds to X and B: [X high freq, B high freq, X low freq, B low freq].
    pub cfl: [f32; 4],
    /// Rounding: values below `round_offset` of a step become zero, the rest round to nearest.
    pub round_offset: f32,
    pub x_qm_scale: u32,
    pub b_qm_scale: u32,
}

/// The quantized picture, block by block.
pub struct Blocks {
    pub bw: usize,
    pub bh: usize,
    /// Low-frequency image in the order the format codes it: Y, X, B.
    pub dc: [Vec<i32>; 3],
    /// AC coefficients, `[block][channel X, Y, B][raster index]`, the DC position holding 0.
    pub ac: Vec<[[i16; 64]; 3]>,
    /// The quant of every block (1 to 256).
    pub quant: Vec<u16>,
}

#[inline(always)]
fn dequant_value(q: i32, c: usize) -> f32 {
    let qf = q as f32;
    if q.abs() < 2 { qf * QUANT_BIAS[c] } else { qf - QUANT_BIAS_NUM / qf }
}

/// The DCT of every block, X, Y, B. `planes` have `bw * 8` columns.
pub fn analyze(planes: &[Vec<f32>; 3], bw: usize, bh: usize, threads: usize) -> Vec<[[f32; 64]; 3]> {
    let t = tables();
    let stride = bw * 8;
    let rows = crate::par::par_map(bh, threads, |by| {
        let mut row = vec![[[0f32; 64]; 3]; bw];
        for (bx, blk) in row.iter_mut().enumerate() {
            for c in 0..3 {
                dct8x8(&t.dct, &planes[c][by * 8 * stride + bx * 8..], stride, &mut blk[c]);
            }
        }
        row
    });
    rows.into_iter().flatten().collect()
}

/// Sums over a block's high frequencies of Y*Y, Y*X and Y*B (eight at a time, so the additions do not wait for each
/// other).
fn ac_sums(b: &[[f32; 64]; 3]) -> [f32; 3] {
    let mut acc = [[0f32; 8]; 3];
    for k in (8..64).step_by(8) {
        for l in 0..8 {
            let y = b[1][k + l];
            acc[0][l] += y * y;
            acc[1][l] += y * b[0][k + l];
            acc[2][l] += y * b[2][k + l];
        }
    }
    // the first eight, without the DC
    for l in 1..8 {
        let y = b[1][l];
        acc[0][l] += y * y;
        acc[1][l] += y * b[0][l];
        acc[2][l] += y * b[2][l];
    }
    [acc[0].iter().sum(), acc[1].iter().sum(), acc[2].iter().sum()]
}

/// The best factor of Y to take off X and B, as the decoder can store it: a least squares fit over all blocks of the
/// high frequencies and of the low ones, [X high, B high, X low, B low].
pub fn fit_cfl(co: &[[[f32; 64]; 3]]) -> [f32; 4] {
    let (mut yy, mut yx, mut yb) = (0f64, 0f64, 0f64);
    let (mut dyy, mut dyx, mut dyb) = (0f64, 0f64, 0f64);
    for b in co {
        let s = ac_sums(b);
        yy += s[0] as f64;
        yx += s[1] as f64;
        yb += s[2] as f64;
        let y = b[1][0] as f64;
        dyy += y * y;
        dyx += y * b[0][0] as f64;
        dyb += y * b[2][0] as f64;
    }
    let f = |num: f64, den: f64| if den > 1e-12 { (num / den).clamp(-3.9, 3.9) as f32 } else { 0.0 };
    [f(yx, yy), f(yb, yy), f(dyx, dyy), f(dyb, dyy)]
}

/// Per 64x64 pixel tile, how far (in 84ths) the factor of Y taken off X and B should be from `base`: the least squares
/// fit of the tile's high frequencies. Returns the tiles' (x, b) offsets, row by row.
pub fn fit_cfl_tiles(co: &[[[f32; 64]; 3]], bw: usize, bh: usize, base: [f32; 2]) -> Vec<[i32; 2]> {
    let (tw, th) = (bw.div_ceil(8), bh.div_ceil(8));
    let mut sums = vec![[0f64; 3]; tw * th];
    for by in 0..bh {
        for bx in 0..bw {
            let s = &mut sums[(by / 8) * tw + bx / 8];
            let p = ac_sums(&co[by * bw + bx]);
            for i in 0..3 {
                s[i] += p[i] as f64;
            }
        }
    }
    sums.iter()
        .map(|s| {
            if s[0] < 1e-9 {
                return [0, 0];
            }
            let f = |num: f64, base: f32| (((num / s[0]) as f32 - base) * 84.0).round().clamp(-128.0, 127.0) as i32;
            [f(s[1], base[0]), f(s[2], base[1])]
        })
        .collect()
}

/// Quantization of all blocks, `quant` the quant of each.
pub fn quantize(co: &[[[f32; 64]; 3]], bw: usize, bh: usize, quant: &[u16], tile_cfl: &[[i32; 2]], q: &Quant, threads: usize) -> Blocks {
    let tw = bw.div_ceil(8);
    let dm = [
        (1.0f32 / 1.25).powf(q.x_qm_scale as f32 - 2.0),
        1.0,
        (1.0f32 / 1.25).powf(q.b_qm_scale as f32 - 2.0),
    ];
    // 1 / quantization step of each coefficient for a block quant of 1
    let unit = q.global_scale as f32 / 65536.0;
    let mut inv_step1 = [[0f32; 64]; 3];
    let mut step1 = [[0f32; 64]; 3];
    for c in 0..3 {
        for k in 0..64 {
            step1[c][k] = q.weight[c][k] * dm[c] / unit;
            inv_step1[c][k] = 1.0 / step1[c][k];
        }
    }
    // low-frequency steps
    let inv_quant_lf = 65536.0 / (q.global_scale as f32 * q.quant_lf as f32);
    let lf_fac = [q.lf_quant[0] * inv_quant_lf, q.lf_quant[1] * inv_quant_lf, q.lf_quant[2] * inv_quant_lf];

    let round = |v: f32| -> i32 {
        let a = v.abs();
        let r = (a + (1.0 - q.round_offset)) as i32; // a is not negative: truncating is flooring
        if v < 0.0 { -r } else { r }
    };
    // where a quantized luma value lands again (the decoder's bias applied), for the small ones
    let y_lut: Vec<f32> = (0..256).map(|a| dequant_value(a, 1)).collect();
    let rows = crate::par::par_map(bh, threads, |by| {
      let mut dcs = vec![[0i32; 3]; bw];
      let mut acs = vec![[[0i16; 64]; 3]; bw];
      let (mut cur_rq, mut scaled_inv, mut scaled_step) = (0f32, [[0f32; 64]; 3], [[0f32; 64]; 3]);
      for bx in 0..bw {
        let bi = by * bw + bx;
        let co = &co[bi];
        let rq = quant[bi] as f32;
        if rq != cur_rq {
            cur_rq = rq;
            for c in 0..3 {
                for k in 0..64 {
                    scaled_inv[c][k] = inv_step1[c][k] * rq;
                    scaled_step[c][k] = step1[c][k] / rq;
                }
            }
        }
        // low frequencies: Y first, X and B are coded relative to it (X not at all by default, B by 1.0)
        let qy = (co[1][0] / lf_fac[1]).round() as i32;
        let y_rec = qy as f32 * lf_fac[1];
        let qx = ((co[0][0] - y_rec * q.cfl[2]) / lf_fac[0]).round() as i32;
        let qb = ((co[2][0] - y_rec * q.cfl[3]) / lf_fac[2]).round() as i32;
        dcs[bx] = [qy, qx, qb];
        // high frequencies
        let mut y_rec_ac = [0f32; 64];
        for k in 1..64 {
            let qq = round(co[1][k] * scaled_inv[1][k]);
            acs[bx][1][k] = qq.clamp(-32000, 32000) as i16;
            let a = qq.unsigned_abs() as usize;
            let dq = if a < 256 { y_lut[a] } else { dequant_value(a as i32, 1) };
            y_rec_ac[k] = if qq < 0 { -dq } else { dq } * scaled_step[1][k];
        }
        let tile = tile_cfl[(by / 8) * tw + bx / 8];
        let (cx, cb) = (q.cfl[0] + tile[0] as f32 / 84.0, q.cfl[1] + tile[1] as f32 / 84.0);
        for k in 1..64 {
            let rx = co[0][k] - y_rec_ac[k] * cx;
            let qq = round(rx * scaled_inv[0][k]);
            acs[bx][0][k] = qq.clamp(-32000, 32000) as i16;
            let rb = co[2][k] - y_rec_ac[k] * cb;
            let qq = round(rb * scaled_inv[2][k]);
            acs[bx][2][k] = qq.clamp(-32000, 32000) as i16;
        }
      }
      (dcs, acs)
    });
    let mut dc = [Vec::with_capacity(bw * bh), Vec::with_capacity(bw * bh), Vec::with_capacity(bw * bh)];
    let mut ac = Vec::with_capacity(bw * bh);
    for (d, a) in rows {
        for v in d {
            for c in 0..3 {
                dc[c].push(v[c]);
            }
        }
        ac.extend(a);
    }
    Blocks { bw, bh, dc, ac, quant: quant.to_vec() }
}


/// The three channels of the low-frequency image, coded in the order Y, X, B.
/// Only the blocks `x0..x1` by `y0..y1` (a low-frequency group).
pub fn dc_channels(b: &Blocks, x0: usize, y0: usize, x1: usize, y1: usize) -> Vec<Chan> {
    b.dc
        .iter()
        .map(|d| {
            let mut data = Vec::with_capacity((x1 - x0) * (y1 - y0));
            for y in y0..y1 {
                data.extend_from_slice(&d[y * b.bw + x0..y * b.bw + x1]);
            }
            Chan { w: x1 - x0, h: y1 - y0, data }
        })
        .collect()
}

fn nonzero_bucket(n: usize) -> usize {
    if n < 8 {
        n
    } else if n < 64 {
        4 + n / 2
    } else {
        36
    }
}

/// The tokens of one 256x256 group's coefficients, `gx`, `gy` its place in groups.
pub fn group_tokens(b: &Blocks, gx: usize, gy: usize, out: &mut Vec<Token>) {
    let t = tables();
    let x0 = gx * GROUP_BLOCKS;
    let y0 = gy * GROUP_BLOCKS;
    let x1 = (x0 + GROUP_BLOCKS).min(b.bw);
    let y1 = (y0 + GROUP_BLOCKS).min(b.bh);
    // number of nonzero coefficients of the block above and to the left, per channel
    let mut nz_row = [[0u8; GROUP_BLOCKS]; 3];
    for by in y0..y1 {
        for bx in x0..x1 {
            let blk = &b.ac[by * b.bw + bx];
            let (lx, ly) = (bx - x0, by - y0);
            for c in [1usize, 0, 2] {
                let predicted = if lx == 0 {
                    if ly == 0 { 32 } else { nz_row[c][0] as usize }
                } else if ly == 0 {
                    nz_row[c][lx - 1] as usize
                } else {
                    (nz_row[c][lx] as usize + nz_row[c][lx - 1] as usize).div_ceil(2)
                };
                let block_ctx = if c == 1 { 0 } else { 1 };
                let co = &blk[c];
                let mut nz = 0usize;
                for k in 1..64 {
                    if co[t.order[k] as usize] != 0 {
                        nz += 1;
                    }
                }
                out.push(Token { ctx: (nonzero_bucket(predicted) * NUM_BLOCK_CONTEXTS + block_ctx) as u32, val: nz as u32 });
                nz_row[c][lx] = nz as u8;
                if nz == 0 {
                    continue;
                }
                let hist_off = NUM_BLOCK_CONTEXTS * NON_ZERO_BUCKETS + ZERO_DENSITY_CONTEXT_COUNT * block_ctx;
                let mut prev = if nz > 64 / 16 { 0 } else { 1 };
                let mut left = nz;
                for k in 1..64 {
                    let v = co[t.order[k] as usize] as i32;
                    let ctx = hist_off + COEFF_NUM_NONZERO_CONTEXT[left] + COEFF_FREQ_CONTEXT[k] + prev;
                    out.push(Token { ctx: ctx as u32, val: pack_signed(v) });
                    if v == 0 {
                        prev = 0;
                    } else {
                        left -= 1;
                        if left == 0 {
                            break;
                        }
                        prev = 1;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_matches_the_decoders() {
        let t = tables();
        let head = [0u8, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7];
        assert_eq!(&t.order[..head.len()], &head);
        let tail = [58u8, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63];
        assert_eq!(&t.order[48..], &tail);
    }
}

//! A small JPEG XL encoder of our own, made for the thumbnail cache: pictures from a few pixels to about two thousand
//! on a side, 8-bit RGB or RGBA, written once and read many times.
//!
//! Lossy pictures are coded the way the format's VarDCT mode does it: the picture in the XYB colour space, 8x8 DCT
//! blocks, quantized, the coefficients coded with context-modelled ANS. The decoder is the reference for every
//! detail; this crate only writes what such a decoder reads back (the tests check it against jxl-rs and jxl-oxide).

mod ans;
mod bits;
mod modular;
mod vardct;
mod xyb;

use bits::{BitWriter, U32Form, ceil_log2, put_u32};
use modular::{Chan, T, Tree};

/// The biggest picture side the encoder takes (one low-frequency group, which is 2048 pixels).
pub const MAX_SIDE: u32 = 2048;

/// Settings for experiments; `encode` uses the defaults.
#[derive(Clone, Debug)]
pub struct Tuning {
    /// Butteraugli-like distance: 1.0 is "visually the same", bigger is smaller and worse.
    pub distance: f32,
    /// Quantization strength at distance 1 (the product of global scale and block quant over 65536).
    pub strength: f32,
    /// The low-frequency image's step relative to the finest high-frequency one.
    pub dc_mult: f32,
    /// Below this fraction of a step a coefficient becomes zero (0.5 is plain rounding).
    pub round_threshold: f32,
    /// Smoothing the decoder applies (0 to 3 passes of its edge-preserving filter).
    pub epf_iters: u32,
    pub gaborish: bool,
    pub epf_sharpness: u8,
}

impl Tuning {
    /// The mapping from the 0..=100 quality scale (90 is about distance 1) used by libjxl.
    pub fn from_quality(quality: f32) -> Tuning {
        let q = quality.clamp(0.0, 100.0);
        let distance = if q >= 100.0 {
            0.01
        } else if q >= 30.0 {
            0.1 + (100.0 - q) * 0.09
        } else {
            6.4 + 2.5f32.powf((30.0 - q) / 5.0) * 0.1 - 0.1
        };
        Tuning { distance, strength: 1.0, dc_mult: 0.55, round_threshold: 0.5, epf_iters: 2, gaborish: true, epf_sharpness: 4 }
    }
}

/// Encodes 8-bit RGBA pixels (4 bytes each, row after row; the alpha byte is used only when `has_alpha`) as a bare JPEG
/// XL codestream. `quality` is 0..=100 like libjxl's, about 90 being "visually lossless".
///
/// Panics when the picture is empty, bigger than `MAX_SIDE` or the buffer is too short.
pub fn encode(width: u32, height: u32, rgba: &[u8], has_alpha: bool, quality: f32) -> Vec<u8> {
    encode_tuned(width, height, rgba, has_alpha, &Tuning::from_quality(quality))
}

pub fn encode_tuned(width: u32, height: u32, rgba: &[u8], has_alpha: bool, tuning: &Tuning) -> Vec<u8> {
    assert!(width >= 1 && height >= 1 && width <= MAX_SIDE && height <= MAX_SIDE, "size {width}x{height} is not supported");
    let (w, h) = (width as usize, height as usize);
    assert!(rgba.len() >= w * h * 4, "pixel buffer too short");
    let (bw, bh) = (w.div_ceil(8), h.div_ceil(8));
    let planes = xyb::to_xyb(rgba, w, h, bw * 8, bh * 8);

    // Quantization: a block quant of 8 for every block, the global scale makes up the strength.
    let strength = tuning.strength / tuning.distance.max(0.01);
    let raw_quant = 8u32;
    let global_scale = ((strength * 65536.0 / raw_quant as f32).round() as u32).clamp(1, 8193 + 65535);
    let quant_lf = ((raw_quant as f32 * 1.09 / tuning.dc_mult).round() as u32).clamp(1, 65536);
    let q = vardct::Quant {
        global_scale,
        raw_quant,
        quant_lf,
        round_offset: tuning.round_threshold,
        x_qm_scale: 3,
        b_qm_scale: 2,
    };
    let blocks = vardct::quantize(&planes, bw, bh, &q);

    // The streams of modular data share one tree.
    let tree = Tree::new(T::Split(
        1,
        2,
        // the block metadata (stream 3): channels ytox, ytob, (type, quant), epf
        Box::new(T::Split(
            0,
            2,
            Box::new(T::Leaf(modular::PRED_GRADIENT)),
            Box::new(T::Split(
                0,
                1,
                Box::new(T::Split(2, 0, Box::new(T::Leaf(modular::PRED_GRADIENT)), Box::new(T::Leaf(modular::PRED_GRADIENT)))),
                Box::new(T::Leaf(modular::PRED_GRADIENT)),
            )),
        )),
        Box::new(T::Split(
            1,
            0,
            // the low-frequency image (stream 1): channels Y, X, B
            Box::new(T::Split(
                0,
                1,
                Box::new(T::Leaf(modular::PRED_GRADIENT)),
                Box::new(T::Split(0, 0, Box::new(T::Leaf(modular::PRED_GRADIENT)), Box::new(T::Leaf(modular::PRED_GRADIENT)))),
            )),
            // the global stream (stream 0): alpha
            Box::new(T::Leaf(modular::PRED_GRADIENT)),
        )),
    ));
    let mut dc_tokens = Vec::new();
    modular::encode_channels(&vardct::dc_channels(&blocks), 1, &tree, &mut dc_tokens);
    let mut meta_tokens = Vec::new();
    let nblocks = bw * bh;
    let tiles = (bw.div_ceil(8), bh.div_ceil(8));
    let meta = [
        Chan { w: tiles.0, h: tiles.1, data: vec![0; tiles.0 * tiles.1] },
        Chan { w: tiles.0, h: tiles.1, data: vec![0; tiles.0 * tiles.1] },
        Chan { w: nblocks, h: 2, data: (0..nblocks * 2).map(|i| if i < nblocks { 0 } else { raw_quant as i32 - 1 }).collect() },
        Chan { w: bw, h: bh, data: vec![tuning.epf_sharpness as i32; nblocks] },
    ];
    modular::encode_channels(&meta, 3, &tree, &mut meta_tokens);
    let leaf_codes = ans::build_codes(tree.num_leaves, &[&dc_tokens, &meta_tokens]);

    // The coefficients of each group.
    let (gw, gh) = (bw.div_ceil(vardct::GROUP_BLOCKS), bh.div_ceil(vardct::GROUP_BLOCKS));
    let mut group_tokens: Vec<Vec<ans::Token>> = Vec::new();
    for gy in 0..gh {
        for gx in 0..gw {
            let mut t = Vec::new();
            vardct::group_tokens(&blocks, gx, gy, &mut t);
            group_tokens.push(t);
        }
    }
    let ac_codes = ans::build_codes(vardct::NUM_AC_CONTEXTS, &group_tokens.iter().map(|t| t.as_slice()).collect::<Vec<_>>());

    // --- the sections
    let mut lf_global = BitWriter::new();
    lf_global.put(1, 1); // default LF quantization factors
    put_global_scale(&mut lf_global, global_scale);
    put_quant_lf(&mut lf_global, quant_lf);
    // the block context map: Y has its own contexts, X and B share theirs
    lf_global.put(0, 1);
    lf_global.put(0, 12); // no thresholds on the LF values
    lf_global.put(0, 4); // none on the quantization
    let ctx_map: Vec<u8> = (0..3 * 13).map(|i| if i < 13 { 0 } else { 1 }).collect();
    ans::write_context_map(&mut lf_global, &ctx_map, 2);
    lf_global.put(1, 1); // default colour correlation
    lf_global.put(1, 1); // a global tree
    tree.write(&mut lf_global);
    leaf_codes.write_header(&mut lf_global);

    let mut lf_group = BitWriter::new();
    lf_group.put(0, 2); // extra precision
    modular::write_stream(&mut lf_group, &leaf_codes, &dc_tokens);
    lf_group.put((nblocks - 1) as u64, ceil_log2(nblocks));
    modular::write_stream(&mut lf_group, &leaf_codes, &meta_tokens);

    let mut hf_global = BitWriter::new();
    hf_global.put(1, 1); // default dequantization matrices
    hf_global.put(0, ceil_log2(gw * gh)); // one set of histograms
    hf_global.put(2, 2); // the coefficient order is the natural one
    ac_codes.write_header(&mut hf_global);

    let hf_groups: Vec<BitWriter> = group_tokens
        .iter()
        .map(|t| {
            let mut b = BitWriter::new();
            ac_codes.write_stream(&mut b, t);
            b
        })
        .collect();

    // --- the file
    let mut out = BitWriter::new();
    out.put(0xff, 8);
    out.put(0x0a, 8);
    out.put(0, 1); // not "small"
    put_u32(&mut out, height - 1, [U32Form::Bits(9), U32Form::Bits(13), U32Form::Bits(18), U32Form::Bits(30)]);
    out.put(0, 3); // the width is given
    put_u32(&mut out, width - 1, [U32Form::Bits(9), U32Form::Bits(13), U32Form::Bits(18), U32Form::Bits(30)]);
    if has_alpha {
        // not all default: 8-bit, one extra channel (alpha, all default), XYB, sRGB
        out.put(0, 1);
        out.put(0, 1); // no extra fields
        out.put(0, 1); // integer samples
        out.put(0, 2); // 8 bits
        out.put(1, 1); // 16 bits are enough for modular
        out.put(1, 2); // one extra channel
        out.put(1, 1); // alpha with the defaults
        out.put(1, 1); // XYB
        out.put(1, 1); // sRGB
        out.put(0, 2); // no extensions
    } else {
        out.put(1, 1);
    }
    out.put(1, 1); // default transform data
    out.align();

    // frame header
    out.put(0, 1); // not all default
    out.put(0, 2); // regular frame
    out.put(0, 1); // VarDCT
    out.put(0, 2); // no flags
    out.put(0, 2); // no upsampling
    if has_alpha {
        out.put(0, 2);
    }
    out.put(q.x_qm_scale as u64, 3);
    out.put(q.b_qm_scale as u64, 3);
    out.put(0, 2); // one pass
    out.put(0, 1); // no crop
    out.put(0, 2); // blending: replace
    if has_alpha {
        out.put(0, 2);
    }
    out.put(1, 1); // last frame
    out.put(0, 2); // no name
    // restoration filter
    out.put(0, 1);
    out.put(tuning.gaborish as u64, 1);
    if tuning.gaborish {
        out.put(0, 1);
    }
    out.put(tuning.epf_iters as u64, 2);
    if tuning.epf_iters > 0 {
        out.put(0, 1); // sharpness table
        out.put(0, 1); // weights
        out.put(0, 1); // sigma
    }
    out.put(0, 2); // no extensions
    out.put(0, 2); // frame header extensions

    // table of contents
    let single = gw * gh == 1;
    out.put(0, 1); // not permuted
    out.align();
    let mut sections: Vec<Vec<u8>> = Vec::new();
    if single {
        let mut all = lf_global;
        all.append(&lf_group);
        all.append(&hf_global);
        all.append(&hf_groups[0]);
        sections.push(all.finish());
    } else {
        sections.push(lf_global.finish());
        sections.push(lf_group.finish());
        sections.push(hf_global.finish());
        for g in hf_groups {
            sections.push(g.finish());
        }
    }
    for s in &sections {
        put_u32(
            &mut out,
            s.len() as u32,
            [U32Form::Bits(10), U32Form::BitsOffset(14, 1024), U32Form::BitsOffset(22, 17408), U32Form::BitsOffset(30, 4211712)],
        );
    }
    out.align();
    let mut bytes = out.finish();
    for s in sections {
        bytes.extend_from_slice(&s);
    }
    bytes
}

fn put_global_scale(bw: &mut BitWriter, v: u32) {
    match v {
        1..=2048 => {
            bw.put(0, 2);
            bw.put((v - 1) as u64, 11);
        }
        2049..=4096 => {
            bw.put(1, 2);
            bw.put((v - 2049) as u64, 11);
        }
        4097..=8192 => {
            bw.put(2, 2);
            bw.put((v - 4097) as u64, 12);
        }
        _ => {
            bw.put(3, 2);
            bw.put((v - 8193) as u64, 16);
        }
    }
}

fn put_quant_lf(bw: &mut BitWriter, v: u32) {
    match v {
        16 => bw.put(0, 2),
        1..=32 => {
            bw.put(1, 2);
            bw.put((v - 1) as u64, 5);
        }
        33..=256 => {
            bw.put(2, 2);
            bw.put((v - 1) as u64, 8);
        }
        _ => {
            bw.put(3, 2);
            bw.put((v - 1) as u64, 16);
        }
    }
}

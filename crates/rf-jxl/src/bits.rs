//! Writing bits the way JPEG XL wants them: least significant bit first.

#[derive(Default, Clone)]
pub struct BitWriter {
    buf: Vec<u8>,
    acc: u64,
    nbits: u32,
}

impl BitWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts the low `n` bits of `v` (n up to 32).
    #[inline]
    pub fn put(&mut self, v: u64, n: u32) {
        debug_assert!(n <= 32 && (n == 0 || v >> n == 0), "value {v} does not fit {n} bits");
        self.acc |= v << self.nbits;
        self.nbits += n;
        if self.nbits >= 32 {
            self.buf.extend_from_slice(&(self.acc as u32).to_le_bytes());
            self.acc >>= 32;
            self.nbits -= 32;
        }
    }

    pub fn put_bool(&mut self, b: bool) {
        self.put(b as u64, 1);
    }

    /// Number of bits written so far.
    pub fn bit_len(&self) -> usize {
        self.buf.len() * 8 + self.nbits as usize
    }

    /// Pads with zero bits up to the next byte.
    pub fn align(&mut self) {
        let pad = (8 - self.nbits % 8) % 8;
        self.put(0, pad);
    }

    /// The bytes written; the last byte is padded with zeros.
    pub fn finish(mut self) -> Vec<u8> {
        self.align();
        while self.nbits > 0 {
            self.buf.push(self.acc as u8);
            self.acc >>= 8;
            self.nbits = self.nbits.saturating_sub(8);
        }
        self.buf
    }

    /// Another writer's bits, appended bit by bit (neither needs to be aligned).
    pub fn append(&mut self, other: &BitWriter) {
        for &b in &other.buf {
            self.put(b as u64, 8);
        }
        let mut acc = other.acc;
        let mut n = other.nbits;
        while n > 0 {
            let k = n.min(16);
            self.put(acc & ((1 << k) - 1), k);
            acc >>= k;
            n -= k;
        }
    }
}

/// One of the four forms of the headers' "u32" integers; 2 bits say which one is used.
pub enum U32Form {
    Val(u32),
    Bits(u32),
    BitsOffset(u32, u32),
}

/// Writes `v` with the first of the four forms that can hold it.
pub fn put_u32(bw: &mut BitWriter, v: u32, forms: [U32Form; 4]) {
    for (sel, f) in forms.iter().enumerate() {
        match *f {
            U32Form::Val(x) if x == v => {
                bw.put(sel as u64, 2);
                return;
            }
            U32Form::Bits(n) if n >= 32 || v >> n == 0 => {
                bw.put(sel as u64, 2);
                bw.put(v as u64, n);
                return;
            }
            U32Form::BitsOffset(n, off) if v >= off && (n >= 32 || (v - off) >> n == 0) => {
                bw.put(sel as u64, 2);
                bw.put((v - off) as u64, n);
                return;
            }
            _ => {}
        }
    }
    panic!("u32 {v} fits none of the forms");
}

pub fn ceil_log2(v: usize) -> u32 {
    if v <= 1 { 0 } else { usize::BITS - (v - 1).leading_zeros() }
}

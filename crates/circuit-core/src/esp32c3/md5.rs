// SPDX-License-Identifier: GPL-2.0-or-later
//! MD5 (RFC 1321), shaped like the ROM's `struct MD5Context` so the ROM's
//! `MD5Init`/`MD5Update`/`MD5Final` can keep their state in program memory,
//! and so the board can seal a partition table the way `gen_esp32part.py`
//! does.

/// MD5's initial chaining values (RFC 1321 §3.3).
pub(super) const MD5_IV: [u32; 4] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476];

/// `struct MD5Context` from `esp_rom_md5.h` — `buf[4]`, `bits[2]`, `in[64]`,
/// 88 bytes — which is Colin Plumb's public domain MD5: `bits` counts
/// message bits (low word first), and `in` holds the partial block.
pub(super) struct Md5 {
    pub state: [u32; 4],
    pub bits: [u32; 2],
    pub block: [u8; 64],
}

impl Default for Md5 {
    fn default() -> Self {
        Md5 {
            state: [0; 4],
            bits: [0; 2],
            block: [0; 64],
        }
    }
}

impl Md5 {
    pub fn new() -> Self {
        Md5 {
            state: MD5_IV,
            ..Md5::default()
        }
    }

    fn buffered(&self) -> usize {
        (self.bits[0] >> 3) as usize & 0x3F
    }

    pub fn update(&mut self, data: &[u8]) {
        let mut have = self.buffered();
        let (lo, carry) = self.bits[0].overflowing_add((data.len() as u32) << 3);
        self.bits[0] = lo;
        self.bits[1] = self.bits[1]
            .wrapping_add(carry as u32)
            .wrapping_add((data.len() as u32) >> 29);
        for &b in data {
            self.block[have] = b;
            have += 1;
            if have == 64 {
                transform(&mut self.state, &self.block);
                have = 0;
            }
        }
    }

    /// The digest. The padding is appended through `update`'s own buffer.
    pub fn finish(&mut self) -> [u8; 16] {
        let bits = self.bits;
        let have = self.buffered();
        let pad = if have < 56 { 56 - have } else { 120 - have };
        let mut tail = vec![0u8; pad];
        tail[0] = 0x80;
        self.update(&tail);
        self.update(&bits[0].to_le_bytes());
        self.update(&bits[1].to_le_bytes());
        let mut d = [0u8; 16];
        for (i, w) in self.state.iter().enumerate() {
            d[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
        }
        d
    }
}

/// The MD5 of `data`.
pub fn digest(data: &[u8]) -> [u8; 16] {
    let mut m = Md5::new();
    m.update(data);
    m.finish()
}

/// One MD5 compression (RFC 1321 §3.4).
fn transform(state: &mut [u32; 4], block: &[u8]) {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let mut x = [0u32; 16];
    for (i, w) in x.iter_mut().enumerate() {
        *w = u32::from_le_bytes([
            block[4 * i],
            block[4 * i + 1],
            block[4 * i + 2],
            block[4 * i + 3],
        ]);
    }
    let [mut a, mut b, mut c, mut d] = *state;
    for i in 0..64 {
        let (f, g) = match i {
            0..=15 => ((b & c) | (!b & d), i),
            16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
            32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
            _ => (c ^ (b | !d), (7 * i) % 16),
        };
        let rotated = a
            .wrapping_add(f)
            .wrapping_add(T[i])
            .wrapping_add(x[g])
            .rotate_left(S[i]);
        a = d;
        d = c;
        c = b;
        b = b.wrapping_add(rotated);
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
}

/// RFC 1321's table T, `floor(2^32 * |sin(i + 1)|)`, as printed there rather
/// than computed: `f64::sin` is not guaranteed correctly rounded.
const T: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_shot_digests_match_rfc_1321() {
        let hex = |d: [u8; 16]| d.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(hex(digest(b"a")), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(
            hex(digest(b"abcdefghijklmnopqrstuvwxyz")),
            "c3fcd3d76192e4007dfb496cca67e13b"
        );
    }
}

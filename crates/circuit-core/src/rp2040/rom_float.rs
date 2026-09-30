// SPDX-License-Identifier: GPL-2.0-or-later
//! The bootrom's single- and double-precision libraries: the 32 entries of
//! the SF and SD tables (RP2040 datasheet §2.8.3.2; entry offsets from
//! pico-sdk `pico/bootrom/sf_table.h`, which both tables share).
//!
//! Calling convention (AAPCS, as the SDK's `float_aeabi_rp2040.S` and
//! `double_aeabi_rp2040.S` wrappers use it): a float in r0 (second in r1),
//! a double in r0:r1 (second in r2:r3), a fixed-point position `n` in the
//! next free register, results in r0 (r0:r1 for doubles and 64-bit
//! integers; `sincos` also returns the cosine in r1 or r2:r3).
//!
//! Semantics, from the datasheet and the SDK's documentation of the same
//! functions (`pico/float.h`, `pico/double.h`):
//!
//! * Arithmetic and square root are IEEE 754 round-to-nearest-even, with
//!   subnormal inputs taken as zero and subnormal results flushed to zero,
//!   as the ROM does. NaN results are the default quiet NaN.
//! * Conversions to integers and fixed point round towards −∞ and clamp to
//!   the result's range (the SDK builds C's round-towards-zero on top); the
//!   unsigned ones clamp negatives to zero. Conversions to floating point
//!   round to nearest.
//! * The transcendental functions come from [`super::fpmath`] (fdlibm's
//!   algorithms, deterministic on every platform) and can differ from the
//!   chip in the last bit (`docs/DEVIATIONS.md`).
//! * `fcmp` returns −1, 0 or 1; `fcmp_fast_flags` returns the comparison in
//!   N, Z, C and V as `CMP` would leave them.
//!
//! Each call is charged roughly the cycles the datasheet gives for the ROM
//! routine, not measured ones.

use super::fpmath;
use super::{Halt, Rp2040};

const QNAN32: u32 = 0x7FC0_0000;
const QNAN64: u64 = 0x7FF8_0000_0000_0000;

/// A float as the ROM takes it: subnormals are zero.
fn in32(bits: u32) -> f32 {
    let x = f32::from_bits(bits);
    if x.is_subnormal() {
        f32::from_bits(bits & 0x8000_0000)
    } else {
        x
    }
}

/// A float as the ROM returns it: subnormals flushed, NaNs made canonical.
fn out32(x: f32) -> u32 {
    if x.is_nan() {
        QNAN32
    } else if x.is_subnormal() {
        x.to_bits() & 0x8000_0000
    } else {
        x.to_bits()
    }
}

fn in64(bits: u64) -> f64 {
    let x = f64::from_bits(bits);
    if x.is_subnormal() {
        f64::from_bits(bits & 1 << 63)
    } else {
        x
    }
}

fn out64(x: f64) -> u64 {
    if x.is_nan() {
        QNAN64
    } else if x.is_subnormal() {
        x.to_bits() & 1 << 63
    } else {
        x.to_bits()
    }
}

/// A double result narrowed to float, then as the ROM returns it.
fn out32_from64(x: f64) -> u32 {
    out32(x as f32)
}

/// −1, 0 or 1; unordered compares as greater.
fn cmp(a: f64, b: f64) -> i32 {
    if a < b {
        -1
    } else if a == b {
        0
    } else {
        1
    }
}

/// N, Z, C, V as `CMP` leaves them for the ordering (xPSR bits 31..28).
fn cmp_flags(order: i32) -> u32 {
    match order {
        -1 => 1 << 31,
        0 => 1 << 30 | 1 << 29,
        _ => 1 << 29,
    }
}

/// floor(x × 2^n) clamped to i32 (NaN gives 0).
fn to_fix32(x: f64, n: i32) -> u32 {
    fpmath::scalbn(x, n).floor() as i32 as u32
}

fn to_ufix32(x: f64, n: i32) -> u32 {
    fpmath::scalbn(x, n).floor() as u32
}

fn to_fix64(x: f64, n: i32) -> u64 {
    fpmath::scalbn(x, n).floor() as i64 as u64
}

fn to_ufix64(x: f64, n: i32) -> u64 {
    fpmath::scalbn(x, n).floor() as u64
}

impl Rp2040 {
    fn reg(&self, n: usize) -> u32 {
        self.core.r[n]
    }

    fn reg64(&self, n: usize) -> u64 {
        u64::from(self.core.r[n]) | u64::from(self.core.r[n + 1]) << 32
    }

    fn set64(&mut self, n: usize, v: u64) {
        self.core.r[n] = v as u32;
        self.core.r[n + 1] = (v >> 32) as u32;
    }

    /// Entry `n` of the single-precision table.
    pub(super) fn float_call(&mut self, n: u8) -> Result<u64, Halt> {
        let a = in32(self.reg(0));
        let b = in32(self.reg(1));
        let (af, bf) = (f64::from(a), f64::from(b));
        let k = self.reg(1) as i32;
        let r0 = |me: &mut Rp2040, v: u32| me.core.r[0] = v;
        Ok(match n {
            0 => {
                r0(self, out32(a + b));
                71
            }
            1 => {
                r0(self, out32(a - b));
                71
            }
            2 => {
                r0(self, out32(a * b));
                69
            }
            3 => {
                r0(self, out32(a / b));
                101
            }
            4 | 21 => {
                r0(self, cmp(af, bf) as u32);
                40
            }
            5 => {
                self.core.set_apsr(cmp_flags(cmp(af, bf)));
                40
            }
            6 => {
                r0(self, out32(a.sqrt()));
                107
            }
            7 => {
                r0(self, to_fix32(af, 0));
                40
            }
            8 => {
                r0(self, to_fix32(af, k));
                45
            }
            9 => {
                r0(self, to_ufix32(af, 0));
                40
            }
            10 => {
                r0(self, to_ufix32(af, k));
                45
            }
            11 => {
                r0(self, out32(self.reg(0) as i32 as f32));
                40
            }
            12 => {
                let v = fpmath::scalbn(f64::from(self.reg(0) as i32), -k);
                r0(self, out32_from64(v));
                45
            }
            13 => {
                r0(self, out32(self.reg(0) as f32));
                40
            }
            14 => {
                let v = fpmath::scalbn(f64::from(self.reg(0)), -k);
                r0(self, out32_from64(v));
                45
            }
            15 => {
                r0(self, out32_from64(fpmath::cos(af)));
                600
            }
            16 => {
                r0(self, out32_from64(fpmath::sin(af)));
                600
            }
            17 => {
                r0(self, out32_from64(fpmath::tan(af)));
                700
            }
            18 => {
                self.core.r[1] = out32_from64(fpmath::cos(af));
                r0(self, out32_from64(fpmath::sin(af)));
                800
            }
            19 => {
                r0(self, out32_from64(fpmath::exp(af)));
                600
            }
            20 => {
                r0(self, out32_from64(fpmath::ln(af)));
                600
            }
            22 => {
                r0(self, out32_from64(fpmath::atan2(af, bf)));
                800
            }
            23..=26 => {
                // (u)int64/(u)fix64 to float: one rounding to float, then an
                // exact scaling by 2^-n.
                let m = self.reg64(0);
                let shift = if n == 24 || n == 26 {
                    self.reg(2) as i32
                } else {
                    0
                };
                let f = if n == 23 || n == 24 {
                    m as i64 as f32
                } else {
                    m as f32
                };
                r0(self, out32_from64(fpmath::scalbn(f64::from(f), -shift)));
                60
            }
            27 => {
                self.set64(0, to_fix64(af, 0));
                60
            }
            28 => {
                self.set64(0, to_fix64(af, k));
                60
            }
            29 => {
                self.set64(0, to_ufix64(af, 0));
                60
            }
            30 => {
                self.set64(0, to_ufix64(af, k));
                60
            }
            31 => {
                self.set64(0, out64(af));
                30
            }
            _ => return Err(Halt::UnimplementedRom(super::RomFn::Float(n).addr())),
        })
    }

    /// Entry `n` of the double-precision table.
    pub(super) fn double_call(&mut self, n: u8) -> Result<u64, Halt> {
        let a = in64(self.reg64(0));
        let b = in64(self.reg64(2));
        let k = self.reg(2) as i32;
        Ok(match n {
            0 => {
                self.set64(0, out64(a + b));
                110
            }
            1 => {
                self.set64(0, out64(a - b));
                110
            }
            2 => {
                self.set64(0, out64(a * b));
                160
            }
            3 => {
                self.set64(0, out64(a / b));
                280
            }
            4 | 21 => {
                self.core.r[0] = cmp(a, b) as u32;
                60
            }
            5 => {
                self.core.set_apsr(cmp_flags(cmp(a, b)));
                60
            }
            6 => {
                self.set64(0, out64(a.sqrt()));
                360
            }
            7 => {
                self.core.r[0] = to_fix32(a, 0);
                60
            }
            8 => {
                self.core.r[0] = to_fix32(a, k);
                70
            }
            9 => {
                self.core.r[0] = to_ufix32(a, 0);
                60
            }
            10 => {
                self.core.r[0] = to_ufix32(a, k);
                70
            }
            11 => {
                let v = f64::from(self.reg(0) as i32);
                self.set64(0, out64(v));
                50
            }
            12 => {
                let v = fpmath::scalbn(f64::from(self.reg(0) as i32), -(self.reg(1) as i32));
                self.set64(0, out64(v));
                60
            }
            13 => {
                let v = f64::from(self.reg(0));
                self.set64(0, out64(v));
                50
            }
            14 => {
                let v = fpmath::scalbn(f64::from(self.reg(0)), -(self.reg(1) as i32));
                self.set64(0, out64(v));
                60
            }
            15 => {
                self.set64(0, out64(fpmath::cos(a)));
                2_000
            }
            16 => {
                self.set64(0, out64(fpmath::sin(a)));
                2_000
            }
            17 => {
                self.set64(0, out64(fpmath::tan(a)));
                2_500
            }
            18 => {
                self.set64(2, out64(fpmath::cos(a)));
                self.set64(0, out64(fpmath::sin(a)));
                3_000
            }
            19 => {
                self.set64(0, out64(fpmath::exp(a)));
                2_000
            }
            20 => {
                self.set64(0, out64(fpmath::ln(a)));
                2_000
            }
            22 => {
                self.set64(0, out64(fpmath::atan2(a, b)));
                2_500
            }
            23..=26 => {
                let m = self.reg64(0);
                let shift = if n == 24 || n == 26 { k } else { 0 };
                let d = if n == 23 || n == 24 {
                    m as i64 as f64
                } else {
                    m as f64
                };
                self.set64(0, out64(fpmath::scalbn(d, -shift)));
                80
            }
            27 => {
                self.set64(0, to_fix64(a, 0));
                80
            }
            28 => {
                self.set64(0, to_fix64(a, k));
                80
            }
            29 => {
                self.set64(0, to_ufix64(a, 0));
                80
            }
            30 => {
                self.set64(0, to_ufix64(a, k));
                80
            }
            31 => {
                self.core.r[0] = out32(a as f32);
                50
            }
            _ => return Err(Halt::UnimplementedRom(super::RomFn::Double(n).addr())),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::RomFn;
    use super::*;

    /// Call float entry `n` with registers preset and return r0..r3.
    fn call(f: RomFn, regs: &[u32]) -> [u32; 4] {
        let mut chip = Rp2040::new();
        chip.core.r[..regs.len()].copy_from_slice(regs);
        chip.core.r[14] = 0x2000_0001;
        chip.rom_call(f).unwrap();
        assert_eq!(chip.core.pc(), 0x2000_0000, "returns to lr");
        [
            chip.core.r[0],
            chip.core.r[1],
            chip.core.r[2],
            chip.core.r[3],
        ]
    }

    fn f(x: f32) -> u32 {
        x.to_bits()
    }

    fn d(x: f64) -> [u32; 2] {
        [x.to_bits() as u32, (x.to_bits() >> 32) as u32]
    }

    fn back(r: [u32; 4]) -> f64 {
        f64::from_bits(u64::from(r[0]) | u64::from(r[1]) << 32)
    }

    #[test]
    fn float_arithmetic_is_ieee_with_subnormals_flushed() {
        assert_eq!(call(RomFn::Float(0), &[f(1.5), f(2.25)])[0], f(3.75));
        assert_eq!(call(RomFn::Float(1), &[f(1.0), f(3.0)])[0], f(-2.0));
        assert_eq!(call(RomFn::Float(2), &[f(1.5), f(-4.0)])[0], f(-6.0));
        // 1/3 rounds to nearest: 0x3EAAAAAB.
        assert_eq!(call(RomFn::Float(3), &[f(1.0), f(3.0)])[0], 0x3EAA_AAAB);
        assert_eq!(
            call(RomFn::Float(6), &[f(2.0)])[0],
            f(std::f32::consts::SQRT_2)
        );
        // A subnormal input is zero; a subnormal product is flushed.
        assert_eq!(call(RomFn::Float(0), &[1, f(1.0)])[0], f(1.0));
        assert_eq!(call(RomFn::Float(2), &[f(1e-30), f(1e-10)])[0], 0);
        assert_eq!(call(RomFn::Float(3), &[f(0.0), f(0.0)])[0], QNAN32);
    }

    #[test]
    fn float_conversions_round_down_and_clamp() {
        // float2int rounds towards -infinity.
        assert_eq!(call(RomFn::Float(7), &[f(-2.5)])[0], -3i32 as u32);
        assert_eq!(call(RomFn::Float(7), &[f(2.5)])[0], 2);
        assert_eq!(call(RomFn::Float(7), &[f(3e9)])[0], i32::MAX as u32);
        // float2fix(0.5, 16) == 0x8000 (the datasheet's example).
        assert_eq!(call(RomFn::Float(8), &[f(0.5), 16])[0], 0x8000);
        // float2uint clamps negatives to zero.
        assert_eq!(call(RomFn::Float(9), &[f(-1.0)])[0], 0);
        assert_eq!(call(RomFn::Float(9), &[f(4e9)])[0], 4_000_000_000);
        assert_eq!(call(RomFn::Float(11), &[-7i32 as u32])[0], f(-7.0));
        // 2^24 + 1 rounds to even.
        assert_eq!(call(RomFn::Float(13), &[16_777_217])[0], f(16_777_216.0));
        // fix2float(3, 1) = 1.5.
        assert_eq!(call(RomFn::Float(12), &[3, 1])[0], f(1.5));
        // int642float(-2^40).
        let m = -(1i64 << 40) as u64;
        assert_eq!(
            call(RomFn::Float(23), &[m as u32, (m >> 32) as u32])[0],
            f(-1_099_511_627_776.0)
        );
        // float2int64(-0.5) = -1; float2double(0.1f).
        let r = call(RomFn::Float(27), &[f(-0.5)]);
        assert_eq!((r[0], r[1]), (u32::MAX, u32::MAX));
        assert_eq!(back(call(RomFn::Float(31), &[f(0.1)])), f64::from(0.1f32));
    }

    #[test]
    fn float_compare_returns_an_ordering_or_flags() {
        assert_eq!(call(RomFn::Float(4), &[f(1.0), f(2.0)])[0], u32::MAX);
        assert_eq!(call(RomFn::Float(4), &[f(2.0), f(2.0)])[0], 0);
        assert_eq!(call(RomFn::Float(4), &[f(3.0), f(2.0)])[0], 1);
        let mut chip = Rp2040::new();
        chip.core.r[0] = f(1.0);
        chip.core.r[1] = f(1.0);
        chip.rom_call(RomFn::Float(5)).unwrap();
        assert_eq!(
            chip.core.apsr(),
            1 << 30 | 1 << 29,
            "Z and C, as CMP of equals"
        );
    }

    #[test]
    fn float_transcendentals_are_close() {
        let sin1 = f32::from_bits(call(RomFn::Float(16), &[f(1.0)])[0]);
        assert!((sin1 - 0.841_470_96).abs() < 1e-7);
        let r = call(RomFn::Float(18), &[f(0.5)]);
        assert!((f32::from_bits(r[0]) - 0.5f32.sin()).abs() < 1e-7);
        assert!((f32::from_bits(r[1]) - 0.5f32.cos()).abs() < 1e-7);
        let e = f32::from_bits(call(RomFn::Float(19), &[f(1.0)])[0]);
        assert_eq!(e, std::f32::consts::E);
        let l = f32::from_bits(call(RomFn::Float(20), &[f(10.0)])[0]);
        assert_eq!(l, std::f32::consts::LN_10);
        let a = f32::from_bits(call(RomFn::Float(22), &[f(1.0), f(-1.0)])[0]);
        assert_eq!(a, 3.0 * std::f32::consts::FRAC_PI_4);
    }

    #[test]
    fn double_entries_use_register_pairs() {
        let [a0, a1] = d(1.25);
        let [b0, b1] = d(0.5);
        assert_eq!(back(call(RomFn::Double(0), &[a0, a1, b0, b1])), 1.75);
        assert_eq!(back(call(RomFn::Double(3), &[a0, a1, b0, b1])), 2.5);
        assert_eq!(
            back(call(RomFn::Double(6), &d(2.0))),
            std::f64::consts::SQRT_2
        );
        // double2fix(-1.25, 2) = floor(-5.0) = -5, n in r2.
        let [m0, m1] = d(-1.25);
        assert_eq!(call(RomFn::Double(8), &[m0, m1, 2])[0], -5i32 as u32);
        // fix2double(5, 2) = 1.25, m in r0 and n in r1.
        assert_eq!(back(call(RomFn::Double(12), &[5, 2])), 1.25);
        // double2float rounds to nearest.
        let [x0, x1] = d(0.1);
        assert_eq!(call(RomFn::Double(31), &[x0, x1])[0], f(0.1));
        // sincos: sine in r0:r1, cosine in r2:r3.
        let r = call(RomFn::Double(18), &d(1.0));
        assert!((back(r) - 1f64.sin()).abs() < 1e-15);
        assert!(
            (f64::from_bits(u64::from(r[2]) | u64::from(r[3]) << 32) - 1f64.cos()).abs() < 1e-15
        );
        // double2uint64 of 2^40 + 0.5.
        let [y0, y1] = d(1_099_511_627_776.5);
        let r = call(RomFn::Double(29), &[y0, y1]);
        assert_eq!(u64::from(r[0]) | u64::from(r[1]) << 32, 1 << 40);
    }
}

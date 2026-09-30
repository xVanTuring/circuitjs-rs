// SPDX-License-Identifier: GPL-2.0-or-later
//! Deterministic sine, cosine, tangent, exponential, natural logarithm and
//! two-argument arctangent in double precision, for the ROM's float and
//! double libraries.
//!
//! The standard library's `sin`, `exp` and friends call the platform's libm,
//! whose last bits differ between native builds and WebAssembly; a
//! simulation must replay the same way everywhere. These use only IEEE 754
//! additions, multiplications, divisions (correctly rounded on every Rust
//! target) and bit manipulation. The algorithms and polynomial coefficients
//! are those of Sun's fdlibm 5.3 (`k_sin.c`, `k_cos.c`, `e_rem_pio2.c`'s
//! medium-range path, `e_exp.c`, `e_log.c`, `s_atan.c`, `e_atan2.c`),
//! freely redistributable under its notice ("Permission to use, copy,
//! modify, and distribute this software is freely granted, provided that
//! this notice is preserved" — Copyright (C) 1993 by Sun Microsystems, Inc.).
//! Results are within about one unit in the last place; the RP2040's own ROM
//! uses different algorithms (CORDIC), so the last bit can differ from the
//! chip (`docs/DEVIATIONS.md`). Arguments of the trigonometric functions
//! beyond about ±1.6e6 lose accuracy (only the medium-range reduction is
//! implemented; the SDK reduces larger arguments itself before calling the
//! ROM).

fn f(hi: u32, lo: u32) -> f64 {
    f64::from_bits(u64::from(hi) << 32 | u64::from(lo))
}

fn high(x: f64) -> u32 {
    (x.to_bits() >> 32) as u32
}

/// x × 2^n, exactly when the result is normal.
pub fn scalbn(x: f64, n: i32) -> f64 {
    let mut x = x;
    let mut n = n;
    // Step in chunks so each factor is a normal power of two.
    while n > 1000 {
        x *= f(0x7E70_0000, 0); // 2^1000
        n -= 1000;
    }
    while n < -1000 {
        x *= f(0x0170_0000, 0); // 2^-1000
        n += 1000;
    }
    x * f64::from_bits(((1023 + n) as u64) << 52)
}

/// Round to the nearest integer, halves away from zero, for |x| < 2^52.
fn round_half_away(x: f64) -> f64 {
    if x >= 0.0 {
        (x + 0.5).floor()
    } else {
        -((-x + 0.5).floor())
    }
}

const PIO2_1: (u32, u32) = (0x3FF9_21FB, 0x5440_0000);
const PIO2_1T: (u32, u32) = (0x3DD0_B461, 0x1A62_6331);
const PIO2_2: (u32, u32) = (0x3DD0_B461, 0x1A60_0000);
const PIO2_2T: (u32, u32) = (0x3BA3_198A, 0x2E03_7073);
const PIO2_3: (u32, u32) = (0x3BA3_198A, 0x2E00_0000);
const PIO2_3T: (u32, u32) = (0x397B_839A, 0x2520_49C1);
const INVPIO2: (u32, u32) = (0x3FE4_5F30, 0x6DC9_C883);

fn c(p: (u32, u32)) -> f64 {
    f(p.0, p.1)
}

/// x = n·π/2 + (y0 + y1), |y0 + y1| ≤ π/4 (fdlibm `__ieee754_rem_pio2`,
/// medium range).
fn rem_pio2(x: f64) -> (i32, f64, f64) {
    let ix = high(x) & 0x7FFF_FFFF;
    if ix <= 0x3FE9_21FB {
        // |x| ≤ π/4: no reduction.
        return (0, x, 0.0);
    }
    let t = x.abs();
    let fnum = round_half_away(t * c(INVPIO2));
    let n = fnum as i32;
    let mut r = t - fnum * c(PIO2_1);
    let mut w = fnum * c(PIO2_1T);
    let j = ix >> 20;
    let mut y0 = r - w;
    let i = j as i32 - ((high(y0) >> 20) & 0x7FF) as i32;
    if i > 16 {
        let t2 = r;
        w = fnum * c(PIO2_2);
        r = t2 - w;
        w = fnum * c(PIO2_2T) - ((t2 - r) - w);
        y0 = r - w;
        let i = j as i32 - ((high(y0) >> 20) & 0x7FF) as i32;
        if i > 49 {
            let t3 = r;
            w = fnum * c(PIO2_3);
            r = t3 - w;
            w = fnum * c(PIO2_3T) - ((t3 - r) - w);
            y0 = r - w;
        }
    }
    let y1 = (r - y0) - w;
    if x < 0.0 {
        (-n, -y0, -y1)
    } else {
        (n, y0, y1)
    }
}

/// sin on [-π/4, π/4] of x + y (fdlibm `__kernel_sin`).
fn kernel_sin(x: f64, y: f64) -> f64 {
    const S1: (u32, u32) = (0xBFC5_5555, 0x5555_5549);
    const S2: (u32, u32) = (0x3F81_1111, 0x1110_F8A6);
    const S3: (u32, u32) = (0xBF2A_01A0, 0x19C1_61D5);
    const S4: (u32, u32) = (0x3EC7_1DE3, 0x57B1_FE7D);
    const S5: (u32, u32) = (0xBE5A_E5E6, 0x8A2B_9CEB);
    const S6: (u32, u32) = (0x3DE5_D93A, 0x5ACF_D57C);
    let z = x * x;
    let v = z * x;
    let r = c(S2) + z * (c(S3) + z * (c(S4) + z * (c(S5) + z * c(S6))));
    x - ((z * (0.5 * y - v * r) - y) - v * c(S1))
}

/// cos on [-π/4, π/4] of x + y (fdlibm `__kernel_cos`).
fn kernel_cos(x: f64, y: f64) -> f64 {
    const C1: (u32, u32) = (0x3FA5_5555, 0x5555_554C);
    const C2: (u32, u32) = (0xBF56_C16C, 0x16C1_5177);
    const C3: (u32, u32) = (0x3EFA_01A0, 0x19CB_1590);
    const C4: (u32, u32) = (0xBE92_7E4F, 0x809C_52AD);
    const C5: (u32, u32) = (0x3E21_EE9E, 0xBDB4_B1C4);
    const C6: (u32, u32) = (0xBDA8_FAE9, 0xBE88_38D4);
    let ix = high(x) & 0x7FFF_FFFF;
    if ix < 0x3E40_0000 {
        return 1.0;
    }
    let z = x * x;
    let r = z * (c(C1) + z * (c(C2) + z * (c(C3) + z * (c(C4) + z * (c(C5) + z * c(C6))))));
    if ix < 0x3FD3_3333 {
        return 1.0 - (0.5 * z - (z * r - x * y));
    }
    let qx = if ix > 0x3FE9_0000 {
        0.28125
    } else {
        f(ix - 0x0020_0000, 0)
    };
    let hz = 0.5 * z - qx;
    let a = 1.0 - qx;
    a - (hz - (z * r - x * y))
}

pub fn sin(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    let (n, y0, y1) = rem_pio2(x);
    match n & 3 {
        0 => kernel_sin(y0, y1),
        1 => kernel_cos(y0, y1),
        2 => -kernel_sin(y0, y1),
        _ => -kernel_cos(y0, y1),
    }
}

pub fn cos(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    let (n, y0, y1) = rem_pio2(x);
    match n & 3 {
        0 => kernel_cos(y0, y1),
        1 => -kernel_sin(y0, y1),
        2 => -kernel_cos(y0, y1),
        _ => kernel_sin(y0, y1),
    }
}

pub fn tan(x: f64) -> f64 {
    sin(x) / cos(x)
}

pub fn exp(x: f64) -> f64 {
    const LN2_HI: (u32, u32) = (0x3FE6_2E42, 0xFEE0_0000);
    const LN2_LO: (u32, u32) = (0x3DEA_39EF, 0x3579_3C76);
    const INVLN2: (u32, u32) = (0x3FF7_1547, 0x652B_82FE);
    const P1: (u32, u32) = (0x3FC5_5555, 0x5555_553E);
    const P2: (u32, u32) = (0xBF66_C16C, 0x16BE_BD93);
    const P3: (u32, u32) = (0x3F11_566A, 0xAF25_DE2C);
    const P4: (u32, u32) = (0xBEBB_BD41, 0xC5D2_6BF1);
    const P5: (u32, u32) = (0x3E66_3769, 0x72BE_A4D0);
    if x.is_nan() {
        return f64::NAN;
    }
    if x > 709.782_712_893_384 {
        return f64::INFINITY;
    }
    if x < -745.133_219_101_941_1 {
        return 0.0;
    }
    let ix = high(x) & 0x7FFF_FFFF;
    if ix < 0x3E30_0000 {
        // |x| < 2^-28: exp(x) = 1 + x.
        return 1.0 + x;
    }
    let (hi, lo, k) = if ix > 0x3FD6_2E42 {
        let k = round_half_away(x * c(INVLN2));
        (x - k * c(LN2_HI), k * c(LN2_LO), k as i32)
    } else {
        (x, 0.0, 0)
    };
    let r = hi - lo;
    let t = r * r;
    let cc = r - t * (c(P1) + t * (c(P2) + t * (c(P3) + t * (c(P4) + t * c(P5)))));
    if k == 0 {
        return 1.0 - ((r * cc) / (cc - 2.0) - r);
    }
    let y = 1.0 - ((lo - (r * cc) / (2.0 - cc)) - hi);
    scalbn(y, k)
}

pub fn ln(x: f64) -> f64 {
    const LN2_HI: (u32, u32) = (0x3FE6_2E42, 0xFEE0_0000);
    const LN2_LO: (u32, u32) = (0x3DEA_39EF, 0x3579_3C76);
    const LG: [(u32, u32); 7] = [
        (0x3FE5_5555, 0x5555_5593),
        (0x3FD9_9999, 0x9997_FA04),
        (0x3FD2_4924, 0x9422_9359),
        (0x3FCC_71C5, 0x1D8E_78AF),
        (0x3FC7_4664, 0x96CB_03DE),
        (0x3FC3_9A09, 0xD078_C69F),
        (0x3FC2_F112, 0xDF3E_5244),
    ];
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x.is_infinite() {
        return x;
    }
    let mut bits = x.to_bits();
    let mut k: i32 = 0;
    if bits >> 52 == 0 {
        // Subnormal: scale into the normal range.
        bits = (x * f(0x4350_0000, 0)).to_bits(); // 2^54
        k -= 54;
    }
    let mut hx = (bits >> 32) as u32;
    k += ((hx >> 20) as i32) - 1023;
    hx &= 0x000F_FFFF;
    // Normalise the mantissa into [sqrt(2)/2, sqrt(2)).
    let i = (hx + 0x9_5F64) & 0x10_0000;
    let m = f64::from_bits(u64::from(hx | (i ^ 0x3FF0_0000)) << 32 | (bits & 0xFFFF_FFFF));
    k += (i >> 20) as i32;
    let fr = m - 1.0;
    let s = fr / (2.0 + fr);
    let z = s * s;
    let w = z * z;
    let t1 = w * (c(LG[1]) + w * (c(LG[3]) + w * c(LG[5])));
    let t2 = z * (c(LG[0]) + w * (c(LG[2]) + w * (c(LG[4]) + w * c(LG[6]))));
    let r = t2 + t1;
    let hfsq = 0.5 * fr * fr;
    let dk = f64::from(k);
    dk * c(LN2_HI) - ((hfsq - (s * (hfsq + r) + dk * c(LN2_LO))) - fr)
}

const ATANHI: [(u32, u32); 4] = [
    (0x3FDD_AC67, 0x0561_BB4F),
    (0x3FE9_21FB, 0x5444_2D18),
    (0x3FEF_730B, 0xD281_F69B),
    (0x3FF9_21FB, 0x5444_2D18),
];
const ATANLO: [(u32, u32); 4] = [
    (0x3C7A_2B7F, 0x222F_65E2),
    (0x3C81_A626, 0x3314_5C07),
    (0x3C70_0788, 0x7AF0_CBBD),
    (0x3C91_A626, 0x3314_5C07),
];
const AT: [(u32, u32); 11] = [
    (0x3FD5_5555, 0x5555_550D),
    (0xBFC9_9999, 0x9998_EBC4),
    (0x3FC2_4924, 0x9200_83FF),
    (0xBFBC_71C6, 0xFE23_1671),
    (0x3FB7_45CD, 0xC54C_206E),
    (0xBFB3_B0F2, 0xAF74_9A6D),
    (0x3FB1_0D66, 0xA0D0_3D51),
    (0xBFAD_DE2D, 0x52DE_FD9A),
    (0x3FA9_7B4B, 0x2476_0DEB),
    (0xBFA2_B444, 0x2C6A_6C2F),
    (0x3F90_AD3A, 0xE322_DA11),
];

pub fn atan(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    let neg = x < 0.0;
    let ax = x.abs();
    if ax >= f(0x4410_0000, 0) {
        // |x| ≥ 2^66: ±π/2.
        let r = c(ATANHI[3]) + c(ATANLO[3]);
        return if neg { -r } else { r };
    }
    let (id, t) = if ax < 0.4375 {
        if ax < f(0x3E20_0000, 0) {
            return x;
        }
        (-1, ax)
    } else if ax < 1.1875 {
        if ax < 0.6875 {
            (0, (2.0 * ax - 1.0) / (2.0 + ax))
        } else {
            (1, (ax - 1.0) / (ax + 1.0))
        }
    } else if ax < 2.4375 {
        (2, (ax - 1.5) / (1.0 + 1.5 * ax))
    } else {
        (3, -1.0 / ax)
    };
    let z = t * t;
    let w = z * z;
    let s1 = z
        * (c(AT[0])
            + w * (c(AT[2]) + w * (c(AT[4]) + w * (c(AT[6]) + w * (c(AT[8]) + w * c(AT[10]))))));
    let s2 = w * (c(AT[1]) + w * (c(AT[3]) + w * (c(AT[5]) + w * (c(AT[7]) + w * c(AT[9])))));
    let r = if id < 0 {
        t - t * (s1 + s2)
    } else {
        let i = id as usize;
        c(ATANHI[i]) - ((t * (s1 + s2) - c(ATANLO[i])) - t)
    };
    if neg {
        -r
    } else {
        r
    }
}

pub fn atan2(y: f64, x: f64) -> f64 {
    const PI: (u32, u32) = (0x4009_21FB, 0x5444_2D18);
    const PI_LO: (u32, u32) = (0x3CA1_A626, 0x3314_5C07);
    const PI_O_2: (u32, u32) = (0x3FF9_21FB, 0x5444_2D18);
    const PI_O_4: (u32, u32) = (0x3FE9_21FB, 0x5444_2D18);
    let pi = c(PI);
    if x.is_nan() || y.is_nan() {
        return f64::NAN;
    }
    if x == 1.0 {
        return atan(y);
    }
    let m = (y.is_sign_negative() as u8) | (x.is_sign_negative() as u8) << 1;
    if y == 0.0 {
        return match m {
            0 | 1 => y,
            2 => pi,
            _ => -pi,
        };
    }
    if x == 0.0 {
        return if y < 0.0 { -c(PI_O_2) } else { c(PI_O_2) };
    }
    if x.is_infinite() {
        return if y.is_infinite() {
            match m {
                0 => c(PI_O_4),
                1 => -c(PI_O_4),
                2 => 3.0 * c(PI_O_4),
                _ => -3.0 * c(PI_O_4),
            }
        } else {
            match m {
                0 => 0.0,
                1 => -0.0,
                2 => pi,
                _ => -pi,
            }
        };
    }
    if y.is_infinite() {
        return if y < 0.0 { -c(PI_O_2) } else { c(PI_O_2) };
    }
    let k = ((high(y) >> 20) & 0x7FF) as i32 - ((high(x) >> 20) & 0x7FF) as i32;
    let z = if k > 60 {
        c(PI_O_2) + 0.5 * c(PI_LO)
    } else if x < 0.0 && k < -60 {
        0.0
    } else {
        atan((y / x).abs())
    };
    match m {
        0 => z,
        1 => -z,
        2 => pi - (z - c(PI_LO)),
        _ => (z - c(PI_LO)) - pi,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Distance in units in the last place between two finite doubles.
    fn ulps(a: f64, b: f64) -> u64 {
        let key = |v: f64| {
            let b = v.to_bits() as i64;
            if b < 0 {
                i64::MIN - b
            } else {
                b
            }
        };
        key(a).abs_diff(key(b))
    }

    /// The platform's libm is a fine reference in a test (the simulation
    /// itself must not use it): agree within two ulps across a sweep.
    fn sweep(name: &str, ours: fn(f64) -> f64, reference: fn(f64) -> f64, from: f64, to: f64) {
        let n = 20_000;
        for i in 0..=n {
            let x = from + (to - from) * i as f64 / n as f64;
            let (a, b) = (ours(x), reference(x));
            assert!(
                ulps(a, b) <= 2 || (a - b).abs() < 1e-300,
                "{name}({x}) = {a}, libm {b}"
            );
        }
    }

    #[test]
    fn trigonometry_matches_libm() {
        sweep("sin", sin, f64::sin, -1000.0, 1000.0);
        sweep("cos", cos, f64::cos, -1000.0, 1000.0);
        sweep("sin", sin, f64::sin, -1.0, 1.0);
        assert_eq!(sin(0.0), 0.0);
        assert_eq!(cos(0.0), 1.0);
        assert!(sin(f64::INFINITY).is_nan());
        let t = tan(1.0);
        assert!((t - 1.0f64.tan()).abs() < 4e-16);
    }

    #[test]
    fn exp_and_ln_match_libm() {
        sweep("exp", exp, f64::exp, -700.0, 700.0);
        sweep("exp", exp, f64::exp, -1.0, 1.0);
        sweep("ln", ln, f64::ln, 1e-300, 1e300);
        sweep("ln", ln, f64::ln, 0.001, 10.0);
        assert_eq!(exp(0.0), 1.0);
        assert_eq!(ln(1.0), 0.0);
        assert_eq!(ln(0.0), f64::NEG_INFINITY);
        assert!(ln(-1.0).is_nan());
        assert_eq!(exp(1000.0), f64::INFINITY);
        assert_eq!(
            ln(f64::from_bits(1)),
            f64::from_bits(1).ln(),
            "subnormal input"
        );
    }

    #[test]
    fn atan2_matches_libm_in_every_quadrant() {
        for i in -50..=50 {
            for j in -50..=50 {
                let (y, x) = (i as f64 * 0.37, j as f64 * 0.41);
                let (a, b) = (atan2(y, x), y.atan2(x));
                assert!(ulps(a, b) <= 2, "atan2({y}, {x}) = {a}, libm {b}");
            }
        }
        sweep("atan", atan, f64::atan, -100.0, 100.0);
        assert_eq!(atan2(0.0, -1.0), std::f64::consts::PI);
    }

    #[test]
    fn scalbn_is_exact() {
        assert_eq!(scalbn(1.5, 3), 12.0);
        assert_eq!(scalbn(1.0, -1074), f64::from_bits(1));
        assert_eq!(scalbn(1.0, 1023), f64::from_bits(0x7FE0_0000_0000_0000));
    }
}

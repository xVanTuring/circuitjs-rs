// SPDX-License-Identifier: GPL-2.0-or-later
//! Assembly helpers shared by the module tests: instruction builders and the
//! opcode constants the builders are combined with.
//!
//! The encodings are spelled out from the operand layouts in DOC0856 rather
//! than taken from an assembler, so a wrong layout shows up as a wrong
//! decode instead of being reproduced by the tool that produced the fixture.

use super::*;

/// Assemble instruction words into flash from word 0, with the core reset.
pub(super) fn prog(words: &[u16]) -> Avr {
    let mut avr = Avr::new();
    avr.reset_cpu();
    for (i, w) in words.iter().enumerate() {
        avr.flash[i] = *w;
    }
    avr
}

/// `LDI Rd, K` — Rd in 16..=31.
pub(super) fn ldi(rd: u16, k: u16) -> u16 {
    0xE000 | ((k & 0xF0) << 4) | (((rd - 16) & 0xF) << 4) | (k & 0x0F)
}
/// `SUBI Rd, K`.
pub(super) fn subi(rd: u16, k: u16) -> u16 {
    0x5000 | ((k & 0xF0) << 4) | (((rd - 16) & 0xF) << 4) | (k & 0x0F)
}
/// Two-register forms with the `rd dddd rrrr` split.
pub(super) fn rr(op: u16, d: u16, r: u16) -> u16 {
    op | ((d & 0x1F) << 4) | (r & 0xF) | ((r & 0x10) << 5)
}
/// Single-register forms in the `1001 010d dddd ....` block.
pub(super) fn rd(op: u16, d: u16) -> u16 {
    op | ((d & 0x1F) << 4)
}
/// `BRBS s, +1` / `-1` (bit set branches); `BRBC` is the `f400` twin.
pub(super) fn brbs(flag: u16, k: i16) -> u16 {
    let k = k as u16 & 0x7F; // 7-bit signed word offset
    0xF000 | ((k & 0x3F) << 3) | ((k >> 5 & 1) << 9) | (flag & 7)
}
pub(super) const Z_FLAG: u16 = 1;

pub(super) const ADD: u16 = 0x0C00;
pub(super) const ADC: u16 = 0x1C00;
pub(super) const CP: u16 = 0x1400;
pub(super) const CPC: u16 = 0x0400;
pub(super) const CPSE: u16 = 0x1000;
pub(super) const MOV: u16 = 0x2C00;
pub(super) const EOR: u16 = 0x2400;
pub(super) const OR: u16 = 0x2800;
pub(super) const INC: u16 = 0x9403;
pub(super) const DEC: u16 = 0x940A;
pub(super) const LSR: u16 = 0x9406;
pub(super) const ROR: u16 = 0x9407;
/// `ROL Rd` is an assembler alias for `ADC Rd, Rd` (`0001 11dd dddd dddd`).
pub(super) fn rol(d: u16) -> u16 {
    rr(ADC, d, d)
}
pub(super) const COM: u16 = 0x9400;
pub(super) const NEG: u16 = 0x9401;
pub(super) const SWAP: u16 = 0x9402;
pub(super) const ASR: u16 = 0x9405;
pub(super) const SEI: u16 = 0x9478;
pub(super) const RET: u16 = 0x9508;
pub(super) const RETI: u16 = 0x9518;
pub(super) const LDS: u16 = 0x9000;
pub(super) const STS: u16 = 0x9200;
pub(super) const PUSH: u16 = 0x920F;
pub(super) const POP: u16 = 0x900F;

/// NOPs to burn cycles with.
pub(super) fn nops() -> Avr {
    prog(&[0x0000; 8])
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! The instruction decoder: the opcode word is tested against one mask after
//! another, in datasheet order, plus the ALU and flag helpers the arms share.
//!
//! Encodings, operand layouts and flag behaviour are from the AVR Instruction
//! Set Manual (DOC0856); the per-instruction cycle counts `step` returns are
//! from the ATmega328P datasheet. Encodings the chip does not implement, and
//! the reserved ranges, execute as `nop` — which is also what makes erased
//! flash (`0xFFFF`) harmless.
//!
//! Flags are set in helpers (`alu_add`, `alu_sub`, `flags_logic`,
//! `flags_shift`) rather than inline in each arm, so the register and
//! immediate forms of one operation cannot drift apart.

use super::*;

impl Avr {
    pub(super) fn reg16(&self, lo: usize) -> u16 {
        u16::from_le_bytes([self.reg(lo), self.reg(lo + 1)])
    }

    pub(super) fn set_reg16(&mut self, lo: usize, v: u16) {
        let b = v.to_le_bytes();
        self.set_reg(lo, b[0]);
        self.set_reg(lo + 1, b[1]);
    }

    pub(super) fn push16(&mut self, v: u16) {
        let sp = self.sp();
        let b = v.to_le_bytes();
        self.write_data(sp, b[0]);
        self.write_data(sp.wrapping_sub(1), b[1]);
        self.set_sp(sp.wrapping_sub(2));
    }

    /// Recompute `S = N xor V` from the flags currently in SREG.
    fn fix_s(&mut self) {
        let s = self.data[SREG];
        let bit = if (s & (F_N | F_V)).count_ones() == 1 {
            F_S
        } else {
            0
        };
        self.data[SREG] = (s & !F_S) | bit;
    }

    /// ADD/ADC: store `a + b + carry_in` in `Rd` and set all flags.
    fn alu_add(&mut self, dst: usize, a: u8, b: u8, c_in: u8) {
        let sum = a as u16 + b as u16 + c_in as u16;
        let res = sum as u8;
        self.set_reg(dst, res);
        let h = (((a & b) | (b & !res) | (!res & a)) >> 3) & 1;
        let v = ((a ^ !b) & (a ^ res)) >> 7;
        self.data[SREG] = (self.data[SREG] & (F_T | F_I))
            | if res == 0 { F_Z } else { 0 }
            | if res & 0x80 != 0 { F_N } else { 0 }
            | (v << 3)
            | (h << 5)
            | if sum > 0xFF { F_C } else { 0 };
        self.fix_s();
    }

    /// SUB/SBC/SUBI/SBCI (store, `dst = Some`), CP/CPI/CPSE-style compare and
    /// CPC (`dst = None`); `z_chain` selects the "Z only ever clears" rule of
    /// the three that carry a borrow in — SBC, SBCI and CPC — so a multi-byte
    /// subtraction or compare ends with Z set only if every byte was zero.
    fn alu_sub(&mut self, dst: Option<usize>, a: u8, b: u8, c_in: u8, z_chain: bool) {
        let sub = b as u16 + c_in as u16;
        let res = (a as u16).wrapping_sub(sub) as u8;
        if let Some(d) = dst {
            self.set_reg(d, res);
        }
        let h = (((!a & b) | (b & res) | (res & !a)) >> 3) & 1;
        let v = ((a ^ b) & (a ^ res)) >> 7;
        let prev = self.data[SREG];
        let z = if z_chain {
            res == 0 && prev & F_Z != 0
        } else {
            res == 0
        };
        let c = sub > a as u16;
        self.data[SREG] = (prev & (F_T | F_I))
            | if z { F_Z } else { 0 }
            | if res & 0x80 != 0 { F_N } else { 0 }
            | (v << 3)
            | (h << 5)
            | if c { F_C } else { 0 };
        self.fix_s();
    }

    /// Z/N/V/S for AND/OR/EOR/COM and their immediate forms (DOC0856:
    /// "- - - ⇔ 0 ⇔ ⇔ -"): V is cleared, so S = N, and H and C are left as
    /// they were. COM, which sets C, does that itself.
    ///
    /// Leaving C alone is not a detail: avr-gcc takes a byte's top bit by
    /// rotating it into C, clearing the register with EOR and adding C back.
    fn flags_logic(&mut self, res: u8) {
        self.data[SREG] = (self.data[SREG] & (F_T | F_I | F_H | F_C))
            | if res == 0 { F_Z } else { 0 }
            | if res & 0x80 != 0 { F_N | F_S } else { 0 };
    }

    /// Shared flag write for the shifts and rotates: C/Z/N/V/S from the
    /// result and the outgoing bit. H is left alone (DOC0856 for LSR, ROR
    /// and ASR: "- - - ⇔ ⇔ ⇔ ⇔ ⇔").
    fn flags_shift(&mut self, res: u8, c_out: u8) {
        let n = res >> 7;
        let v = (c_out ^ n) & 1;
        self.data[SREG] = (self.data[SREG] & (F_T | F_I | F_H))
            | if res == 0 { F_Z } else { 0 }
            | if res & 0x80 != 0 { F_N } else { 0 }
            | (v << 3)
            | if c_out != 0 { F_C } else { 0 };
        self.fix_s();
    }

    /// True for the four multi-word instructions a skip must step over in two
    /// words instead of one.
    fn is_two_word(op: u16) -> bool {
        matches!(op & 0xfe0f, 0x9000 | 0x9200) // LDS, STS
            || matches!(op & 0xfe0e, 0x940c | 0x940e) // JMP, CALL
    }

    /// The 6-bit displacement of the LDD/STD family: bits `[2:0]`, `[11:10]`
    /// and `[13:12]`.
    fn ld_disp(op: u16) -> usize {
        ((op & 7) | ((op >> 7) & 0x38) | ((op >> 8) & 0x20)) as usize
    }

    /// Skip the next instruction: one base cycle plus one per word of the
    /// skipped instruction (two words for `LDS`/`STS`/`CALL`/`JMP`).
    fn skip(&self, pc: &mut usize) -> u32 {
        let next = self.fetch_word(*pc);
        let extra = usize::from(Self::is_two_word(next));
        *pc += 1 + extra;
        2 + extra as u32
    }

    /// Execute one instruction; returns the cycles it consumed.
    ///
    /// `pc` convention: the opcode is fetched, then the *local* `pc` starts
    /// one word past it; multi-word operands are consumed from there, jumps
    /// write an absolute or relative value, and the local is stored back at
    /// the end. This keeps every arm's arithmetic in one place.
    pub(super) fn step(&mut self) -> u32 {
        let op = self.fetch_word(self.pc as usize);
        let mut pc = (self.pc as usize + 1) & (FLASH_WORDS - 1);
        // The two register fields every arithmetic form splits into:
        // `d` = bits `[8:4]` (Rd, or Rr for the ST/OUT directions),
        // `r` = bits `[3:0]` | bit 9.
        let d = ((op >> 4) & 0x1F) as usize;
        let r = ((op & 0xF) | ((op >> 5) & 0x10)) as usize;
        // The immediate half of the LDI family: K = bits [7:4],[3:0] around
        // the register field.
        let k8 = ((op >> 4) & 0xF0 | (op & 0x0F)) as u8;
        let dd = ((op >> 4) & 0x0F) as usize + 16;
        // A 6-bit I/O register address embedded in IN/OUT.
        let io = (((op >> 5) & 0x30) | (op & 0x0F)) as usize + IO_BASE;
        // A 5-bit I/O address plus bit number in the SB*/CB*/BIT* group.
        let io5 = ((op >> 3) & 0x1F) as usize + IO_BASE;
        let bit = (op & 7) as u8;
        // A 12-bit signed word offset (RJMP/RCALL/BR*.
        let k12 = ((op as i16) << 4 >> 4) as i32;
        let k7 = ((op >> 3) & 0x3F) as i32 - if op & 0x200 != 0 { 64 } else { 0 };
        // Displacement vs. auto-increment split of the 10q0 qq.. family:
        // oo = 1 post-increment, 2 pre-decrement.
        let mode = op & 3;

        let cycles = if (op & 0xfc00) == 0x1c00 {
            /* ADC  0001 11rd dddd rrrr */
            let (a, b) = (self.reg(d), self.reg(r));
            self.alu_add(d, a, b, u8::from(self.flag(F_C)));
            1
        } else if (op & 0xfc00) == 0x0c00 {
            /* ADD  0000 11rd dddd rrrr */
            let (a, b) = (self.reg(d), self.reg(r));
            self.alu_add(d, a, b, 0);
            1
        } else if (op & 0xff00) == 0x9600 {
            /* ADIW  1001 0110 KKdd KKKK */
            let lo = 2 * ((op >> 4) & 0x3) as usize + 24;
            let a = self.reg16(lo);
            let k = (op >> 2) & 0x30 | (op & 0x0F);
            let res = a.wrapping_add(k);
            self.set_reg16(lo, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & (F_T | F_I | F_H))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x8000 != 0 { F_N } else { 0 }
                | if !a & res & 0x8000 != 0 { F_V } else { 0 }
                | if !res & a & 0x8000 != 0 { F_C } else { 0 };
            self.fix_s();
            2
        } else if (op & 0xfc00) == 0x2000 {
            /* AND  0010 00rd dddd rrrr */
            let res = self.reg(d) & self.reg(r);
            self.set_reg(d, res);
            self.flags_logic(res);
            1
        } else if (op & 0xf000) == 0x7000 {
            /* ANDI 0111 KKKK dddd KKKK */
            let res = self.reg(dd) & k8;
            self.set_reg(dd, res);
            self.flags_logic(res);
            1
        } else if (op & 0xfe0f) == 0x9405 {
            /* ASR  1001 010d dddd 0101 */
            let a = self.reg(d);
            let res = (a >> 1) | (a & 0x80);
            self.set_reg(d, res);
            self.flags_shift(res, a & 1);
            1
        } else if (op & 0xff8f) == 0x9488 {
            /* BCLR 1001 0100 1sss 1000 */
            self.data[SREG] &= !(1u8 << ((op >> 4) & 7));
            1
        } else if (op & 0xfe08) == 0xf800 {
            /* BLD  1111 100d dddd 0bbb */
            let t = (self.data[SREG] >> 6) & 1;
            let v = (self.reg(d) & !(1u8 << bit)) | (t << bit);
            self.set_reg(d, v);
            1
        } else if (op & 0xfc00) == 0xf400 {
            /* BRBC 1111 01kk kkkk ksss */
            let set = self.flag(1 << (op & 7));
            if set {
                1
            } else {
                pc = (pc as i32 + k7) as usize & (FLASH_WORDS - 1);
                2
            }
        } else if (op & 0xfc00) == 0xf000 {
            /* BRBS 1111 00kk kkkk ksss */
            let set = self.flag(1 << (op & 7));
            if set {
                pc = (pc as i32 + k7) as usize & (FLASH_WORDS - 1);
                2
            } else {
                1
            }
        } else if (op & 0xff8f) == 0x9408 {
            /* BSET 1001 0100 0sss 1000 */
            self.data[SREG] |= 1u8 << ((op >> 4) & 7);
            1
        } else if (op & 0xfe08) == 0xfa00 {
            /* BST  1111 101d dddd 0bbb */
            let t = (self.reg(d) >> bit) & 1;
            self.data[SREG] = (self.data[SREG] & !F_T) | (t << 6);
            1
        } else if (op & 0xfe0e) == 0x940e {
            /* CALL k, 2 words: 1001 010k kkkk 111k */
            let word1 = self.fetch_word(pc);
            let k = (word1 as u32) | ((op as u32 & 1) << 16) | ((op as u32 & 0x1F0) << 13);
            self.push16((pc + 1) as u16);
            pc = k as usize & (FLASH_WORDS - 1);
            4
        } else if (op & 0xff00) == 0x9800 {
            /* CBI  1001 1000 AAAA Abbb */
            let v = self.load(io5) & !(1u8 << bit);
            self.write_data(io5, v);
            1
        } else if (op & 0xfe0f) == 0x9400 {
            /* COM  1001 010d dddd 0000 */
            let res = !self.reg(d);
            self.set_reg(d, res);
            self.flags_logic(res);
            self.data[SREG] |= F_C;
            1
        } else if (op & 0xfc00) == 0x1400 {
            /* CP   0001 01rd dddd rrrr */
            let (a, b) = (self.reg(d), self.reg(r));
            self.alu_sub(None, a, b, 0, false);
            1
        } else if (op & 0xfc00) == 0x0400 {
            /* CPC  0000 01rd dddd rrrr */
            let (a, b) = (self.reg(d), self.reg(r));
            let c = u8::from(self.flag(F_C));
            self.alu_sub(None, a, b, c, true);
            1
        } else if (op & 0xf000) == 0x3000 {
            /* CPI  0011 KKKK dddd KKKK */
            let (a, b) = (self.reg(dd), k8);
            self.alu_sub(None, a, b, 0, false);
            1
        } else if (op & 0xfc00) == 0x1000 {
            /* CPSE 0001 00rd dddd rrrr */
            if self.reg(d) == self.reg(r) {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if (op & 0xfe0f) == 0x940a {
            /* DEC  1001 010d dddd 1010 */
            let a = self.reg(d);
            let res = a.wrapping_sub(1);
            self.set_reg(d, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & (F_C | F_T | F_I | F_H))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x80 != 0 { F_N } else { 0 }
                | if a == 0x80 { F_V } else { 0 };
            self.fix_s();
            1
        } else if op == 0x9519 {
            /* EICALL 1001 0101 0001 1001 (reserved on the 328P, decoded anyway) */
            self.push16(pc as u16);
            let eind = self.load(0x5C) as u32;
            pc = ((eind << 16) | self.reg16(30) as u32) as usize & (FLASH_WORDS - 1);
            4
        } else if op == 0x9419 {
            /* EIJMP */
            let eind = self.load(0x5C) as u32;
            pc = ((eind << 16) | self.reg16(30) as u32) as usize & (FLASH_WORDS - 1);
            2
        } else if op == 0x95d8 || matches!(op & 0xfe0f, 0x9006 | 0x9007) {
            /* ELPM Rd, (Z) / (Z+)  1001 0101 1101 1000 / 1001 000d dddd 011o */
            let rampz = self.load(0x5B) as usize;
            let z = (rampz << 16) | self.reg16(30) as usize;
            let v = self.lpm_read_byte(z);
            let dst = if op == 0x95d8 { 0 } else { d };
            self.set_reg(dst, v);
            if op & 1 != 0 {
                let z16 = (z as u16).wrapping_add(1);
                self.set_reg16(30, z16);
                if z16 == 0 {
                    self.write_data(0x5B, (rampz.wrapping_add(1)) as u8);
                }
            }
            3
        } else if (op & 0xfc00) == 0x2400 {
            /* EOR  0010 01rd dddd rrrr */
            let res = self.reg(d) ^ self.reg(r);
            self.set_reg(d, res);
            self.flags_logic(res);
            1
        } else if (op & 0xff88) == 0x0308 {
            /* FMUL 0000 0011 0ddd 1rrr */
            let a = self.reg(16 + ((op >> 4) & 7) as usize);
            let b = self.reg(16 + (op & 7) as usize);
            let prod = u32::from(a) * u32::from(b);
            let res = ((prod << 1) & 0xFFFF) as u16;
            self.set_reg16(0, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & !(F_Z | F_C))
                | if res == 0 { F_Z } else { 0 }
                | if prod & 0x8000 != 0 { F_C } else { 0 };
            2
        } else if (op & 0xff88) == 0x0380 {
            /* FMULS */
            let a = self.reg(16 + ((op >> 4) & 7) as usize) as i8 as i32;
            let b = self.reg(16 + (op & 7) as usize) as i8 as i32;
            let prod = a * b;
            self.set_reg16(0, (prod << 1) as u16);
            let s = self.data[SREG];
            self.data[SREG] = (s & !(F_Z | F_C))
                | if prod << 1 & 0xFFFF == 0 { F_Z } else { 0 }
                | if prod & 0x8000 != 0 { F_C } else { 0 };
            2
        } else if (op & 0xff88) == 0x0388 {
            /* FMULSU */
            let a = self.reg(16 + ((op >> 4) & 7) as usize) as i8 as i32;
            let b = self.reg(16 + (op & 7) as usize) as i32;
            let prod = a * b;
            self.set_reg16(0, (prod << 1) as u16);
            let s = self.data[SREG];
            self.data[SREG] = (s & !(F_Z | F_C))
                | if prod << 1 & 0xFFFF == 0 { F_Z } else { 0 }
                | if prod & 0x8000 != 0 { F_C } else { 0 };
            2
        } else if op == 0x9509 {
            /* ICALL 1001 0101 0000 1001 */
            self.push16(pc as u16);
            pc = self.reg16(30) as usize;
            4
        } else if op == 0x9409 {
            /* IJMP 1001 0100 0000 1001 */
            pc = self.reg16(30) as usize;
            2
        } else if (op & 0xf800) == 0xb000 {
            /* IN   1011 0AAd dddd AAAA */
            let v = self.load(io);
            self.set_reg(d, v);
            1
        } else if (op & 0xfe0f) == 0x9403 {
            /* INC  1001 010d dddd 0011 (carry and half carry untouched) */
            let a = self.reg(d);
            let res = a.wrapping_add(1);
            self.set_reg(d, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & (F_C | F_T | F_I | F_H))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x80 != 0 { F_N } else { 0 }
                | if a == 0x7F { F_V } else { 0 };
            self.fix_s();
            1
        } else if (op & 0xfe0e) == 0x940c {
            /* JMP k, 3 words: 1001 010k kkkk 110k */
            let word1 = self.fetch_word(pc);
            let k = (word1 as u32) | ((op as u32 & 1) << 16) | ((op as u32 & 0x1F0) << 13);
            pc = k as usize & (FLASH_WORDS - 1);
            3
        } else if matches!(op & 0xfe0f, 0x9204..=0x9207) {
            /* XCH / LAS / LAC / LAT (atomic read-modify-write at Z; a single
            core cannot interleave, so plain RMW implements them exactly) */
            let z = self.reg16(30) as usize;
            let v = self.load(z);
            let rr = self.reg(d);
            let wrote = match op & 0xfe0f {
                0x9204 => rr,      // XCH
                0x9205 => v | rr,  // LAS
                0x9206 => v & !rr, // LAC
                _ => v ^ rr,       // LAT
            };
            self.write_data(z, wrote);
            self.set_reg(d, v);
            2
        } else if (op & 0xf000) == 0xe000 {
            /* LDI  1110 KKKK dddd KKKK */
            self.set_reg(dd, k8);
            1
        } else if (op & 0xfe0f) == 0x9000 {
            /* LDS Rd, k  1001 000d dddd 0000 + address word */
            let addr = self.fetch_word(pc) as usize;
            pc = (pc + 1) & (FLASH_WORDS - 1);
            let v = self.load(addr);
            self.set_reg(d, v);
            2
        } else if matches!(op & 0xfe0f, 0x900C..=0x900E) {
            /* LD Rd, X / X+ / -X */
            let x = self.reg16(26) as usize;
            let (addr, nx) = match mode {
                1 => (x, x + 1),
                2 => (x.wrapping_sub(1), x.wrapping_sub(1)),
                _ => (x, x),
            };
            let v = self.load(addr);
            self.set_reg(d, v);
            if mode != 0 {
                self.set_reg16(26, nx as u16);
            }
            2
        } else if matches!(op & 0xfe0f, 0x8008 | 0x9009 | 0x900a) {
            /* LD Rd, Y / Y+ / -Y */
            let y = self.reg16(28) as usize;
            let (addr, ny) = match mode {
                1 => (y, y + 1),
                2 => (y.wrapping_sub(1), y.wrapping_sub(1)),
                _ => (y, y),
            };
            let v = self.load(addr);
            self.set_reg(d, v);
            if op & 0xfe0f != 0x8008 {
                self.set_reg16(28, ny as u16);
            }
            2
        } else if (op & 0xd208) == 0x8008 && Self::ld_disp(op) != 0 {
            /* LDD Rd, Y+q */
            let y = self.reg16(28) as usize;
            let v = self.load(y + Self::ld_disp(op));
            self.set_reg(d, v);
            2
        } else if (op & 0xfe0f) == 0x8000 {
            /* LD Rd, Z */
            let z = self.reg16(30) as usize;
            let v = self.load(z);
            self.set_reg(d, v);
            2
        } else if matches!(op & 0xfe0f, 0x9001 | 0x9002) {
            /* LD Rd, Z+ / -Z */
            let z = self.reg16(30) as usize;
            let (addr, nz) = if mode == 1 {
                (z, z + 1)
            } else {
                (z.wrapping_sub(1), z.wrapping_sub(1))
            };
            let v = self.load(addr);
            self.set_reg(d, v);
            self.set_reg16(30, nz as u16);
            2
        } else if (op & 0xd208) == 0x8000 && Self::ld_disp(op) != 0 {
            /* LDD Rd, Z+q */
            let z = self.reg16(30) as usize;
            let v = self.load(z + Self::ld_disp(op));
            self.set_reg(d, v);
            2
        } else if matches!(op & 0xfe0f, 0x9004 | 0x9005) || op == 0x95c8 {
            /* LPM Rd, (Z) / (Z+), and the classic `lpm` (into r0, no +) */
            let z = self.reg16(30) as usize;
            let v = self.lpm_read_byte(z);
            if op == 0x95c8 {
                self.set_reg(0, v);
            } else {
                self.set_reg(d, v);
                if op & 1 != 0 {
                    self.set_reg16(30, (z as u16).wrapping_add(1));
                }
            }
            3
        } else if (op & 0xfe0f) == 0x9406 {
            /* LSR  1001 010d dddd 0110 */
            let a = self.reg(d);
            let res = a >> 1;
            self.set_reg(d, res);
            self.flags_shift(res, a & 1);
            1
        } else if (op & 0xfc00) == 0x2c00 {
            /* MOV  0010 11rd dddd rrrr */
            let v = self.reg(r);
            self.set_reg(d, v);
            1
        } else if (op & 0xff00) == 0x0100 {
            /* MOVW 0000 0001 dddd rrrr */
            let v = self.reg16(2 * (op & 0xF) as usize);
            self.set_reg16(2 * ((op >> 4) & 0xF) as usize, v);
            1
        } else if (op & 0xfc00) == 0x9c00 {
            /* MUL  1001 11rd dddd rrrr */
            let prod = self.reg(d) as u16 * self.reg(r) as u16;
            self.set_reg16(0, prod);
            let s = self.data[SREG];
            self.data[SREG] = (s & !(F_Z | F_C))
                | if prod == 0 { F_Z } else { 0 }
                | if prod & 0x8000 != 0 { F_C } else { 0 };
            2
        } else if (op & 0xff00) == 0x0200 {
            /* MULS 0000 0010 dddd rrrr */
            let a = self.reg(16 + ((op >> 4) & 0xF) as usize) as i8 as i16;
            let b = self.reg(16 + (op & 0xF) as usize) as i8 as i16;
            let res = (a * b) as u16;
            self.set_reg16(0, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & !(F_Z | F_C))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x8000 != 0 { F_C } else { 0 };
            2
        } else if (op & 0xff88) == 0x0300 {
            /* MULSU 0000 0011 0ddd 0rrr */
            let a = self.reg(16 + ((op >> 4) & 7) as usize) as i8 as i16;
            let b = self.reg(16 + (op & 7) as usize) as i16;
            let res = (a * b) as u16;
            self.set_reg16(0, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & !(F_Z | F_C))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x8000 != 0 { F_C } else { 0 };
            2
        } else if (op & 0xfe0f) == 0x9401 {
            /* NEG  1001 010d dddd 0001 */
            let a = self.reg(d);
            let res = 0u8.wrapping_sub(a);
            self.set_reg(d, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & (F_T | F_I))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x80 != 0 { F_N } else { 0 }
                | if res == 0x80 { F_V } else { 0 }
                | if res != 0 { F_C } else { 0 }
                | if ((res >> 3) | (a >> 3)) & 1 != 0 {
                    F_H
                } else {
                    0
                };
            self.fix_s();
            2
        } else if op == 0x0000 {
            /* NOP */
            1
        } else if (op & 0xfc00) == 0x2800 {
            /* OR   0010 10rd dddd rrrr */
            let res = self.reg(d) | self.reg(r);
            self.set_reg(d, res);
            self.flags_logic(res);
            1
        } else if (op & 0xf000) == 0x6000 {
            /* ORI / SBR  0110 KKKK dddd KKKK */
            let res = self.reg(dd) | k8;
            self.set_reg(dd, res);
            self.flags_logic(res);
            1
        } else if (op & 0xf800) == 0xb800 {
            /* OUT  1011 1AAr rrrr AAAA — the source is the bits-[8:4] field */
            let v = self.reg(d);
            self.write_data(io, v);
            1
        } else if (op & 0xfe0f) == 0x900f {
            /* POP  1001 000d dddd 1111 */
            let sp = self.sp() + 1;
            self.set_sp(sp);
            let v = self.load(sp);
            self.set_reg(d, v);
            2
        } else if (op & 0xfe0f) == 0x920f {
            /* PUSH 1001 001d dddd 1111 */
            let sp = self.sp();
            let v = self.reg(d);
            self.write_data(sp, v);
            self.set_sp(sp.wrapping_sub(1));
            2
        } else if (op & 0xf000) == 0xd000 {
            /* RCALL k  1101 kkkk kkkk kkkk */
            self.push16(pc as u16);
            pc = (pc as i32 + k12) as usize & (FLASH_WORDS - 1);
            4
        } else if op == 0x9508 || op == 0x9518 {
            /* RET / RETI */
            let sp = self.sp() + 2;
            self.set_sp(sp);
            pc = u16::from_le_bytes([self.load(sp), self.load(sp - 1)]) as usize;
            if op == 0x9518 {
                self.data[SREG] |= F_I;
            }
            4
        } else if (op & 0xf000) == 0xc000 {
            /* RJMP k  1100 kkkk kkkk kkkk */
            pc = (pc as i32 + k12) as usize & (FLASH_WORDS - 1);
            2
        } else if (op & 0xfe0f) == 0x9407 {
            /* ROR  1001 010d dddd 0111 */
            let a = self.reg(d);
            let c_in = u16::from(self.flag(F_C)) as u8;
            let res = (a >> 1) | (c_in << 7);
            self.set_reg(d, res);
            self.flags_shift(res, a & 1);
            1
        } else if (op & 0xfc00) == 0x0800 {
            /* SBC  0000 10rd dddd rrrr */
            let (a, b) = (self.reg(d), self.reg(r));
            let c = u8::from(self.flag(F_C));
            self.alu_sub(Some(d), a, b, c, true);
            1
        } else if (op & 0xf000) == 0x4000 {
            /* SBCI 0100 KKKK dddd KKKK */
            let (a, b) = (self.reg(dd), k8);
            let c = u8::from(self.flag(F_C));
            self.alu_sub(Some(dd), a, b, c, true);
            1
        } else if (op & 0xff00) == 0x9a00 {
            /* SBI  1001 1010 AAAA Abbb */
            let v = self.load(io5) | (1u8 << bit);
            self.write_data(io5, v);
            1
        } else if (op & 0xff00) == 0x9900 {
            /* SBIC 1001 1001 AAAA Abbb */
            if self.load(io5) & (1 << bit) == 0 {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if (op & 0xff00) == 0x9b00 {
            /* SBIS 1001 1011 AAAA Abbb */
            if self.load(io5) & (1 << bit) != 0 {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if (op & 0xff00) == 0x9700 {
            /* SBIW 1001 0111 KKdd KKKK */
            let lo = 2 * ((op >> 4) & 0x3) as usize + 24;
            let a = self.reg16(lo);
            let k = (op >> 2) & 0x30 | (op & 0x0F);
            let res = a.wrapping_sub(k);
            self.set_reg16(lo, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & (F_T | F_I | F_H))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x8000 != 0 { F_N } else { 0 }
                | if a & !res & 0x8000 != 0 { F_V } else { 0 }
                | if k > a { F_C } else { 0 };
            self.fix_s();
            2
        } else if (op & 0xfe08) == 0xfc00 {
            /* SBRC 1111 110d dddd 0bbb */
            if self.reg(d) & (1 << bit) == 0 {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if (op & 0xfe08) == 0xfe00 {
            /* SBRS 1111 111d dddd 0bbb */
            if self.reg(d) & (1 << bit) != 0 {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if op == 0x9588 {
            /* SLEEP — no power states to model; it simply takes its cycle. */
            1
        } else if op == 0x95e8 || op == 0x95f8 {
            /* SPM / SPM Z+ */
            self.execute_spm(op == 0x95f8);
            1
        } else if (op & 0xfe0f) == 0x9200 {
            /* STS k, Rr  1001 001d dddd 0000 + address word */
            let addr = self.fetch_word(pc) as usize;
            pc = (pc + 1) & (FLASH_WORDS - 1);
            let v = self.reg(d);
            self.write_data(addr, v);
            2
        } else if matches!(op & 0xfe0f, 0x920C..=0x920E) {
            /* ST X / X+ / -X, Rr (Rr is the bits-[8:4] field here) */
            let x = self.reg16(26) as usize;
            let (addr, nx) = match mode {
                1 => (x, x + 1),
                2 => (x.wrapping_sub(1), x.wrapping_sub(1)),
                _ => (x, x),
            };
            let v = self.reg(d);
            self.write_data(addr, v);
            if mode != 0 {
                self.set_reg16(26, nx as u16);
            }
            2
        } else if matches!(op & 0xfe0f, 0x8208 | 0x9209 | 0x920a) {
            /* ST Y / Y+ / -Y */
            let y = self.reg16(28) as usize;
            let (addr, ny) = match mode {
                1 => (y, y + 1),
                2 => (y.wrapping_sub(1), y.wrapping_sub(1)),
                _ => (y, y),
            };
            let v = self.reg(d);
            self.write_data(addr, v);
            if op & 0xfe0f != 0x8208 {
                self.set_reg16(28, ny as u16);
            }
            2
        } else if (op & 0xd208) == 0x8208 && Self::ld_disp(op) != 0 {
            /* STD Y+q */
            let y = self.reg16(28) as usize;
            let v = self.reg(d);
            self.write_data(y + Self::ld_disp(op), v);
            2
        } else if (op & 0xfe0f) == 0x8200 || matches!(op & 0xfe0f, 0x9201 | 0x9202) {
            /* ST Z / Z+ / -Z */
            let z = self.reg16(30) as usize;
            let (addr, nz) = match mode {
                1 => (z, z + 1),
                2 => (z.wrapping_sub(1), z.wrapping_sub(1)),
                _ => (z, z),
            };
            let v = self.reg(d);
            self.write_data(addr, v);
            if op & 0xfe0f != 0x8200 {
                self.set_reg16(30, nz as u16);
            }
            2
        } else if (op & 0xd208) == 0x8200 && Self::ld_disp(op) != 0 {
            /* STD Z+q */
            let z = self.reg16(30) as usize;
            let v = self.reg(d);
            self.write_data(z + Self::ld_disp(op), v);
            2
        } else if (op & 0xfc00) == 0x1800 {
            /* SUB  0001 10rd dddd rrrr */
            let (a, b) = (self.reg(d), self.reg(r));
            self.alu_sub(Some(d), a, b, 0, false);
            1
        } else if (op & 0xf000) == 0x5000 {
            /* SUBI 0101 KKKK dddd KKKK */
            let (a, b) = (self.reg(dd), k8);
            self.alu_sub(Some(dd), a, b, 0, false);
            1
        } else if (op & 0xfe0f) == 0x9402 {
            /* SWAP 1001 010d dddd 0010 */
            let a = self.reg(d);
            self.set_reg(d, a.rotate_left(4));
            1
        } else if op == 0x95a8 {
            /* WDR — no watchdog model yet; the cycle still passes. */
            1
        } else {
            /* Undefined on the ATmega328P (including erased flash 0xFFFF):
            the hardware executes it as a nop. */
            1
        };

        self.pc = pc as u16;
        self.cycles += cycles as u64;
        self.tick_peripherals();
        cycles
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avr::testutil::*;

    #[test]
    fn add_sets_carry_and_half_carry() {
        // 200 + 100 = 300: low byte 44, C = 1. Signed this is -56 + 100 =
        // +44: no overflow and no sign bit, so V = N = S = 0.
        let mut avr = prog(&[ldi(16, 200), ldi(17, 100), rr(ADD, 16, 17)]);
        avr.run(3);
        assert_eq!(avr.reg(16), 44);
        assert_eq!(avr.sreg() & (F_C | F_Z | F_N | F_V), F_C, "carry only");
        // 8 + 8: the carry out of bit 3 raises H.
        let mut avr = prog(&[ldi(16, 8), ldi(17, 8), rr(ADD, 16, 17)]);
        avr.run(3);
        assert_eq!(avr.reg(16), 16);
        assert!(avr.flag(F_H));
    }

    #[test]
    fn adc_chains_the_carry() {
        // 0xFF + 1 clears the result and sets carry; `ADC r16, r16` then
        // gives 0 + 0 + 1 = 1 with the carry spent.
        let mut avr = prog(&[ldi(16, 0xFF), ldi(17, 1), rr(ADD, 16, 17), rr(ADC, 16, 16)]);
        avr.run(3);
        assert!(avr.flag(F_C) && avr.flag(F_Z));
        avr.run(1);
        assert_eq!(avr.reg(16), 1);
        assert!(!avr.flag(F_C));
    }

    #[test]
    fn subi_borrow_sets_carry_not_overflow() {
        // 5 - 6 = -1: C = 1, N = 1, V = 0 (no signed overflow), Z = 0.
        let mut avr = prog(&[ldi(16, 5), subi(16, 6)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0xFF);
        assert_eq!(avr.sreg() & (F_C | F_Z | F_N | F_V), F_C | F_N);
    }

    #[test]
    fn inc_sets_v_at_the_signed_wrap() {
        // 0x7F + 1 = 0x80: V = 1, N = 1, S = 0. Carry must survive the INC.
        let mut avr = prog(&[ldi(17, 0), subi(17, 1), ldi(16, 0x7F), rd(INC, 16)]);
        avr.run(4);
        assert_eq!(avr.reg(16), 0x80);
        assert_eq!(avr.sreg() & (F_V | F_N | F_S), F_V | F_N);
        assert!(avr.flag(F_C), "INC leaves the carry alone");
    }

    #[test]
    fn dec_sets_v_when_the_operand_was_0x80() {
        let mut avr = prog(&[ldi(16, 0x80), rd(DEC, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0x7F);
        assert_eq!(avr.sreg() & (F_V | F_N | F_S), F_V | F_S, "V=1, N=0, S=1");
    }

    #[test]
    fn sbc_and_sbci_only_ever_clear_z_like_cpc() {
        // DOC0856 for SBC and SBCI: "Z: Previous value remains unchanged when
        // the result is zero; cleared otherwise", so a multi-byte subtraction
        // ends with Z set only if every byte came out zero. The first version
        // set Z from the last byte alone, and avr-gcc's float multiply tests
        // the exponent that way (`subi r25, 0x7f` / `sbci r21, 0` / `breq`):
        // 4.0 * 1.0 skipped normalisation and came out 6.0.
        const SUB: u16 = 0x1800;
        const SBC: u16 = 0x0800;
        let sbci =
            |rd: u16, k: u16| 0x4000 | ((k & 0xF0) << 4) | (((rd - 16) & 0xF) << 4) | (k & 0x0F);
        // 0x0100 - 0x0001 = 0x00FF: the high byte is zero, the result is not.
        let cases: [(&str, [u16; 6]); 2] = [
            (
                "SUB/SBC",
                [
                    ldi(16, 0x00),
                    ldi(17, 0x01),
                    ldi(18, 0x01),
                    ldi(19, 0x00),
                    rr(SUB, 16, 18),
                    rr(SBC, 17, 19),
                ],
            ),
            (
                "SUBI/SBCI",
                [ldi(16, 0x00), ldi(17, 0x01), subi(16, 1), sbci(17, 0), 0, 0],
            ),
        ];
        for (name, words) in cases {
            let mut avr = prog(&words);
            avr.run(words.len() as u64);
            assert_eq!(avr.reg16(16), 0x00FF, "{name}");
            assert!(!avr.flag(F_Z), "{name}: 0x00FF is not zero");
            assert!(!avr.flag(F_C), "{name}: no borrow out of the high byte");
        }
        // 0x0101 - 0x0101: both bytes zero, and Z stays set.
        let mut avr = prog(&[ldi(16, 0x01), ldi(17, 0x01), subi(16, 1), sbci(17, 1)]);
        avr.run(4);
        assert_eq!(avr.reg16(16), 0);
        assert!(avr.flag(F_Z));
    }

    #[test]
    fn shifts_inc_and_dec_leave_h_alone() {
        // DOC0856: LSR, ROR and ASR are "- - - ⇔ ⇔ ⇔ ⇔ ⇔", INC and DEC
        // "- - - ⇔ ⇔ ⇔ ⇔ -": none of them touches H. The first version cleared
        // it.
        for (name, op) in [
            ("LSR", LSR),
            ("ROR", ROR),
            ("ASR", ASR),
            ("INC", INC),
            ("DEC", DEC),
        ] {
            let mut avr = prog(&[ldi(16, 0x42), rd(op, 16)]);
            avr.data[SREG] = F_H;
            avr.run(2);
            assert!(avr.flag(F_H), "{name}");
        }
    }

    #[test]
    fn logic_ops_clear_v_and_leave_c_and_h_alone() {
        // DOC0856 for AND, ANDI, OR, ORI and EOR: "I T H S V N Z C" is
        // "- - - ⇔ 0 ⇔ ⇔ -" — V is cleared, S = N, and C and H are untouched.
        // Every result below has an odd number of bits set, which the first
        // version wrongly put into V; and it cleared C.
        const AND: u16 = 0x2000;
        let andi =
            |rd: u16, k: u16| 0x7000 | ((k & 0xF0) << 4) | (((rd - 16) & 0xF) << 4) | (k & 0x0F);
        let ori =
            |rd: u16, k: u16| 0x6000 | ((k & 0xF0) << 4) | (((rd - 16) & 0xF) << 4) | (k & 0x0F);
        let cases: [(&str, [u16; 3], u8); 5] = [
            ("AND", [ldi(16, 0xF1), ldi(17, 0x8F), rr(AND, 16, 17)], 0x81),
            ("ANDI", [ldi(16, 0xF1), andi(16, 0x8F), 0], 0x81),
            ("OR", [ldi(16, 0x80), ldi(17, 0x03), rr(OR, 16, 17)], 0x83),
            ("ORI", [ldi(16, 0x80), ori(16, 0x03), 0], 0x83),
            ("EOR", [ldi(16, 0xFF), ldi(17, 0x7C), rr(EOR, 16, 17)], 0x83),
        ];
        for (name, words, expected) in cases {
            let mut avr = prog(&words);
            avr.data[SREG] = F_C | F_H | F_V;
            avr.run(3);
            assert_eq!(avr.reg(16), expected, "{name}");
            assert_eq!(
                avr.sreg() & (F_Z | F_N | F_V | F_S | F_C | F_H),
                F_N | F_S | F_C | F_H,
                "{name}: N = S = 1, V cleared, C and H as they were"
            );
        }
    }

    #[test]
    fn eor_keeps_the_carry_gcc_just_shifted_out() {
        // How avr-gcc 7.3 takes the top bit of a byte in `shiftOut`: rotate
        // it into C, clear the register with EOR, add C back in. With C
        // cleared by the EOR every bit came out 0 — the pin trace test caught
        // `shiftOut(..., 0xA5)` putting 0x00 on the data pin.
        let mut avr = prog(&[
            ldi(29, 0xA5),
            rr(MOV, 22, 29),
            rr(ADC, 22, 22), // rol r22: C = 1
            rr(EOR, 22, 22),
            rr(ADC, 22, 22),
        ]);
        avr.run(5);
        assert_eq!(avr.reg(22), 1);
    }

    #[test]
    fn com_sets_carry() {
        // ~0xF0 = 0x0F: N = 0, C = 1.
        let mut avr = prog(&[ldi(16, 0xF0), rd(COM, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0x0F);
        assert!(avr.flag(F_C) && !avr.flag(F_N));
    }

    #[test]
    fn neg_flags_follow_the_datasheet() {
        // NEG 0x80 -> 0x80: the one value where V = 1; C = "result != 0".
        let mut avr = prog(&[ldi(16, 0x80), rd(NEG, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0x80);
        assert_eq!(avr.sreg() & (F_C | F_V | F_N), F_C | F_V | F_N);
        // NEG 0 -> 0: Z = 1, C = 0.
        let mut avr = prog(&[ldi(16, 0), rd(NEG, 16)]);
        avr.run(2);
        assert!(avr.flag(F_Z) && !avr.flag(F_C));
    }

    #[test]
    fn lsr_and_asr_push_bit_zero_into_the_carry() {
        // LSR 0x01: result 0, C = 1, Z = 1.
        let mut avr = prog(&[ldi(16, 1), rd(LSR, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0);
        assert!(avr.flag(F_C) && avr.flag(F_Z));
        // ASR 0x81: sign is kept -> 0xC0, C = 1.
        let mut avr = prog(&[ldi(16, 0x81), rd(ASR, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0xC0);
        assert!(avr.flag(F_C) && avr.flag(F_N));
    }

    #[test]
    fn ror_and_rol_thread_the_carry_through() {
        // LSR r17 = 0xFF -> 0x7F with C = 1; ROR r16 = 0x00 -> 0x80.
        let mut avr = prog(&[ldi(16, 0), ldi(17, 0xFF), rd(LSR, 17), rd(ROR, 16)]);
        avr.run(4);
        assert_eq!(avr.reg(16), 0x80);
        assert!(!avr.flag(F_C), "the outgoing bit of 0x00 is 0");
        assert!(avr.flag(F_N));
        // ROL 0x80 with C = 0 (encoded as ADC r16, r16): out 1, in 0 -> 0x00 with C = 1.
        let mut avr = prog(&[ldi(16, 0x80), rol(16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0);
        assert!(avr.flag(F_C) && avr.flag(F_Z));
        // ROL 0x08 with C = 1: bit 3 carries into bit 4 (H = 1), C_in enters bit 0.
        let mut avr = prog(&[ldi(16, 0x08), ldi(17, 0xFF), rd(LSR, 17), rol(16)]);
        avr.run(4);
        assert_eq!(avr.reg(16), 0x11);
        assert!(!avr.flag(F_C) && avr.flag(F_H));
    }

    #[test]
    fn call_with_odd_upper_bit_is_not_misdecoded_as_rol() {
        // 0x940F is CALL's upper word with k16 = 1 (`1001 010k kkkk 111k`),
        // NOT a single-word ROL. It must consume two words, push pc + 2, and
        // jump to the masked target without touching r0.
        let mut avr = prog(&[0x940F, 0x0010]);
        avr.set_reg(0, 0x55);
        let sp_before = avr.sp();
        let cycles = avr.step();
        assert_eq!(cycles, 4);
        assert_eq!(avr.pc, 0x0010);
        assert_eq!(avr.sp(), sp_before - 2);
        assert_eq!(avr.reg(0), 0x55);
    }

    #[test]
    fn swap_exchanges_nibbles() {
        let mut avr = prog(&[ldi(16, 0xA5), rd(SWAP, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0x5A);
    }

    #[test]
    fn mov_and_movw_copy() {
        let mut avr = prog(&[ldi(16, 0xA5), rr(MOV, 20, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(20), 0xA5);
        // MOVW r12, r24: pair numbers are encoded halved: d = 6, r = 12.
        let movw = 0x0100u16 | (6 << 4) | 12;
        let mut avr = prog(&[ldi(24, 0x34), ldi(25, 0x12), movw]);
        avr.run(3);
        assert_eq!(avr.reg16(12), 0x1234);
    }

    #[test]
    fn cp_then_cpc_chain_a_two_byte_compare() {
        // r17:r16 == r19:r18 must leave C = 0 and Z = 1 after CP+CPC.
        let mut avr = prog(&[
            ldi(16, 0x12),
            ldi(17, 0x34),
            ldi(18, 0x12),
            ldi(19, 0x34),
            rr(CP, 16, 18),
            rr(CPC, 17, 19),
        ]);
        avr.run(6);
        assert!(avr.flag(F_Z), "low bytes equal keep Z");
        assert!(!avr.flag(F_C), "high bytes equal without a borrow");
        // r17:r16 = 0x3411 vs 0x3412: low compare borrows, high equal, the
        // borrow propagates -> C = 1, Z = 0.
        let mut avr = prog(&[
            ldi(16, 0x11),
            ldi(17, 0x34),
            ldi(18, 0x12),
            ldi(19, 0x34),
            rr(CP, 16, 18),
            rr(CPC, 17, 19),
        ]);
        avr.run(6);
        assert!(avr.flag(F_C), "the borrow from the low byte persists");
        assert!(!avr.flag(F_Z));
    }

    #[test]
    fn lds_sts_reach_sram() {
        let sts = rd(STS, 16);
        let lds = rd(LDS, 17);
        let mut avr = prog(&[ldi(16, 42), sts, 0x0200, lds, 0x0200]);
        avr.run(1 + 2 + 2);
        assert_eq!(avr.reg(17), 42);
        assert_eq!(avr.read_data(0x0200), 42);
        assert_eq!(avr.pc, 5, "the operand words were consumed");
    }

    #[test]
    fn ld_st_walk_sram_with_x_y_z() {
        // X = 0x0100; ld r16, X+ twice walks the two bytes stored by a
        // separate ST Z+, q.
        let st_z_inc = rd(STS, 17) | 0x01; // 1001 001r rrrr 0001
        let ld_x_inc = rd(LDS, 16) | 0x0D; // 1001 000d dddd 1101
        let mut avr = prog(&[st_z_inc, st_z_inc, ld_x_inc, ld_x_inc]);
        avr.set_reg16(30, 0x0100);
        avr.set_reg16(26, 0x0100);
        avr.set_reg(17, 0x2A);
        avr.run(2); // ST r17, Z+ stores 0x2A at 0x0100
        avr.set_reg(17, 0x2B);
        avr.run(2); // ST r17, Z+ stores 0x2B at 0x0101
        assert_eq!(avr.reg16(30), 0x0102);
        avr.run(2); // LD r16, X+ reads 0x2A
        assert_eq!(avr.reg(16), 0x2A);
        avr.run(2); // LD r16, X+ reads 0x2B
        assert_eq!(avr.reg(16), 0x2B);
        assert_eq!(avr.reg16(26), 0x0102);
    }

    /// `LDD Rd, Z+q` (or `STD Z+q, Rd` when `store`), with `y` selecting the
    /// Y pointer. The layout is the assembler's: `avr-as` emits `std Z+q, r0`
    /// as `0x8200 | (q & 0x20) << 8 | (q & 0x18) << 7 | (q & 7)`, so the
    /// displacement's bit 3 is opcode bit 10.
    fn ldd_std(store: bool, y: bool, rd: u16, q: u16) -> u16 {
        0x8000
            | if y { 0x0008 } else { 0 }
            | ((q & 0x20) << 8)
            | ((q & 0x18) << 7)
            | if store { 0x0200 } else { 0 }
            | (rd << 4)
            | (q & 0x07)
    }

    #[test]
    fn ldd_and_std_reach_the_whole_six_bit_displacement() {
        // Every third of the range: low bits only, the first displacement
        // with bit 3 set, and the largest ones. A dropped bit 3 reads or
        // writes eight bytes short of where the compiler meant.
        let offsets = [0u16, 1, 7, 8, 15, 24, 31, 56, 63];
        let mut words = Vec::new();
        for &q in &offsets {
            words.push(ldd_std(false, false, 16, q)); // ldd r16, Z+q
            words.push(ldd_std(true, false, 16, q)); // std Z+q, r16
        }
        let mut avr = prog(&words);
        avr.set_reg16(30, 0x0100);
        for &q in &offsets {
            avr.write_data(0x0100 + q as usize, 0x11);
            avr.run(2);
            assert_eq!(avr.reg(16), 0x11, "ldd r16, Z+{q} read the wrong byte");
            avr.set_reg(16, 0x22);
            avr.run(2);
            assert_eq!(avr.read_data(0x0100 + q as usize), 0x22, "std Z+{q}, r16");
        }
        assert_eq!(avr.reg16(30), 0x0100, "the pointer is untouched");
    }

    #[test]
    fn ldd_and_std_also_work_through_y() {
        let mut avr = prog(&[ldd_std(false, true, 16, 24), ldd_std(true, true, 16, 24)]);
        avr.set_reg16(28, 0x0200);
        avr.write_data(0x0218, 0x33);
        avr.run(2);
        assert_eq!(avr.reg(16), 0x33, "ldd r16, Y+24");
        avr.set_reg(16, 0x44);
        avr.run(2);
        assert_eq!(avr.read_data(0x0218), 0x44, "std Y+24, r16");
        assert_eq!(avr.reg16(28), 0x0200);
    }

    #[test]
    fn call_ret_and_stack() {
        // rcall +2 at word 0 lands on the `ret` at word 3 and returns to 1.
        let rcall_to_3 = 0xD000u16 | 2;
        let words = [rcall_to_3, ldi(16, 7), ldi(17, 8), RET, ldi(18, 9)];
        let mut avr = prog(&words);
        avr.run(4);
        assert_eq!(avr.pc, 3, "called into the subroutine");
        assert_eq!(avr.sp(), SP_RESET - 2, "one return address on the stack");
        avr.run(4);
        assert_eq!(avr.pc, 1, "returned to the word after the rcall");
        assert_eq!(avr.sp(), SP_RESET, "and popped it");
        avr.run(2); // the two ldi instructions after the return
        assert_eq!(avr.reg(16), 7);
        assert_eq!(avr.reg(17), 8);
    }

    #[test]
    fn jmp_reaches_high_addresses() {
        // k = 0x1234 words: word1 holds k15..0, k16..k21 live in word0.
        let k: u32 = 0x1234;
        let word0 = 0x940Cu16 | (((k >> 16) & 0x1F) as u16) << 4 | (((k >> 21) & 1) as u16);
        let mut avr = prog(&[0x0000, word0, k as u16]);
        avr.run(1);
        avr.run(3);
        assert_eq!(avr.pc, 0x1234);
    }

    #[test]
    fn ijmp_goes_through_z() {
        let mut avr = prog(&[0x9409, 0x0000, 0x0000]);
        avr.set_reg16(30, 2);
        avr.run(2);
        assert_eq!(avr.pc, 2);
    }

    #[test]
    fn push_pop_round_trip() {
        let mut avr = prog(&[ldi(16, 0x5A), rd(PUSH, 16), ldi(16, 0), rd(POP, 17)]);
        avr.run(1 + 2 + 1 + 2);
        assert_eq!(avr.reg(17), 0x5A);
        assert_eq!(avr.reg(16), 0);
        assert_eq!(avr.sp(), SP_RESET, "the stack is balanced again");
    }

    #[test]
    fn rjmp_loops_count_two_cycles() {
        let mut avr = prog(&[0xCFFF]); // rjmp .-1
        let used = avr.run(10);
        assert_eq!(used, 10);
        assert_eq!(avr.pc, 0);
        assert_eq!(avr.cycles, 10);
    }

    #[test]
    fn branches_take_and_fall_through() {
        // OR r16, r16 with r16 = 0 sets Z; BREQ +1 skips one word.
        let mut avr = prog(&[
            ldi(16, 0),
            rr(OR, 16, 16),
            brbs(Z_FLAG, 1),
            ldi(17, 9),
            ldi(17, 5),
        ]);
        avr.run(1 + 1); // ldi, or
        assert!(avr.flag(F_Z));
        let c = avr.run(2);
        assert_eq!(c, 2, "a taken branch costs two");
        assert_eq!(avr.pc, 4, "landed after the skipped word");
        avr.run(1);
        assert_eq!(avr.reg(17), 5, "the skipped ldi never ran");
        // With N instead (never set here) the branch is not taken.
        let mut avr = prog(&[ldi(16, 3), rr(OR, 16, 16), brbs(Z_FLAG, 1), ldi(16, 4)]);
        avr.run(1 + 1 + 1);
        assert!(!avr.flag(F_Z));
        assert_eq!(avr.pc, 3, "a not-taken branch falls through");
        avr.run(1);
        assert_eq!(avr.reg(16), 4);
    }

    #[test]
    fn branch_offsets_sign_extend() {
        // BREQ -1 at word 1 spins forever once Z is set.
        let mut avr = prog(&[
            0x2C00, /* mov r0,r0 doesn't set flags */
            ldi(16, 0),
            rr(OR, 16, 16),
            brbs(Z_FLAG, -1),
        ]);
        avr.run(3); // ldi16? wait word0 is mov; run to word 2
                    // word0 mov(1), word1 ldi(1), word2 or(1) -> Z set, pc = 3.
        assert_eq!(avr.pc, 3);
        avr.run(2); // taken
        assert_eq!(avr.pc, 3, "breq -1 loops onto itself");
    }

    #[test]
    fn skips_handle_two_word_instructions() {
        // CPSE r16, r17 equal skips the following STS (two words): three
        // cycles total, pc three words ahead.
        let cpse = rr(CPSE, 16, 17);
        let sts = rd(STS, 16);
        let mut avr = prog(&[cpse, sts, 0x0300, ldi(16, 0)]);
        avr.set_reg(16, 0);
        avr.set_reg(17, 0);
        let used = avr.step();
        assert_eq!(used, 3);
        assert_eq!(avr.pc, 3);
        // A one-word skip target costs two.
        let mut avr = prog(&[cpse, ldi(16, 1), ldi(17, 2)]);
        avr.set_reg(16, 0);
        avr.set_reg(17, 0);
        let used = avr.step();
        assert_eq!(used, 2);
        assert_eq!(avr.pc, 2);
    }

    #[test]
    fn sbic_skips_on_a_cleared_io_bit() {
        // SBIC PORTD, bit 3; skip the following ldi if the bit is 0.
        let sbic = 0x9900u16 | (0x0B << 3) | 3; // A = PORTD(0x0B), bit 3
        let mut avr = prog(&[sbic, ldi(16, 9), ldi(16, 5)]);
        avr.write_data(DATA_PORT[2], 0x00);
        avr.run(3); // skip (2 cycles) + the surviving ldi
        assert_eq!(avr.reg(16), 5, "the skip happened");
        let mut avr = prog(&[sbic, ldi(16, 9), ldi(16, 5)]);
        avr.write_data(DATA_PORT[2], 0x08);
        avr.run(2); // sbic + ldi r16, 9
        assert_eq!(avr.reg(16), 9, "bit set: no skip");
    }

    #[test]
    fn sbis_sbrc_sbrs_skip_the_right_way() {
        // SBIS PORTB bit 0:
        let sbis = 0x9B00u16 | (0x05 << 3);
        let mut avr = prog(&[sbis, ldi(16, 1), ldi(16, 2)]);
        avr.write_data(DATA_PORT[0], 1);
        avr.run(3); // skip (2) + surviving ldi
        assert_eq!(avr.reg(16), 2);
        // SBRC r16, 2: skip when bit 2 is clear.
        let sbrc = 0xFC00u16 | (16 << 4) | 2;
        let mut avr = prog(&[sbrc, ldi(16, 1), ldi(16, 2)]);
        avr.set_reg(16, 0);
        avr.run(3);
        assert_eq!(avr.reg(16), 2);
    }

    #[test]
    fn sbrc_and_sbrs_name_the_register_in_bits_eight_to_four() {
        // `avr-as` puts the register of `SBRC`/`SBRS` in bits [8:4] — the
        // same field as every other single-operand instruction. The `r` of
        // the datasheet's `1111 111r rrrr 0bbb` is a register, not the
        // second-register nibble: `sbrs r0, 7` assembles to 0xFE07 and
        // `sbrs r23, 7` to 0xFF77. Reading the wrong field is invisible on
        // r16..r31 and breaks r0..r15, which is where a real sketch's
        // `while (!(SPSR & _BV(SPIF)))` puts its status byte.
        for &(op, comment) in &[(0xFE07u16, "sbrs r0, 7"), (0xFF77, "sbrs r23, 7")] {
            // bit set: the following ldi is skipped
            let mut avr = prog(&[op, ldi(16, 1), ldi(16, 2)]);
            avr.set_reg(0, 0x80);
            avr.set_reg(23, 0x80);
            avr.run(3);
            assert_eq!(avr.reg(16), 2, "{comment} with the bit set must skip");
            // bit clear: it is not
            let mut avr = prog(&[op, ldi(16, 1), ldi(16, 2)]);
            avr.run(2);
            assert_eq!(avr.reg(16), 1, "{comment} with the bit clear must not skip");
        }
        for &(op, comment) in &[(0xFC07u16, "sbrc r0, 7"), (0xFD77, "sbrc r23, 7")] {
            let mut avr = prog(&[op, ldi(16, 1), ldi(16, 2)]);
            avr.set_reg(0, 0x00);
            avr.set_reg(23, 0x00);
            avr.run(3);
            assert_eq!(avr.reg(16), 2, "{comment} with the bit clear must skip");
            let mut avr = prog(&[op, ldi(16, 1), ldi(16, 2)]);
            avr.set_reg(0, 0x80);
            avr.set_reg(23, 0x80);
            avr.run(2);
            assert_eq!(avr.reg(16), 1, "{comment} with the bit set must not skip");
        }
    }

    #[test]
    fn adiw_sbiw_operate_on_pointer_pairs() {
        // ADIW Z, 10 then SBIW Z, 3.
        // `ADIW Z, 10` then `SBIW Z, 3`: Z = R30:R31, pair field dd = 3.
        let adiw = 0x9600u16 | (3 << 4) | 10;
        let sbiw = 0x9700u16 | (3 << 4) | 3;
        let mut avr = prog(&[adiw, sbiw]);
        avr.set_reg16(30, 100);
        avr.run(2 + 2);
        assert_eq!(avr.reg16(30), 107);
        assert!(!avr.flag(F_C) && !avr.flag(F_Z));
        // `SBIW Z, 63` from 50 borrows: C = 1.
        let k: u16 = 63;
        let sbiw_big = 0x9700u16 | (3 << 4) | ((k & 0x30) << 2) | (k & 0x0F);
        let mut avr = prog(&[sbiw_big]);
        avr.set_reg16(30, 50);
        avr.run(2);
        assert!(avr.flag(F_C), "63 > 50 borrows out");
        assert_eq!(avr.reg16(30), 50u16.wrapping_sub(63));
    }

    #[test]
    fn bst_bld_round_trip_a_bit() {
        // BST r16 bit 5 -> BLD r17 bit 1.
        let mut avr = prog(&[
            ldi(16, 0b0010_0000),
            0xFA00u16 | (16 << 4) | 5, // BST
            ldi(17, 0),
            0xF800u16 | (17 << 4) | 1, // BLD r17, 1
        ]);
        avr.run(4);
        assert_eq!(avr.reg(17), 0b0000_0010);
    }

    #[test]
    fn lpm_reads_program_memory() {
        let mut avr = Avr::new();
        avr.reset_cpu();
        load_image(
            &mut avr,
            &HexImage {
                start: 10,
                bytes: vec![0xCD, 0xAB],
            },
        );
        // LPM r16, Z at Z = 11 reads the high byte of word 5.
        let lpm = 0x9000u16 | (16 << 4) | 4;
        avr.flash[0] = lpm;
        avr.set_reg16(30, 11);
        avr.run(3);
        assert_eq!(avr.reg(16), 0xAB);
        // LPM r16, Z+ increments.
        avr.pc = 0;
        avr.set_reg16(30, 10);
        let lpm_inc = 0x9000u16 | (16 << 4) | 5;
        avr.flash[0] = lpm_inc;
        avr.run(3);
        assert_eq!(avr.reg(16), 0xCD);
        assert_eq!(avr.reg16(30), 11);
    }

    #[test]
    fn erased_flash_and_reserved_opcodes_execute_as_nop() {
        let mut avr = Avr::new();
        avr.reset_cpu(); // all 0xFFFF
        let used = avr.run(3);
        assert_eq!(used, 3);
        assert_eq!(avr.pc, 3);
    }
}

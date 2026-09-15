// SPDX-License-Identifier: GPL-2.0-or-later
//! An AVR (ATmega328P-class) CPU core: instruction decoder, memory map and
//! interrupt plumbing, plus the Intel HEX loader firmware arrives through and
//! the base64 packaging the circuit file stores it in.
//!
//! This is **not** a port of CircuitJS1: the reference simulator has no
//! microcontroller element. The normative sources are the Atmel AVR
//! Instruction Set Manual (DOC0856: opcode encodings, operand layouts and
//! flag behaviour) and the ATmega328P datasheet (memory map, vector table,
//! per-instruction cycle counts). Undefined opcodes execute as `nop`, as the
//! hardware does, which also makes erased flash (`0xFFFF`) harmless.
//!
//! # Reproducibility
//!
//! The core is a pure state machine over integer arithmetic: no clock, no
//! randomness, no floating point. Given the same flash image and the same
//! sampled inputs it executes the same instruction sequence on every
//! platform, like the rest of the port.
//!
//! # Interaction
//!
//! The core owns only bytes. The direction of a pin and the level the outside
//! world drives into `PINx` are pushed in and pulled out by the element at
//! each timestep boundary ([`Avr::run`] never sees a solver): inputs are
//! written straight into the `PINx` data bytes, and [`Avr::write_data`]
//! ignores writes to those bytes, so a program storing to a PIN register
//! reads back the sampled level, exactly like the hardware.

use std::collections::BTreeMap;
use std::fmt;

// ---------------------------------------------------------------------------
// Data-space layout (ATmega328P)
// ---------------------------------------------------------------------------

/// I/O registers live at data address `io + 0x20`; the window covers
/// data `0x20..=0x5F`.
pub const IO_BASE: usize = 0x20;
/// First SRAM address; SRAM is `0x100..=0x8FF` (2 KiB).
pub const SRAM_BASE: usize = 0x100;
/// One past the last byte of the emulated data space.
pub const DATA_END: usize = 0x900;

/// SREG: I/O 0x3F.
pub const SREG: usize = 0x5F;
/// SPL/SPH: I/O 0x3D/0x3E.
pub const SPL: usize = 0x5D;
pub const SPH: usize = 0x5E;

/// I/O-space addresses of the three ports, for callers that name registers.
pub const IO_PIN: [usize; 3] = [0x03, 0x06, 0x09];
pub const IO_DDR: [usize; 3] = [0x04, 0x07, 0x0A];
pub const IO_PORT: [usize; 3] = [0x05, 0x08, 0x0B];

/// The same three ports in data space (I/O + 0x20): B, C, D.
pub const DATA_PIN: [usize; 3] = [0x23, 0x26, 0x29];
pub const DATA_DDR: [usize; 3] = [0x24, 0x27, 0x2A];
pub const DATA_PORT: [usize; 3] = [0x25, 0x28, 0x2B];

/// SREG bit masks.
pub const F_C: u8 = 1 << 0;
pub const F_Z: u8 = 1 << 1;
pub const F_N: u8 = 1 << 2;
pub const F_V: u8 = 1 << 3;
pub const F_S: u8 = 1 << 4;
pub const F_H: u8 = 1 << 5;
pub const F_T: u8 = 1 << 6;
pub const F_I: u8 = 1 << 7;

/// 32 Ki words of program memory, as on the ATmega328P.
pub const FLASH_WORDS: usize = 32 * 1024;

/// Vectors are `2` words apart on the ATmega328P, so vector *n* (1-based,
/// as the datasheet numbers them; 1 is RESET) starts at word `2 * (n - 1)`.
pub const VECTOR_STRIDE_WORDS: u16 = 2;

/// Power-on stack pointer: the top of SRAM.
pub const SP_RESET: usize = DATA_END - 1;

// ---------------------------------------------------------------------------
// The core
// ---------------------------------------------------------------------------

/// One emulated AVR core.
pub struct Avr {
    /// Program memory as 16-bit instruction words.
    flash: Vec<u16>,
    /// Register file + I/O + SRAM in one byte array laid out exactly like the
    /// chip's data space: `0x00..0x1F` registers, `0x20..0x5F` I/O,
    /// `0x100..0x8FF` SRAM. A flat array makes `LD`/`ST`/`IN`/`OUT`/`PUSH`
    /// share one path and needs no `unsafe`.
    data: [u8; DATA_END],
    /// Program counter, in **words**.
    pub pc: u16,
    /// Total cycles executed since the core was constructed or reset.
    pub cycles: u64,
    /// One bit per interrupt source currently requesting service.
    /// Peripherals raise lines with [`Avr::irq_raise`]; nothing in the core
    /// itself does, so a bare core never takes an interrupt.
    pending: u32,
}

impl Default for Avr {
    fn default() -> Self {
        Self::new()
    }
}

impl Avr {
    pub fn new() -> Self {
        Avr {
            flash: vec![0xFFFF; FLASH_WORDS],
            data: [0; DATA_END],
            pc: 0,
            cycles: 0,
            pending: 0,
        }
    }

    /// Power-on reset: clear the register file, point at the reset vector,
    /// and park the stack pointer at the top of SRAM.
    pub fn reset_cpu(&mut self) {
        self.data = [0; DATA_END];
        self.pending = 0;
        self.pc = 0;
        self.cycles = 0;
        self.set_sp(SP_RESET);
    }

    pub fn flash(&self) -> &[u16] {
        &self.flash
    }

    /// Program word `w`; fetching past the end wraps like a truncated
    /// address bus.
    fn fetch_word(&self, w: usize) -> u16 {
        self.flash[w & (FLASH_WORDS - 1)]
    }

    /// One program-memory **byte**; unwritten flash reads `0xFF`, like erased
    /// memory.
    pub fn flash_byte(&self, addr: usize) -> u8 {
        (self.fetch_word(addr >> 1) >> (8 * (addr & 1))) as u8
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn sreg(&self) -> u8 {
        self.data[SREG]
    }

    /// Record the levels the outside world drives into one port's pins,
    /// bypassing the write-ignore rule that applies to *program* stores.
    /// The element calls this once per timestep with its sampled solver
    /// voltages; `IN`/`LDS`/bit-tests then observe them.
    pub fn sync_pins(&mut self, port: usize, bits: u8) {
        self.data[DATA_PIN[port & 3]] = bits;
    }

    pub fn flag(&self, bit: u8) -> bool {
        self.data[SREG] & bit != 0
    }

    /// `SPL`/`SPH` are live bytes of `data` on the real part (reading SREG
    /// through `IN` sees whatever was written); the stack pointer is simply
    /// that little-endian pair.
    pub fn sp(&self) -> usize {
        u16::from_le_bytes([self.data[SPL], self.data[SPH]]) as usize
    }

    pub fn set_sp(&mut self, sp: usize) {
        let b = (sp as u16).to_le_bytes();
        self.data[SPL] = b[0];
        self.data[SPH] = b[1];
    }

    pub fn irq_raise(&mut self, vector: u32) {
        self.pending |= 1u32 << vector;
    }

    pub fn irq_clear(&mut self, vector: u32) {
        self.pending &= !(1u32 << vector);
    }

    pub fn irq_pending(&self) -> u32 {
        self.pending
    }

    // ---- data-space access ------------------------------------------------

    /// Data-space read. Addresses past the emulated space read as 0.
    pub fn read_data(&self, addr: usize) -> u8 {
        self.data.get(addr).copied().unwrap_or(0)
    }

    /// Data-space write. Writes to a `PINx` register are ignored: those bits
    /// are driven by the outside world, refreshed by the element at every
    /// timestep boundary, so the program's own stores never masquerade as
    /// pin state — exactly the hardware behaviour.
    pub fn write_data(&mut self, addr: usize, value: u8) {
        if addr == DATA_PIN[0] || addr == DATA_PIN[1] || addr == DATA_PIN[2] {
            return;
        }
        if let Some(slot) = self.data.get_mut(addr) {
            *slot = value;
        }
    }

    /// The register file (data `0x00..=0x1F`), borrowed out for the element's
    /// per-step synchronisation.
    pub fn reg(&self, n: usize) -> u8 {
        self.data[n & 0x1F]
    }

    pub fn set_reg(&mut self, n: usize, v: u8) {
        self.data[n & 0x1F] = v;
    }

    // ---- instruction helpers ----------------------------------------------

    fn reg16(&self, lo: usize) -> u16 {
        u16::from_le_bytes([self.reg(lo), self.reg(lo + 1)])
    }

    fn set_reg16(&mut self, lo: usize, v: u16) {
        let b = v.to_le_bytes();
        self.set_reg(lo, b[0]);
        self.set_reg(lo + 1, b[1]);
    }

    fn push16(&mut self, v: u16) {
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
    /// CPC (`dst = None`); `z_chain` selects CPC's "Z only ever clears" rule.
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
        let c = if z_chain && b as u16 + c_in as u16 == a as u16 && c_in == 0 {
            prev & F_C != 0 // equal operands leave the borrow chain alone
        } else {
            sub > a as u16
        };
        self.data[SREG] = (prev & (F_T | F_I))
            | if z { F_Z } else { 0 }
            | if res & 0x80 != 0 { F_N } else { 0 }
            | (v << 3)
            | (h << 5)
            | if c { F_C } else { 0 };
        self.fix_s();
    }

    /// Z/N/V/S for AND/OR/EOR/COM and their immediate forms: V is the odd
    /// parity of the result; C is left for the caller to clear (or set).
    fn flags_logic(&mut self, res: u8) {
        let v = (res.count_ones() & 1) as u8;
        self.data[SREG] = (self.data[SREG] & (F_T | F_I | F_C))
            | if res == 0 { F_Z } else { 0 }
            | if res & 0x80 != 0 { F_N } else { 0 }
            | (v << 3);
        self.fix_s();
    }

    /// Shared flag write for the shifts and rotates: C/Z/N/V/S from the
    /// result and the outgoing bit.
    fn flags_shift(&mut self, res: u8, c_out: u8) {
        let n = res >> 7;
        let v = (c_out ^ n) & 1;
        self.data[SREG] = (self.data[SREG] & (F_T | F_I))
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
        ((op & 7) | ((op >> 7) & 0x30) | ((op >> 8) & 0x20)) as usize
    }

    /// Skip the next instruction: one base cycle plus one per word of the
    /// skipped instruction (two words for `LDS`/`STS`/`CALL`/`JMP`).
    fn skip(&self, pc: &mut usize) -> u32 {
        let next = self.fetch_word(*pc);
        let extra = usize::from(Self::is_two_word(next));
        *pc += 1 + extra;
        2 + extra as u32
    }

    // ---- the decoder --------------------------------------------------------

    /// Execute one instruction; returns the cycles it consumed.
    ///
    /// `pc` convention: the opcode is fetched, then the *local* `pc` starts
    /// one word past it; multi-word operands are consumed from there, jumps
    /// write an absolute or relative value, and the local is stored back at
    /// the end. This keeps every arm's arithmetic in one place.
    fn step(&mut self) -> u32 {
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
            self.data[SREG] &= !F_C;
            1
        } else if (op & 0xf000) == 0x7000 {
            /* ANDI 0111 KKKK dddd KKKK */
            let res = self.reg(dd) & k8;
            self.set_reg(dd, res);
            self.flags_logic(res);
            self.data[SREG] &= !F_C;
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
        } else if (op & 0xfe0f) == 0x940f {
            /* ROL  1001 010d dddd 1111 — must be matched before CALL: its
               low bits are a subset of CALL's `...111k` shape, and avr-gcc
               never emits a CALL whose k15/k16 bits would mimic ROL (the
               addresses do not exist on a 328P). */
            let a = self.reg(d);
            let c_in = u8::from(self.flag(F_C));
            let res = (a << 1) | c_in;
            self.set_reg(d, res);
            self.flags_shift(res, a >> 7);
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
            let v = self.read_data(io5) & !(1u8 << bit);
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
            self.data[SREG] = (s & (F_C | F_T | F_I))
                | if res == 0 { F_Z } else { 0 }
                | if res & 0x80 != 0 { F_N } else { 0 }
                | if a == 0x80 { F_V } else { 0 };
            self.fix_s();
            1
        } else if op == 0x9519 {
            /* EICALL 1001 0101 0001 1001 (reserved on the 328P, decoded anyway) */
            self.push16(pc as u16);
            let eind = self.read_data(0x5C) as u32;
            pc = ((eind << 16) | self.reg16(30) as u32) as usize & (FLASH_WORDS - 1);
            4
        } else if op == 0x9419 {
            /* EIJMP */
            let eind = self.read_data(0x5C) as u32;
            pc = ((eind << 16) | self.reg16(30) as u32) as usize & (FLASH_WORDS - 1);
            2
        } else if op == 0x95d8 || matches!(op & 0xfe0f, 0x9006 | 0x9007) {
            /* ELPM Rd, (Z) / (Z+)  1001 0101 1101 1000 / 1001 000d dddd 011o */
            let rampz = self.read_data(0x5B) as usize;
            let z = (rampz << 16) | self.reg16(30) as usize;
            let v = self.flash_byte(z);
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
            self.data[SREG] &= !F_C;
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
            let v = self.read_data(io);
            self.set_reg(d, v);
            1
        } else if (op & 0xfe0f) == 0x9403 {
            /* INC  1001 010d dddd 0011 (carry untouched) */
            let a = self.reg(d);
            let res = a.wrapping_add(1);
            self.set_reg(d, res);
            let s = self.data[SREG];
            self.data[SREG] = (s & (F_C | F_T | F_I))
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
            let v = self.read_data(z);
            let rr = self.reg(d);
            let wrote = match op & 0xfe0f {
                0x9204 => rr,          // XCH
                0x9205 => v | rr,      // LAS
                0x9206 => v & !rr,     // LAC
                _ => v ^ rr,           // LAT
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
            let v = self.read_data(addr);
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
            let v = self.read_data(addr);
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
            let v = self.read_data(addr);
            self.set_reg(d, v);
            if op & 0xfe0f != 0x8008 {
                self.set_reg16(28, ny as u16);
            }
            2
        } else if (op & 0xd208) == 0x8008 && Self::ld_disp(op) != 0 {
            /* LDD Rd, Y+q */
            let y = self.reg16(28) as usize;
            let v = self.read_data(y + Self::ld_disp(op));
            self.set_reg(d, v);
            2
        } else if (op & 0xfe0f) == 0x8000 {
            /* LD Rd, Z */
            let z = self.reg16(30) as usize;
            let v = self.read_data(z);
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
            let v = self.read_data(addr);
            self.set_reg(d, v);
            self.set_reg16(30, nz as u16);
            2
        } else if (op & 0xd208) == 0x8000 && Self::ld_disp(op) != 0 {
            /* LDD Rd, Z+q */
            let z = self.reg16(30) as usize;
            let v = self.read_data(z + Self::ld_disp(op));
            self.set_reg(d, v);
            2
        } else if matches!(op & 0xfe0f, 0x9004 | 0x9005) || op == 0x95c8 {
            /* LPM Rd, (Z) / (Z+), and the classic `lpm` (into r0, no +) */
            let z = self.reg16(30) as usize;
            let v = self.flash_byte(z);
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
                | if ((res >> 3) | (a >> 3)) & 1 != 0 { F_H } else { 0 };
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
            self.data[SREG] &= !F_C;
            1
        } else if (op & 0xf000) == 0x6000 {
            /* ORI / SBR  0110 KKKK dddd KKKK */
            let res = self.reg(dd) | k8;
            self.set_reg(dd, res);
            self.flags_logic(res);
            self.data[SREG] &= !F_C;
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
            let v = self.read_data(sp);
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
            pc = u16::from_le_bytes([self.read_data(sp), self.read_data(sp - 1)]) as usize;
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
            self.alu_sub(Some(d), a, b, c, false);
            1
        } else if (op & 0xf000) == 0x4000 {
            /* SBCI 0100 KKKK dddd KKKK */
            let (a, b) = (self.reg(dd), k8);
            let c = u8::from(self.flag(F_C));
            self.alu_sub(Some(dd), a, b, c, false);
            1
        } else if (op & 0xff00) == 0x9a00 {
            /* SBI  1001 1010 AAAA Abbb */
            let v = self.read_data(io5) | (1u8 << bit);
            self.write_data(io5, v);
            1
        } else if (op & 0xff00) == 0x9900 {
            /* SBIC 1001 1001 AAAA Abbb */
            if self.read_data(io5) & (1 << bit) == 0 {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if (op & 0xff00) == 0x9b00 {
            /* SBIS 1001 1011 AAAA Abbb */
            if self.read_data(io5) & (1 << bit) != 0 {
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
            /* SBRC 1111 110r rrrr 0bbb */
            if self.reg(r) & (1 << bit) == 0 {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if (op & 0xfe08) == 0xfe00 {
            /* SBRS 1111 111r rrrr 0bbb */
            if self.reg(r) & (1 << bit) != 0 {
                self.skip(&mut pc)
            } else {
                1
            }
        } else if op == 0x9588 {
            /* SLEEP — no power states to model; it simply takes its cycle. */
            1
        } else if op == 0x95e8 || op == 0x95f8 {
            /* SPM — self-programming is not modelled; flash is read-only. */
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
        cycles
    }

    // ---- run loop -----------------------------------------------------------

    /// Execute instructions until `budget` cycles have passed, servicing a
    /// pending interrupt (four cycles: push, clear `I`, vector fetch) before
    /// each instruction whenever the global enable is set. Returns the cycles
    /// actually consumed, which can exceed the budget by one instruction.
    ///
    /// A caller emulating the RESET line simply stops calling this while the
    /// pin is low.
    pub fn run(&mut self, budget: u64) -> u64 {
        let mut used = 0u64;
        while used < budget {
            if self.pending != 0 && self.flag(F_I) {
                let vector = self.pending.trailing_zeros();
                self.pending &= !(1u32 << vector);
                self.push16(self.pc);
                self.data[SREG] &= !F_I;
                self.pc = (vector as u16).wrapping_mul(VECTOR_STRIDE_WORDS);
                used += 4;
                continue;
            }
            used += u64::from(self.step());
        }
        used
    }
}

// ---------------------------------------------------------------------------
// Intel HEX
// ---------------------------------------------------------------------------

/// A program image: `bytes` loaded so that byte `n` lands at flash byte
/// address `start + n`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HexImage {
    pub start: u32,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AvrError {
    /// A line does not start with `:`, or its length disagrees with the
    /// record body.
    BadRecord(usize),
    /// A non-hex digit inside a record.
    BadDigit(usize),
    /// A record whose checksum does not add up.
    BadChecksum(usize),
    /// A record type this loader does not know.
    UnsupportedType(usize, u8),
    /// Program data beyond the emulated flash.
    OutOfFlash(usize, u32),
}

impl fmt::Display for AvrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AvrError::BadRecord(l) => write!(f, "line {l}: malformed record"),
            AvrError::BadDigit(l) => write!(f, "line {l}: non-hex digit"),
            AvrError::BadChecksum(l) => write!(f, "line {l}: bad checksum"),
            AvrError::UnsupportedType(l, t) => {
                write!(f, "line {l}: unsupported record type {t:02X}")
            }
            AvrError::OutOfFlash(l, a) => {
                write!(f, "line {l}: address {a:#06x} is beyond the emulated flash")
            }
        }
    }
}

impl std::error::Error for AvrError {}

fn hex_val(c: u8) -> Option<u32> {
    match c {
        b'0'..=b'9' => Some((c - b'0') as u32),
        b'a'..=b'f' => Some((c - b'a' + 10) as u32),
        b'A'..=b'F' => Some((c - b'A' + 10) as u32),
        _ => None,
    }
}

fn hexn(s: &str) -> Option<u32> {
    let mut v = 0u32;
    for c in s.bytes() {
        v = v * 16 + hex_val(c)?;
    }
    Some(v)
}

fn hex2(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    Some(hex_val(b[0])? * 16 + hex_val(b[1])?)
}

/// Parse an Intel HEX file into one contiguous image.
///
/// Supports the record types the Arduino toolchain emits: `00` data, `01`
/// end-of-file, `02` extended segment address and `04` extended linear
/// address. Start-address records (`03`/`05`) are skipped: the reset vector
/// is fixed on the AVR, and avr-objcopy only emits them for bootloaders.
///
/// Gaps between records are filled with `0xFF`, the erased-flash level, so a
/// program image round-trips through [`b64_encode`] and [`load_image`]
/// unchanged.
pub fn parse_hex(text: &str) -> Result<HexImage, AvrError> {
    let mut mem: BTreeMap<u32, u8> = BTreeMap::new();
    let mut base: u32 = 0;
    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let body = match line.strip_prefix(':') {
            Some(b) => b,
            None => return Err(AvrError::BadRecord(line_no)),
        };
        if body.len() < 10 || body.len() % 2 != 0 {
            return Err(AvrError::BadRecord(line_no));
        }
        let count = hex2(&body[0..2]).ok_or(AvrError::BadDigit(line_no))? as usize;
        let addr = hexn(&body[2..6]).ok_or(AvrError::BadDigit(line_no))?;
        let rectype = hex2(&body[6..8]).ok_or(AvrError::BadDigit(line_no))? as u8;
        if body.len() != 10 + count * 2 {
            return Err(AvrError::BadRecord(line_no));
        }
        let mut sum: u32 = count as u32 + (addr & 0xFF) + (addr >> 8)
            + u32::from(rectype);
        let mut data = Vec::with_capacity(count);
        for i in 0..count {
            let v = hex2(&body[8 + i * 2..10 + i * 2]).ok_or(AvrError::BadDigit(line_no))?;
            sum += v;
            data.push(v as u8);
        }
        let check = hex2(&body[8 + count * 2..10 + count * 2]).ok_or(AvrError::BadDigit(line_no))?;
        if (sum + check) & 0xFF != 0 {
            return Err(AvrError::BadChecksum(line_no));
        }
        match rectype {
            0x00 => {
                let full = base + addr;
                for (i, b) in data.iter().enumerate() {
                    mem.insert(full + i as u32, *b);
                }
            }
            0x01 => break,
            0x02 => base = ((data[0] as u32) << 8 | data[1] as u32) << 4,
            0x04 => base = (data[0] as u32) << 24 | (data[1] as u32) << 16,
            0x03 | 0x05 => {}
            _ => return Err(AvrError::UnsupportedType(line_no, rectype)),
        }
    }
    let flash_bytes = (FLASH_WORDS * 2) as u32;
    let (start, end) = match (mem.keys().next(), mem.keys().next_back()) {
        (Some(&lo), Some(&hi)) => {
            if hi >= flash_bytes {
                return Err(AvrError::OutOfFlash(0, hi));
            }
            (lo, hi + 1)
        }
        // A file with no data records loads nothing; the empty image is a
        // legitimate state ("no firmware"), not an error.
        _ => return Ok(HexImage::default()),
    };
    let start = start & !1; // word-align: the AVR fetches words
    let mut bytes = vec![0xFFu8; (end - start) as usize];
    for (a, v) in &mem {
        bytes[(*a - start) as usize] = *v;
    }
    Ok(HexImage { start, bytes })
}

/// Copy an image into the core's flash ([`Avr::load_image`]).
pub fn load_image(avr: &mut Avr, image: &HexImage) {
    avr.load_image(image);
}

impl Avr {
    /// Copy a program image into flash, byte-aligned at `image.start`.
    pub fn load_image(&mut self, image: &HexImage) {
        for (i, b) in image.bytes.iter().enumerate() {
            let addr = image.start as usize + i;
            let word = addr >> 1;
            if word < FLASH_WORDS {
                let old = self.flash[word];
                self.flash[word] = if addr & 1 == 0 {
                    (old & 0xFF00) | u16::from(*b)
                } else {
                    (old & 0x00FF) | (u16::from(*b) << 8)
                };
            }
        }
    }

    /// Replace the whole flash with an image (erasing everything else), then
    /// reset the core so the new firmware runs from its reset vector. Used
    /// when firmware is loaded or swapped; the circuit file restore path goes
    /// through [`Avr::load_image`] on fresh zeroed-out flash instead.
    pub fn load_program(&mut self, image: &HexImage) {
        self.flash.iter_mut().for_each(|w| *w = 0xFFFF);
        self.load_image(image);
        self.reset_cpu();
    }
}

// ---------------------------------------------------------------------------
// base64 (the firmware carrier inside the circuit file)
// ---------------------------------------------------------------------------

/// The URL-safe alphabet (`-` and `_` in place of `+` and `/`).
///
/// The circuit-file tokenizer splits on `" +\t\n\r\f"` — the same
/// delimiter set Java's `StringTokenizer` used everywhere in the original —
/// and `+` is in that set. Standard base64 would therefore chop firmware
/// tokens apart at every `+`; the URL-safe variant cannot. `b64_decode`
/// accepts both alphabets.
const B64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64 (URL-safe alphabet) with `=` padding — a token that survives the
/// circuit-file tokenizer unchanged.
pub fn b64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        out.push(B64_CHARS[(n >> 18) as usize & 63] as char);
        out.push(B64_CHARS[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64_CHARS[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_CHARS[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Decode standard base64 (with or without padding); `None` on anything that
/// is not valid base64.
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return Some(vec![]);
    }
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'-' | b'+' => Some(62),
            b'_' | b'/' => Some(63),
            _ => None,
        }
    };
    let mut acc = 0u32;
    let mut bits = 0u32;
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3 + 3);
    for &c in bytes {
        if c == b'=' {
            break;
        }
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Assemble instruction words into flash from word 0, with the core reset.
    fn prog(words: &[u16]) -> Avr {
        let mut avr = Avr::new();
        avr.reset_cpu();
        for (i, w) in words.iter().enumerate() {
            avr.flash[i] = *w;
        }
        avr
    }

    // Instruction builders, straight from the datasheet layouts.

    /// `LDI Rd, K` — Rd in 16..=31.
    fn ldi(rd: u16, k: u16) -> u16 {
        0xE000 | ((k & 0xF0) << 4) | (((rd - 16) & 0xF) << 4) | (k & 0x0F)
    }
    /// `SUBI Rd, K`.
    fn subi(rd: u16, k: u16) -> u16 {
        0x5000 | ((k & 0xF0) << 4) | (((rd - 16) & 0xF) << 4) | (k & 0x0F)
    }
    /// Two-register forms with the `rd dddd rrrr` split.
    fn rr(op: u16, d: u16, r: u16) -> u16 {
        op | ((d & 0x1F) << 4) | (r & 0xF) | ((r & 0x10) << 5)
    }
    /// Single-register forms in the `1001 010d dddd ....` block.
    fn rd(op: u16, d: u16) -> u16 {
        op | ((d & 0x1F) << 4)
    }
    /// `BRBS s, +1` / `-1` (bit set branches); `BRBC` is the `f400` twin.
    fn brbs(flag: u16, k: i16) -> u16 {
        let k = k as u16 & 0x7F; // 7-bit signed word offset
        0xF000 | ((k & 0x3F) << 3) | ((k >> 5 & 1) << 9) | (flag & 7)
    }
    const Z_FLAG: u16 = 1;

    const ADD: u16 = 0x0C00;
    const ADC: u16 = 0x1C00;
    const CP: u16 = 0x1400;
    const CPC: u16 = 0x0400;
    const CPSE: u16 = 0x1000;
    const MOV: u16 = 0x2C00;
    const EOR: u16 = 0x2400;
    const OR: u16 = 0x2800;
    const INC: u16 = 0x9403;
    const DEC: u16 = 0x940A;
    const LSR: u16 = 0x9406;
    const ROR: u16 = 0x9407;
    const ROL: u16 = 0x940F;
    const COM: u16 = 0x9400;
    const NEG: u16 = 0x9401;
    const SWAP: u16 = 0x9402;
    const ASR: u16 = 0x9405;
    const SEI: u16 = 0x9478;
    const RET: u16 = 0x9508;
    const RETI: u16 = 0x9518;
    const LDS: u16 = 0x9000;
    const STS: u16 = 0x9200;
    const PUSH: u16 = 0x920F;
    const POP: u16 = 0x900F;

    #[test]
    fn reset_leaves_the_stack_at_the_top_of_sram() {
        let mut avr = Avr::new();
        avr.data[0x200] = 7;
        avr.reset_cpu();
        assert_eq!(avr.sp(), SP_RESET);
        assert_eq!(avr.pc, 0);
        assert_eq!(avr.cycles, 0);
        assert_eq!(avr.read_data(0x200), 0, "the data space clears too");
    }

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
    fn eor_sets_parity_overflow() {
        // 0xFF ^ 0x0F = 0xF0: N = 1, and V is the odd parity of the result —
        // four bits are set, so V = 0 and S = N.
        let mut avr = prog(&[ldi(16, 0xFF), ldi(17, 0x0F), rr(EOR, 16, 17)]);
        avr.run(3);
        assert_eq!(avr.reg(16), 0xF0);
        // 0xF0: N = 1, even parity -> V = 0, S = N^V = 1, C cleared.
        assert_eq!(avr.sreg() & (F_Z | F_N | F_V | F_C | F_S), F_N | F_S);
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
        // ROL 0x80 with C = 0: out 1, in 0 -> 0x00 with C = 1.
        let mut avr = prog(&[ldi(16, 0x80), rd(ROL, 16)]);
        avr.run(2);
        assert_eq!(avr.reg(16), 0);
        assert!(avr.flag(F_C) && avr.flag(F_Z));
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

    #[test]
    fn ldd_uses_the_six_bit_displacement() {
        // LDD r16, Z+6: 10q0 qq0d dddd 0qqq with q5 = bit 13... build the
        // word and read a byte six past Z.
        let q: u16 = 6;
        let ldd = 0x8000u16
            | ((q & 0x20) << 8)
            | ((q & 0x18) << 7)
            | (16 << 4)
            | (q & 0x07);
        let mut avr = prog(&[ldd]);
        avr.set_reg16(30, 0x0100);
        avr.write_data(0x0106, 77);
        avr.run(2);
        assert_eq!(avr.reg(16), 77);
        assert_eq!(avr.reg16(30), 0x0100, "LDD leaves the pointer alone");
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
        let mut avr = prog(&[
            ldi(16, 0x5A),
            rd(PUSH, 16),
            ldi(16, 0),
            rd(POP, 17),
        ]);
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
        let mut avr = prog(&[ldi(16, 0), rr(OR, 16, 16), brbs(Z_FLAG, 1), ldi(17, 9), ldi(17, 5)]);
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
        let mut avr = prog(&[0x2C00 /* mov r0,r0 doesn't set flags */, ldi(16, 0), rr(OR, 16, 16), brbs(Z_FLAG, -1)]);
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
    fn in_out_move_io_bytes() {
        // OUT PORTD, r16 ; IN r17, PORTD.
        let out = 0xB800u16 | (16 << 4) | 0x0B;
        let inp = 0xB000u16 | (17 << 4) | 0x0B;
        let mut avr = prog(&[ldi(16, 0x5A), out, ldi(17, 0), inp]);
        avr.run(4);
        assert_eq!(avr.read_data(DATA_PORT[2]), 0x5A);
        assert_eq!(avr.reg(17), 0x5A);
    }

    #[test]
    fn sbi_cbi_touch_single_io_bits() {
        let sbi = 0x9A00u16 | (0x0B << 3); // PORTD bit 0
        let cbi = 0x9800u16 | (0x0B << 3) | 1; // PORTD bit 1
        let mut avr = prog(&[sbi, cbi]);
        avr.write_data(DATA_PORT[2], 0b0010);
        avr.run(2);
        assert_eq!(avr.read_data(DATA_PORT[2]), 0b0001);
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
    fn pinx_writes_are_ignored_but_port_writes_stick() {
        let mut avr = Avr::new();
        avr.reset_cpu();
        avr.write_data(DATA_PIN[2], 0b1010);
        assert_eq!(avr.read_data(DATA_PIN[2]), 0);
        avr.write_data(DATA_PORT[2], 0b1010);
        assert_eq!(avr.read_data(DATA_PORT[2]), 0b1010);
    }

    #[test]
    fn interrupts_need_the_enable_flag_and_reach_their_vector() {
        let mut avr = prog(&[SEI, 0xCFFF]); // sei, then rjmp .-1 forever
        avr.run(1);
        assert!(avr.flag(F_I));
        avr.irq_raise(2); // INT1 pending
        avr.run(4); // taken before the next instruction fetch
        assert_eq!(avr.pc, 4, "INT1 (vector 2) -> word 2 * 2");
        assert!(!avr.flag(F_I), "taking an interrupt clears I");
        assert_eq!(avr.sp(), SP_RESET - 2, "the return address was pushed");
        // With I clear, pending lines wait and the (erased-flash) nops run.
        avr.irq_raise(3);
        avr.run(4);
        assert_eq!(avr.pc, 8, "four nops executed while I was clear");
        assert_eq!(avr.irq_pending() & (1 << 3), 1 << 3, "the line stays pending");
        // RETI re-enables and returns into the loop.
        avr.flash[8] = RETI;
        avr.run(4);
        assert!(avr.flag(F_I), "RETI re-enabled interrupts");
        assert_eq!(avr.pc, 1, "returned into the rjmp loop");
        // Stop looping, then let the still-pending line vector.
        avr.flash[1] = 0x0000;
        avr.run(4); // taken immediately: I is enabled again
        assert_eq!(avr.pc, 6, "vector 3 -> word 6");
        assert_eq!(avr.irq_pending(), 0, "the line was cleared when taken");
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

    // ---- HEX + base64 ------------------------------------------------------

    /// Build an Intel HEX record line with its checksum appended.
    fn hexline(body: &str) -> String {
        let mut sum = 0u32;
        let b = body.as_bytes();
        let mut i = 0;
        while i < b.len() {
            sum += u32::from_str_radix(&body[i..i + 2], 16).unwrap();
            i += 2;
        }
        format!(":{body}{:02X}", (!sum + 1) & 0xFF)
    }

    #[test]
    fn hex_loader_handles_a_two_record_file() {
        let hex = format!(
            "{}\n{}\n{}\n",
            hexline("100000000C9434000C9446000C9448000C944A00"),
            hexline("08007E000C9400000C940000"),
            hexline("00000001")
        );
        let img = parse_hex(&hex).expect("parses");
        assert_eq!(img.start, 0);
        assert_eq!(img.bytes[0..6], [0x0C, 0x94, 0x34, 0x00, 0x0C, 0x94]);
        assert_eq!(img.bytes[0x40], 0xFF, "the gap is erased flash");
        assert_eq!(img.bytes[0x7E], 0x0C);
        assert_eq!(img.bytes.len(), 0x86);
    }

    #[test]
    fn hex_loader_skips_the_record_after_end_of_file() {
        let hex = format!(
            "{}\n{}\n{}\n",
            hexline("020000000C94"),
            hexline("00000001"),
            hexline("020010000C94")
        );
        let img = parse_hex(&hex).expect("parses");
        assert_eq!(img.bytes, vec![0x0C, 0x94], "data after EOF is ignored");
    }

    #[test]
    fn a_file_with_no_data_records_is_an_empty_image() {
        let img = parse_hex(&format!("{}\n", hexline("00000001"))).expect("parses");
        assert_eq!(img, HexImage::default());
    }

    #[test]
    fn hex_loader_rejects_a_bad_checksum() {
        let hex = ":020000000C9400\n"; // correct checksum is 6A
        assert_eq!(parse_hex(hex), Err(AvrError::BadChecksum(1)));
    }

    #[test]
    fn hex_loader_applies_extended_address_records() {
        // Type 04 selects the 64 Ki bank (zero here, as on a plain sketch
        // hex); type 02 shifts a 16-bit paragraph by four: 0x0E00 << 4.
        let hex = format!(
            "{}\n{}\n{}\n{}\n",
            hexline("020000040000"),
            hexline("020000020E00"),
            hexline("0f000000112233445566778899AABBCCDDEEFF"),
            hexline("00000001")
        );
        let img = parse_hex(&hex).expect("parses");
        assert_eq!(img.start, 0xE000);
        assert_eq!(img.bytes.len(), 15);
        assert_eq!(img.bytes[0], 0x11);
        assert_eq!(img.bytes[14], 0xFF);
    }

    #[test]
    fn hex_loader_flags_records_beyond_the_flash() {
        let hex = format!(
            "{}\n{}\n{}\n",
            hexline("020000040002"), // linear base 0x20000, past 64 Ki
            hexline("0f000000112233445566778899AABBCCDDEEFF"),
            hexline("00000001")
        );
        assert!(matches!(parse_hex(&hex), Err(AvrError::OutOfFlash(..))));
    }

    #[test]
    fn load_image_writes_words_little_endian() {
        let mut avr = Avr::new();
        load_image(
            &mut avr,
            &HexImage {
                start: 2,
                bytes: vec![0x34, 0x12, 0x78, 0x56],
            },
        );
        assert_eq!(avr.fetch_word(1), 0x1234);
        assert_eq!(avr.fetch_word(2), 0x5678);
    }

    #[test]
    fn load_program_erases_before_writing() {
        let mut avr = Avr::new();
        avr.load_program(&HexImage {
            start: 0,
            bytes: vec![0x11, 0x22, 0x33, 0x44],
        });
        assert_eq!(avr.fetch_word(0), 0x2211);
        avr.load_program(&HexImage {
            start: 0,
            bytes: vec![0x99],
        });
        assert_eq!(avr.fetch_word(1), 0xFFFF, "the old 0x4433 is gone");
    }

    #[test]
    fn base64_round_trips_every_byte_value() {
        let all: Vec<u8> = (0..=255u8).collect();
        assert_eq!(b64_decode(&b64_encode(&all)).unwrap(), all);
        assert_eq!(b64_encode(b"Man"), "TWFu");
        assert_eq!(b64_encode(b"Ma"), "TWE=");
        assert_eq!(b64_encode(b"M"), "TQ==");
        assert_eq!(b64_encode(&[]), "");
        assert_eq!(b64_decode("TWFu"), Some(b"Man".to_vec()));
        assert_eq!(b64_decode("TWE="), Some(b"Ma".to_vec()));
        assert_eq!(b64_decode("TQ=="), Some(b"M".to_vec()));
        assert_eq!(b64_decode(""), Some(vec![]));
        assert_eq!(b64_decode("T!Fu"), None);
    }

    #[test]
    fn base64_output_survives_the_circuit_file_tokenizer() {
        // Every byte value appears, so every 6-bit group value appears:
        // nothing in the output may be a delimiter of `" +\t\n\r\f"`.
        let all: Vec<u8> = (0..=255u8).collect();
        let enc = b64_encode(&all);
        assert!(!enc.contains([' ', '+', '\t', '\n', '\r', '\x0C']), "{enc}");
        // Bytes that land on indexes 62/63: the encoder emits `-`/`_`, and
        // both alphabets decode (hand-pasted standard tokens still load).
        assert_eq!(b64_encode(&[0xFF, 0xBF]), "_78=");
        assert_eq!(b64_decode("_78="), Some(vec![0xFF, 0xBF]));
        assert_eq!(b64_decode("/78="), Some(vec![0xFF, 0xBF]));
    }
}

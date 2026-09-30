// SPDX-License-Identifier: GPL-2.0-or-later
//! The ARMv6-M Thumb instruction set: every 16-bit encoding and the 32-bit
//! `BL`, `MSR`, `MRS`, `DMB`/`DSB`/`ISB` and `UDF.W` (ARM DDI 0419E chapter
//! A6; decode tables A5.2 and A5.3). Anything else is UNDEFINED and raises
//! HardFault, as does a misaligned or unanswered access.
//!
//! Cycle counts follow the Cortex-M0+ TRM §3.3 (with the RP2040's
//! single-cycle multiplier). Loads and stores all count two cycles; the M0+
//! does single-cycle I/O port accesses, which this model does not
//! distinguish.

use super::{Bus, BusFault, Core, Wait, Width};

/// Add with carry (A2.2.1 AddWithCarry): result, carry out, overflow.
#[inline]
fn add_with_carry(x: u32, y: u32, carry: bool) -> (u32, bool, bool) {
    let wide = u64::from(x) + u64::from(y) + u64::from(carry);
    let result = wide as u32;
    let c = wide >> 32 != 0;
    let v = ((x ^ result) & (y ^ result)) >> 31 != 0;
    (result, c, v)
}

enum Flow {
    /// Fall through to the next instruction.
    Next(u32),
    /// The instruction set the PC itself.
    Jumped(u32),
    /// A memory access faulted.
    Fault,
}

impl Core {
    #[inline]
    fn set_nz(&mut self, v: u32) {
        self.n = v >> 31 != 0;
        self.z = v == 0;
    }

    fn condition(&self, cond: u32) -> bool {
        match cond {
            0x0 => self.z,
            0x1 => !self.z,
            0x2 => self.c,
            0x3 => !self.c,
            0x4 => self.n,
            0x5 => !self.n,
            0x6 => self.v,
            0x7 => !self.v,
            0x8 => self.c && !self.z,
            0x9 => !self.c || self.z,
            0xA => self.n == self.v,
            0xB => self.n != self.v,
            0xC => !self.z && self.n == self.v,
            0xD => self.z || self.n != self.v,
            _ => true,
        }
    }

    /// A register as an instruction reads it: the PC reads as the
    /// instruction's address plus four.
    #[inline]
    fn reg(&self, i: usize, pc: u32) -> u32 {
        if i == 15 {
            pc.wrapping_add(4)
        } else {
            self.r[i]
        }
    }

    /// BXWritePC / LoadWritePC: an exception return in Handler mode when the
    /// value is an EXC_RETURN, otherwise a jump that must stay in Thumb.
    fn bx_write_pc<B: Bus>(&mut self, bus: &mut B, target: u32) -> u32 {
        if self.ipsr != 0 && target >> 28 == 0xF {
            return self.exception_return(bus, target);
        }
        if target & 1 == 0 {
            // Clearing EPSR.T faults on the next instruction (INVSTATE),
            // whose address is the one stacked.
            self.r[15] = target;
            self.take_fault(bus, target);
            return 0;
        }
        self.r[15] = target & !1;
        0
    }

    /// Fetch, decode and execute one instruction. Returns its cycles.
    pub(super) fn execute<B: Bus>(&mut self, bus: &mut B) -> u32 {
        let pc = self.r[15];
        let op = match bus.fetch16(pc) {
            Ok(v) => u32::from(v),
            Err(BusFault) => {
                self.take_fault(bus, pc);
                return 1;
            }
        };
        let flow = if op >> 11 >= 0b11101 {
            let op2 = match bus.fetch16(pc.wrapping_add(2)) {
                Ok(v) => u32::from(v),
                Err(BusFault) => {
                    self.take_fault(bus, pc);
                    return 1;
                }
            };
            self.execute32(bus, pc, op, op2)
        } else {
            self.execute16(bus, pc, op)
        };
        match flow {
            Flow::Next(cycles) => {
                self.r[15] = pc.wrapping_add(if op >> 11 >= 0b11101 { 4 } else { 2 });
                cycles
            }
            Flow::Jumped(cycles) => cycles,
            Flow::Fault => {
                self.take_fault(bus, pc);
                2
            }
        }
    }

    fn undefined<B: Bus>(&mut self, bus: &mut B, pc: u32) -> Flow {
        self.take_fault(bus, pc);
        Flow::Jumped(1)
    }

    fn execute16<B: Bus>(&mut self, bus: &mut B, pc: u32, op: u32) -> Flow {
        let rd = (op & 7) as usize;
        let rn = (op >> 3 & 7) as usize;
        match op >> 12 {
            0b0000 | 0b0001 => {
                let imm5 = op >> 6 & 31;
                let m = self.r[rn];
                match op >> 11 & 3 {
                    0 => {
                        // LSL (immediate); LSL #0 is MOVS and keeps C.
                        let r = if imm5 == 0 {
                            m
                        } else {
                            self.c = m >> (32 - imm5) & 1 != 0;
                            m << imm5
                        };
                        self.r[rd] = r;
                        self.set_nz(r);
                    }
                    1 => {
                        // LSR (immediate); #0 encodes a shift by 32.
                        let r = if imm5 == 0 {
                            self.c = m >> 31 != 0;
                            0
                        } else {
                            self.c = m >> (imm5 - 1) & 1 != 0;
                            m >> imm5
                        };
                        self.r[rd] = r;
                        self.set_nz(r);
                    }
                    2 => {
                        // ASR (immediate); #0 encodes a shift by 32.
                        let r = if imm5 == 0 {
                            self.c = m >> 31 != 0;
                            ((m as i32) >> 31) as u32
                        } else {
                            self.c = m >> (imm5 - 1) & 1 != 0;
                            ((m as i32) >> imm5) as u32
                        };
                        self.r[rd] = r;
                        self.set_nz(r);
                    }
                    _ => {
                        // ADD/SUB (register or 3-bit immediate).
                        let x = self.r[rn];
                        let y = if op & 1 << 10 != 0 {
                            op >> 6 & 7
                        } else {
                            self.r[(op >> 6 & 7) as usize]
                        };
                        let (r, c, v) = if op & 1 << 9 != 0 {
                            add_with_carry(x, !y, true)
                        } else {
                            add_with_carry(x, y, false)
                        };
                        self.r[rd] = r;
                        self.set_nz(r);
                        self.c = c;
                        self.v = v;
                    }
                }
                Flow::Next(1)
            }
            0b0010 | 0b0011 => {
                // MOV/CMP/ADD/SUB (8-bit immediate).
                let d = (op >> 8 & 7) as usize;
                let imm = op & 0xFF;
                match op >> 11 & 3 {
                    0 => {
                        self.r[d] = imm;
                        self.set_nz(imm);
                    }
                    1 => {
                        let (r, c, v) = add_with_carry(self.r[d], !imm, true);
                        self.set_nz(r);
                        self.c = c;
                        self.v = v;
                    }
                    2 => {
                        let (r, c, v) = add_with_carry(self.r[d], imm, false);
                        self.r[d] = r;
                        self.set_nz(r);
                        self.c = c;
                        self.v = v;
                    }
                    _ => {
                        let (r, c, v) = add_with_carry(self.r[d], !imm, true);
                        self.r[d] = r;
                        self.set_nz(r);
                        self.c = c;
                        self.v = v;
                    }
                }
                Flow::Next(1)
            }
            0b0100 => {
                if op & 1 << 11 != 0 {
                    // LDR (literal).
                    let t = (op >> 8 & 7) as usize;
                    let addr = (pc.wrapping_add(4) & !3).wrapping_add((op & 0xFF) << 2);
                    return match self.load(bus, addr, Width::Word) {
                        Ok(v) => {
                            self.r[t] = v;
                            Flow::Next(2)
                        }
                        Err(_) => Flow::Fault,
                    };
                }
                if op & 1 << 10 == 0 {
                    self.data_processing(op >> 6 & 15, rn, rd);
                    return Flow::Next(1);
                }
                self.special_data(bus, pc, op)
            }
            0b0101 => {
                // Load/store (register offset).
                let rm = (op >> 6 & 7) as usize;
                let addr = self.r[rn].wrapping_add(self.r[rm]);
                self.load_store(bus, op >> 9 & 7, addr, rd)
            }
            0b0110 => {
                // STR/LDR (immediate, word).
                let addr = self.r[rn].wrapping_add((op >> 6 & 31) << 2);
                self.load_store(bus, if op & 1 << 11 != 0 { 4 } else { 0 }, addr, rd)
            }
            0b0111 => {
                // STRB/LDRB (immediate).
                let addr = self.r[rn].wrapping_add(op >> 6 & 31);
                self.load_store(bus, if op & 1 << 11 != 0 { 6 } else { 2 }, addr, rd)
            }
            0b1000 => {
                // STRH/LDRH (immediate).
                let addr = self.r[rn].wrapping_add((op >> 6 & 31) << 1);
                self.load_store(bus, if op & 1 << 11 != 0 { 5 } else { 1 }, addr, rd)
            }
            0b1001 => {
                // STR/LDR (SP-relative).
                let t = (op >> 8 & 7) as usize;
                let addr = self.r[13].wrapping_add((op & 0xFF) << 2);
                self.load_store(bus, if op & 1 << 11 != 0 { 4 } else { 0 }, addr, t)
            }
            0b1010 => {
                // ADR / ADD Rd, SP, #imm.
                let d = (op >> 8 & 7) as usize;
                let imm = (op & 0xFF) << 2;
                self.r[d] = if op & 1 << 11 != 0 {
                    self.r[13].wrapping_add(imm)
                } else {
                    (pc.wrapping_add(4) & !3).wrapping_add(imm)
                };
                Flow::Next(1)
            }
            0b1011 => self.miscellaneous(bus, pc, op),
            0b1100 => {
                // STM / LDM (increment after).
                let n = (op >> 8 & 7) as usize;
                let list = op & 0xFF;
                if list == 0 {
                    return self.undefined(bus, pc);
                }
                let count = list.count_ones();
                let mut addr = self.r[n];
                if op & 1 << 11 != 0 {
                    for i in 0..8 {
                        if list & 1 << i != 0 {
                            match self.load(bus, addr, Width::Word) {
                                Ok(v) => self.r[i] = v,
                                Err(_) => return Flow::Fault,
                            }
                            addr = addr.wrapping_add(4);
                        }
                    }
                    if list & 1 << n == 0 {
                        self.r[n] = addr;
                    }
                } else {
                    for i in 0..8 {
                        if list & 1 << i != 0 {
                            let v = self.r[i];
                            if self.store(bus, addr, Width::Word, v).is_err() {
                                return Flow::Fault;
                            }
                            addr = addr.wrapping_add(4);
                        }
                    }
                    self.r[n] = addr;
                }
                Flow::Next(1 + count)
            }
            0b1101 => {
                let cond = op >> 8 & 15;
                match cond {
                    0xE => self.undefined(bus, pc), // UDF
                    0xF => {
                        self.supervisor_call(bus, pc, pc.wrapping_add(2));
                        Flow::Jumped(1)
                    }
                    _ if self.condition(cond) => {
                        let off = ((op & 0xFF) as i8 as i32) << 1;
                        self.r[15] = pc.wrapping_add(4).wrapping_add(off as u32);
                        Flow::Jumped(2)
                    }
                    _ => Flow::Next(1),
                }
            }
            0b1110 => {
                // B (unconditional); 11101 is a 32-bit prefix, handled above.
                let off = (((op & 0x7FF) << 21) as i32) >> 20;
                self.r[15] = pc.wrapping_add(4).wrapping_add(off as u32);
                Flow::Jumped(2)
            }
            _ => self.undefined(bus, pc),
        }
    }

    /// Data processing (register), A5.2.2: `Rdn op= Rm`.
    fn data_processing(&mut self, opc: u32, rm: usize, rdn: usize) {
        let a = self.r[rdn];
        let m = self.r[rm];
        match opc {
            0x0 => {
                let r = a & m;
                self.r[rdn] = r;
                self.set_nz(r);
            }
            0x1 => {
                let r = a ^ m;
                self.r[rdn] = r;
                self.set_nz(r);
            }
            0x2 => {
                // LSL (register): shift by the bottom byte of Rm.
                let s = m & 0xFF;
                let r = match s {
                    0 => a,
                    1..=31 => {
                        self.c = a >> (32 - s) & 1 != 0;
                        a << s
                    }
                    32 => {
                        self.c = a & 1 != 0;
                        0
                    }
                    _ => {
                        self.c = false;
                        0
                    }
                };
                self.r[rdn] = r;
                self.set_nz(r);
            }
            0x3 => {
                let s = m & 0xFF;
                let r = match s {
                    0 => a,
                    1..=31 => {
                        self.c = a >> (s - 1) & 1 != 0;
                        a >> s
                    }
                    32 => {
                        self.c = a >> 31 != 0;
                        0
                    }
                    _ => {
                        self.c = false;
                        0
                    }
                };
                self.r[rdn] = r;
                self.set_nz(r);
            }
            0x4 => {
                let s = m & 0xFF;
                let r = match s {
                    0 => a,
                    1..=31 => {
                        self.c = a >> (s - 1) & 1 != 0;
                        ((a as i32) >> s) as u32
                    }
                    _ => {
                        self.c = a >> 31 != 0;
                        ((a as i32) >> 31) as u32
                    }
                };
                self.r[rdn] = r;
                self.set_nz(r);
            }
            0x5 => {
                let (r, c, v) = add_with_carry(a, m, self.c);
                self.r[rdn] = r;
                self.set_nz(r);
                self.c = c;
                self.v = v;
            }
            0x6 => {
                let (r, c, v) = add_with_carry(a, !m, self.c);
                self.r[rdn] = r;
                self.set_nz(r);
                self.c = c;
                self.v = v;
            }
            0x7 => {
                // ROR (register): C is the result's top bit unless the
                // amount is zero.
                let s = m & 0xFF;
                let r = if s == 0 {
                    a
                } else {
                    let r = a.rotate_right(s & 31);
                    self.c = r >> 31 != 0;
                    r
                };
                self.r[rdn] = r;
                self.set_nz(r);
            }
            0x8 => self.set_nz(a & m),
            0x9 => {
                // RSB Rd, Rn, #0 (NEG): Rd = 0 - Rn, Rn in the Rm field.
                let (r, c, v) = add_with_carry(!m, 0, true);
                self.r[rdn] = r;
                self.set_nz(r);
                self.c = c;
                self.v = v;
            }
            0xA => {
                let (r, c, v) = add_with_carry(a, !m, true);
                self.set_nz(r);
                self.c = c;
                self.v = v;
            }
            0xB => {
                let (r, c, v) = add_with_carry(a, m, false);
                self.set_nz(r);
                self.c = c;
                self.v = v;
            }
            0xC => {
                let r = a | m;
                self.r[rdn] = r;
                self.set_nz(r);
            }
            0xD => {
                // MULS sets N and Z only.
                let r = a.wrapping_mul(m);
                self.r[rdn] = r;
                self.set_nz(r);
            }
            0xE => {
                let r = a & !m;
                self.r[rdn] = r;
                self.set_nz(r);
            }
            _ => {
                let r = !m;
                self.r[rdn] = r;
                self.set_nz(r);
            }
        }
    }

    /// Special data instructions and branch and exchange, A5.2.3.
    fn special_data<B: Bus>(&mut self, bus: &mut B, pc: u32, op: u32) -> Flow {
        let rm = (op >> 3 & 15) as usize;
        let rdn = ((op >> 4 & 8) | (op & 7)) as usize;
        match op >> 8 & 3 {
            0 => {
                // ADD (register), no flags; to the PC it is a branch.
                let r = self.reg(rdn, pc).wrapping_add(self.reg(rm, pc));
                if rdn == 15 {
                    self.r[15] = r & !1;
                    return Flow::Jumped(2);
                }
                self.r[rdn] = if rdn == 13 { r & !3 } else { r };
                Flow::Next(1)
            }
            1 => {
                let (r, c, v) = add_with_carry(self.reg(rdn, pc), !self.reg(rm, pc), true);
                self.set_nz(r);
                self.c = c;
                self.v = v;
                Flow::Next(1)
            }
            2 => {
                let r = self.reg(rm, pc);
                if rdn == 15 {
                    self.r[15] = r & !1;
                    return Flow::Jumped(2);
                }
                self.r[rdn] = if rdn == 13 { r & !3 } else { r };
                Flow::Next(1)
            }
            _ => {
                // BX / BLX (register).
                let target = self.reg(rm, pc);
                if op & 1 << 7 != 0 {
                    self.r[14] = pc.wrapping_add(2) | 1;
                }
                let extra = self.bx_write_pc(bus, target);
                Flow::Jumped(2 + extra)
            }
        }
    }

    /// Loads and stores by the register-offset `opB` numbering: 0 STR, 1
    /// STRH, 2 STRB, 3 LDRSB, 4 LDR, 5 LDRH, 6 LDRB, 7 LDRSH.
    fn load_store<B: Bus>(&mut self, bus: &mut B, kind: u32, addr: u32, t: usize) -> Flow {
        let ok = match kind {
            0 => self.store(bus, addr, Width::Word, self.r[t]).is_ok(),
            1 => self
                .store(bus, addr, Width::Half, self.r[t] & 0xFFFF)
                .is_ok(),
            2 => self.store(bus, addr, Width::Byte, self.r[t] & 0xFF).is_ok(),
            _ => {
                let (width, signed) = match kind {
                    3 => (Width::Byte, true),
                    4 => (Width::Word, false),
                    5 => (Width::Half, false),
                    6 => (Width::Byte, false),
                    _ => (Width::Half, true),
                };
                match self.load(bus, addr, width) {
                    Ok(v) => {
                        self.r[t] = match (width, signed) {
                            (Width::Byte, true) => v as u8 as i8 as i32 as u32,
                            (Width::Half, true) => v as u16 as i16 as i32 as u32,
                            _ => v,
                        };
                        true
                    }
                    Err(_) => false,
                }
            }
        };
        if ok {
            Flow::Next(2)
        } else {
            Flow::Fault
        }
    }

    /// Miscellaneous 16-bit instructions, A5.2.5.
    fn miscellaneous<B: Bus>(&mut self, bus: &mut B, pc: u32, op: u32) -> Flow {
        let rd = (op & 7) as usize;
        let rm = (op >> 3 & 7) as usize;
        match op >> 5 & 0x7F {
            0b000_0000..=0b000_0111 => {
                // ADD/SUB SP, SP, #imm7 * 4.
                let imm = (op & 0x7F) << 2;
                self.r[13] = if op & 1 << 7 != 0 {
                    self.r[13].wrapping_sub(imm)
                } else {
                    self.r[13].wrapping_add(imm)
                };
                Flow::Next(1)
            }
            0b001_0000..=0b001_0111 => {
                let m = self.r[rm];
                self.r[rd] = match op >> 6 & 3 {
                    0 => m as u16 as i16 as i32 as u32,
                    1 => m as u8 as i8 as i32 as u32,
                    2 => m & 0xFFFF,
                    _ => m & 0xFF,
                };
                Flow::Next(1)
            }
            0b010_0000..=0b010_1111 => {
                // PUSH {list, LR?}.
                let list = (op & 0xFF) | (op >> 8 & 1) << 14;
                if list == 0 {
                    return self.undefined(bus, pc);
                }
                let count = list.count_ones();
                let base = self.r[13].wrapping_sub(4 * count);
                let mut addr = base;
                for i in 0..15 {
                    if list & 1 << i != 0 {
                        let v = self.r[i];
                        if self.store(bus, addr, Width::Word, v).is_err() {
                            return Flow::Fault;
                        }
                        addr = addr.wrapping_add(4);
                    }
                }
                self.r[13] = base;
                Flow::Next(1 + count)
            }
            0b011_0011 if op & 0xF == 0b0010 => {
                // CPS: CPSID i sets PRIMASK, CPSIE i clears it.
                self.primask = op & 1 << 4 != 0;
                Flow::Next(1)
            }
            0b101_0000..=0b101_0111 => {
                let m = self.r[rm];
                self.r[rd] = match op >> 6 & 3 {
                    0 => m.swap_bytes(),
                    1 => (m & 0xFF00_FF00) >> 8 | (m & 0x00FF_00FF) << 8,
                    3 => (m as u16).swap_bytes() as i16 as i32 as u32,
                    _ => return self.undefined(bus, pc),
                };
                Flow::Next(1)
            }
            0b110_0000..=0b110_1111 => {
                // POP {list, PC?}.
                let list = (op & 0xFF) | (op >> 8 & 1) << 15;
                if list == 0 {
                    return self.undefined(bus, pc);
                }
                let count = list.count_ones();
                let mut addr = self.r[13];
                let mut new_pc = None;
                for i in 0..16 {
                    if list & 1 << i != 0 {
                        let v = match self.load(bus, addr, Width::Word) {
                            Ok(v) => v,
                            Err(_) => return Flow::Fault,
                        };
                        if i == 15 {
                            new_pc = Some(v);
                        } else {
                            self.r[i] = v;
                        }
                        addr = addr.wrapping_add(4);
                    }
                }
                self.r[13] = addr;
                match new_pc {
                    Some(target) => {
                        let extra = self.bx_write_pc(bus, target);
                        Flow::Jumped(3 + count + extra)
                    }
                    None => Flow::Next(1 + count),
                }
            }
            0b111_0000..=0b111_0111 => {
                // BKPT: with no debugger attached it escalates to HardFault.
                self.undefined(bus, pc)
            }
            0b111_1000..=0b111_1111 if op & 0xF == 0 => {
                // Hints: NOP, YIELD, WFE, WFI, SEV (others execute as NOP).
                match op >> 4 & 0xF {
                    2 => {
                        if self.event {
                            self.event = false;
                        } else {
                            self.wait = Wait::Event;
                        }
                        Flow::Next(2)
                    }
                    3 => {
                        self.wait = Wait::Interrupt;
                        Flow::Next(2)
                    }
                    4 => {
                        self.event = true;
                        Flow::Next(1)
                    }
                    _ => Flow::Next(1),
                }
            }
            _ => self.undefined(bus, pc),
        }
    }

    /// The 32-bit instructions ARMv6-M has (A5.3).
    fn execute32<B: Bus>(&mut self, bus: &mut B, pc: u32, op1: u32, op2: u32) -> Flow {
        if op1 >> 11 != 0b11110 || op2 & 0x8000 == 0 {
            return self.undefined(bus, pc);
        }
        if op2 & 0x5000 == 0x5000 {
            // BL: imm32 = SignExtend(S:I1:I2:imm10:imm11:'0'), I1 = NOT(J1
            // XOR S), I2 = NOT(J2 XOR S).
            let s = op1 >> 10 & 1;
            let j1 = op2 >> 13 & 1;
            let j2 = op2 >> 11 & 1;
            let i1 = !(j1 ^ s) & 1;
            let i2 = !(j2 ^ s) & 1;
            let imm = s << 24 | i1 << 23 | i2 << 22 | (op1 & 0x3FF) << 12 | (op2 & 0x7FF) << 1;
            let off = ((imm << 7) as i32) >> 7;
            self.r[14] = pc.wrapping_add(4) | 1;
            self.r[15] = pc.wrapping_add(4).wrapping_add(off as u32);
            return Flow::Jumped(3);
        }
        if op2 & 0x5000 != 0 {
            // op2 = 0x2xxx with bit 12 clear: UDF.W and the undefined space.
            return self.undefined(bus, pc);
        }
        match op1 & 0xFFF0 {
            0xF380 if op2 & 0xFF00 == 0x8800 => {
                // MSR spec_reg, Rn.
                let v = self.r[(op1 & 15) as usize];
                self.msr(op2 & 0xFF, v);
                Flow::Next(3)
            }
            0xF3B0 if op1 == 0xF3BF && op2 & 0xFF80 == 0x8F00 => {
                // DSB (0x4x), DMB (0x5x), ISB (0x6x): no reordering here.
                match op2 >> 4 & 0xF {
                    4..=6 => Flow::Next(3),
                    _ => self.undefined(bus, pc),
                }
            }
            0xF3E0 if op1 == 0xF3EF && op2 & 0xF000 == 0x8000 => {
                let d = (op2 >> 8 & 15) as usize;
                let v = self.mrs(op2 & 0xFF);
                self.r[d] = v;
                Flow::Next(3)
            }
            _ => self.undefined(bus, pc),
        }
    }

    /// MRS: the special registers by SYSm (B5.2.2).
    fn mrs(&self, sysm: u32) -> u32 {
        match sysm {
            0..=7 => {
                let mut v = 0;
                if sysm & 1 != 0 {
                    v |= self.ipsr;
                }
                if sysm & 4 == 0 {
                    v |= self.apsr();
                }
                v
            }
            8 => self.msp(),
            9 => self.psp(),
            16 => self.primask as u32,
            20 => (self.spsel as u32) << 1 | self.npriv as u32,
            _ => 0,
        }
    }

    /// MSR: APSR's flags, the stack pointers, PRIMASK, CONTROL.
    fn msr(&mut self, sysm: u32, v: u32) {
        match sysm {
            0..=3 => self.set_apsr(v),
            8 => self.set_msp(v),
            9 => self.set_psp(v),
            16 => self.primask = v & 1 != 0,
            20 => {
                self.npriv = v & 1 != 0;
                // SPSEL can only be changed in Thread mode.
                if self.ipsr == 0 {
                    self.set_mode(0, v & 2 != 0);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::exception::EXC_HARDFAULT;
    use super::super::testutil::*;
    use super::super::*;
    use super::*;

    #[test]
    fn add_with_carry_matches_the_pseudocode() {
        assert_eq!(add_with_carry(1, 2, false), (3, false, false));
        assert_eq!(add_with_carry(0xFFFF_FFFF, 1, false), (0, true, false));
        assert_eq!(
            add_with_carry(0x7FFF_FFFF, 1, false),
            (0x8000_0000, false, true)
        );
        // 5 - 5 = 5 + !5 + 1: carry set (no borrow), zero.
        assert_eq!(add_with_carry(5, !5, true), (0, true, false));
        // 0 - 1: borrow, so C clear.
        assert_eq!(add_with_carry(0, !1, true), (0xFFFF_FFFF, false, false));
    }

    /// Flags as a string, "NZCV" with '-' for clear ones.
    fn flags(c: &Core) -> String {
        [(c.n, 'N'), (c.z, 'Z'), (c.c, 'C'), (c.v, 'V')]
            .iter()
            .map(|&(b, ch)| if b { ch } else { '-' })
            .collect()
    }

    /// One instruction with registers preset; returns the core after it.
    fn one(op: u16, regs: &[(usize, u32)]) -> Core {
        run(&[op], regs, 1).0
    }

    #[test]
    fn shifts_by_immediate() {
        // lsls r0, r1, #4 (0x0108): C is the last bit shifted out.
        let c = one(0x0108, &[(1, 0x1800_0001)]);
        assert_eq!(c.r[0], 0x8000_0010);
        assert_eq!(flags(&c), "N-C-");
        // movs r2, r3 (lsls #0, 0x001A): C kept.
        let mut c = thumb(&[0x001A]).0;
        c.c = true;
        c.r[3] = 0;
        let mut ram = thumb(&[0x001A]).1;
        c.step(&mut ram);
        assert_eq!(flags(&c), "-ZC-");
        // lsrs r0, r1, #1 (0x0848).
        let c = one(0x0848, &[(1, 3)]);
        assert_eq!((c.r[0], flags(&c)), (1, "--C-".into()));
        // lsrs r0, r1, #32 (0x0808): zero, C = bit 31.
        let c = one(0x0808, &[(1, 0x8000_0000)]);
        assert_eq!((c.r[0], flags(&c)), (0, "-ZC-".into()));
        // asrs r0, r1, #1 (0x1048).
        let c = one(0x1048, &[(1, 0x8000_0002)]);
        assert_eq!((c.r[0], flags(&c)), (0xC000_0001, "N---".into()));
        // asrs r0, r1, #32 (0x1008).
        let c = one(0x1008, &[(1, 0x8000_0000)]);
        assert_eq!((c.r[0], flags(&c)), (0xFFFF_FFFF, "N-C-".into()));
    }

    #[test]
    fn add_and_subtract_register_and_immediate() {
        // adds r0, r1, r2 (0x1888): 0x7FFFFFFF + 1 overflows.
        let c = one(0x1888, &[(1, 0x7FFF_FFFF), (2, 1)]);
        assert_eq!((c.r[0], flags(&c)), (0x8000_0000, "N--V".into()));
        // subs r0, r1, r2 (0x1A88): 3 - 5, borrow clears C.
        let c = one(0x1A88, &[(1, 3), (2, 5)]);
        assert_eq!((c.r[0], flags(&c)), (0xFFFF_FFFE, "N---".into()));
        // adds r0, r1, #7 (0x1DC8).
        let c = one(0x1DC8, &[(1, 0xFFFF_FFF9)]);
        assert_eq!((c.r[0], flags(&c)), (0, "-ZC-".into()));
        // subs r0, r1, #1 (0x1E48): 1 - 1 = 0, no borrow.
        let c = one(0x1E48, &[(1, 1)]);
        assert_eq!((c.r[0], flags(&c)), (0, "-ZC-".into()));
        // movs r3, #200 (0x23C8); cmp r3, #200 (0x2BC8); adds r3, #255
        // (0x33FF); subs r3, #1 (0x3B01).
        let (c, _) = run(&[0x23C8, 0x2BC8], &[], 2);
        assert_eq!((c.r[3], flags(&c)), (200, "-ZC-".into()));
        let (c, _) = run(&[0x23C8, 0x33FF, 0x3B01], &[], 3);
        assert_eq!((c.r[3], flags(&c)), (454, "--C-".into()));
    }

    #[test]
    fn data_processing_register_forms() {
        let r = |op: u16, a: u32, b: u32| {
            let c = one(op, &[(0, a), (1, b)]);
            (c.r[0], flags(&c))
        };
        assert_eq!(r(0x4008, 0xF0F0, 0x0FF0), (0x00F0, "----".into())); // ands
        assert_eq!(r(0x4048, 0xFFFF_0000, 0xFFFF_FFFF), (0xFFFF, "----".into())); // eors
                                                                                  // lsls r0, r1 (0x4088) by register: 32 gives 0 with C = bit 0;
                                                                                  // more than 32 clears C; only the bottom byte of Rm counts.
        assert_eq!(r(0x4088, 3, 32), (0, "-ZC-".into()));
        assert_eq!(r(0x4088, 3, 33), (0, "-Z--".into()));
        assert_eq!(r(0x4088, 3, 0x101), (6, "----".into()));
        assert_eq!(r(0x40C8, 0x8000_0000, 32), (0, "-ZC-".into())); // lsrs
        assert_eq!(r(0x40C8, 0x8000_0000, 31), (1, "----".into()));
        assert_eq!(r(0x4108, 0x8000_0000, 200), (0xFFFF_FFFF, "N-C-".into())); // asrs
        assert_eq!(r(0x41C8, 0x0000_0001, 1), (0x8000_0000, "N-C-".into())); // rors
        assert_eq!(r(0x41C8, 0x8000_0001, 32), (0x8000_0001, "N-C-".into()));
        assert_eq!(r(0x4208, 0xF0, 0x0F).1, "-Z--"); // tst
        assert_eq!(r(0x4248, 0, 1), (0xFFFF_FFFF, "N---".into())); // negs r0, r1
        assert_eq!(r(0x4248, 0, 0), (0, "-ZC-".into()));
        assert_eq!(r(0x4288, 5, 5).1, "-ZC-"); // cmp
        assert_eq!(r(0x42C8, 1, 0xFFFF_FFFF).1, "-ZC-"); // cmn
        assert_eq!(r(0x4308, 0xF0, 0x0F), (0xFF, "----".into())); // orrs
        assert_eq!(r(0x4348, 0x10000, 0x10000), (0, "-Z--".into())); // muls
        assert_eq!(r(0x4348, 7, 0xFFFF_FFFF), (0xFFFF_FFF9, "N---".into()));
        assert_eq!(r(0x4388, 0xFF, 0x0F), (0xF0, "----".into())); // bics
        assert_eq!(r(0x43C8, 0, 0), (0xFFFF_FFFF, "N---".into())); // mvns
    }

    #[test]
    fn add_with_and_subtract_with_carry_use_c() {
        // adcs r0, r1 (0x4148) with C set: 1 + 1 + 1.
        let (mut c, mut ram) = thumb(&[0x4148]);
        c.r[0] = 1;
        c.r[1] = 1;
        c.c = true;
        c.step(&mut ram);
        assert_eq!(c.r[0], 3);
        // sbcs r0, r1 (0x4188) with C clear: 5 - 3 - 1.
        let (mut c, mut ram) = thumb(&[0x4188]);
        c.r[0] = 5;
        c.r[1] = 3;
        c.step(&mut ram);
        assert_eq!((c.r[0], flags(&c)), (1, "--C-".into()));
    }

    #[test]
    fn high_register_add_mov_cmp() {
        // add r0, r8 (0x4440); add r8, r0 (0x4480); flags untouched.
        let c = one(0x4440, &[(0, 1), (8, 0xFFFF_FFFF)]);
        assert_eq!((c.r[0], flags(&c)), (0, "----".into()));
        let c = one(0x4480, &[(0, 2), (8, 3)]);
        assert_eq!(c.r[8], 5);
        // add sp, r1 (0x448D).
        let c = one(0x448D, &[(1, 0x10)]);
        assert_eq!(c.r[13], STACK_TOP + 0x10);
        // cmp r8, r0 (0x4580).
        let c = one(0x4580, &[(0, 4), (8, 4)]);
        assert_eq!(flags(&c), "-ZC-");
        // mov r8, r0 (0x4680); mov r0, r9 (0x4648); mov sp, r1 (0x468D).
        assert_eq!(one(0x4680, &[(0, 7)]).r[8], 7);
        assert_eq!(one(0x4648, &[(9, 9)]).r[0], 9);
        assert_eq!(one(0x468D, &[(1, 0x2000_1000)]).r[13], 0x2000_1000);
        // mov pc, r1 (0x468F): a branch; bit 0 ignored.
        assert_eq!(one(0x468F, &[(1, CODE + 0x41)]).pc(), CODE + 0x40);
        // add pc, r1 (0x448F): PC reads as CODE + 4.
        assert_eq!(one(0x448F, &[(1, 0x10)]).pc(), CODE + 0x14);
        // mov r0, pc (0x4678) reads the instruction's address + 4.
        assert_eq!(one(0x4678, &[]).r[0], CODE + 4);
    }

    #[test]
    fn bx_blx_and_their_faults() {
        // bx r1 (0x4708).
        let c = one(0x4708, &[(1, CODE + 0x21)]);
        assert_eq!(c.pc(), CODE + 0x20);
        // blx r1 (0x4788): LR is the next instruction with the Thumb bit.
        let c = one(0x4788, &[(1, CODE + 0x21)]);
        assert_eq!((c.pc(), c.r[14]), (CODE + 0x20, CODE + 3));
        // bx to an even address clears EPSR.T: HardFault, stacking the target.
        let (c, ram) = run(&[0x4708], &[(1, CODE + 0x20)], 1);
        assert_eq!(c.ipsr(), EXC_HARDFAULT);
        assert_eq!(ram.get32(c.r[13] + 24), CODE + 0x20);
    }

    #[test]
    fn loads_and_stores() {
        let base = RAM_BASE + 0x1000;
        // str r0, [r1, r2] (0x5088); ldr r0, [r1, r2] (0x5888).
        let (c, ram) = run(&[0x5088], &[(0, 0xDEAD_BEEF), (1, base), (2, 8)], 1);
        assert_eq!(ram.get32(base + 8), 0xDEAD_BEEF);
        assert_eq!(c.pc(), CODE + 2);
        // strh (0x5288) and strb (0x5488) store the low part.
        let (_, ram) = run(&[0x5288, 0x5488], &[(0, 0x1234_5678), (1, base), (2, 0)], 1);
        assert_eq!(ram.get32(base), 0x5678);
        let (_, ram) = run(&[0x5488], &[(0, 0x1234_5678), (1, base), (2, 1)], 1);
        assert_eq!(ram.get32(base), 0x7800);
        // Sign- and zero-extending loads of 0x8081_8283 at base.
        let load = |op: u16, off: u32| {
            let (mut c, mut ram) = thumb(&[op]);
            ram.put32(base, 0x8081_8283);
            c.r[1] = base;
            c.r[2] = off;
            c.step(&mut ram);
            c.r[0]
        };
        assert_eq!(load(0x5688, 0), 0xFFFF_FF83); // ldrsb
        assert_eq!(load(0x5888, 0), 0x8081_8283); // ldr
        assert_eq!(load(0x5A88, 2), 0x8081); // ldrh
        assert_eq!(load(0x5C88, 1), 0x82); // ldrb
        assert_eq!(load(0x5E88, 2), 0xFFFF_8081); // ldrsh
                                                  // Immediate offsets: str r0, [r1, #4] (0x6048); ldr r0, [r1, #124]
                                                  // (0x6FC8); strb r0, [r1, #31] (0x77C8); ldrb r0, [r1, #1] (0x7848);
                                                  // strh r0, [r1, #2] (0x8048); ldrh r0, [r1, #62] (0x8FC8).
        let (_, ram) = run(&[0x6048], &[(0, 5), (1, base)], 1);
        assert_eq!(ram.get32(base + 4), 5);
        let (_, ram) = run(&[0x77C8], &[(0, 0xAB), (1, base)], 1);
        assert_eq!(ram.get32(base + 28), 0xAB00_0000);
        let (_, ram) = run(&[0x8048], &[(0, 0xABCD), (1, base)], 1);
        assert_eq!(ram.get32(base), 0xABCD_0000);
        let (mut c, mut ram) = thumb(&[0x6FC8, 0x7848, 0x8FC8]);
        ram.put32(base + 124, 77);
        ram.put32(base, 0x0000_4400);
        ram.put32(base + 60, 0x1234_0000);
        c.r[1] = base;
        c.step(&mut ram);
        assert_eq!(c.r[0], 77);
        c.step(&mut ram);
        assert_eq!(c.r[0], 0x44);
        c.step(&mut ram);
        assert_eq!(c.r[0], 0x1234);
        // str r0, [sp, #8] (0x9002); ldr r0, [sp, #1020] (0x98FF).
        let (c, ram) = run(&[0x9002], &[(0, 9)], 1);
        assert_eq!(ram.get32(c.r[13] + 8), 9);
        let (mut c, mut ram) = thumb(&[0x98FF]);
        ram.put32(STACK_TOP - 0x1000 + 1020, 42);
        c.r[13] = STACK_TOP - 0x1000;
        c.step(&mut ram);
        assert_eq!(c.r[0], 42);
    }

    #[test]
    fn misaligned_and_unmapped_accesses_fault() {
        // ldr r0, [r1, r2] at an odd address.
        let (c, ram) = run(&[0x5888], &[(1, RAM_BASE + 0x1001), (2, 0)], 1);
        assert_eq!(c.ipsr(), EXC_HARDFAULT);
        assert_eq!(ram.get32(c.r[13] + 24), CODE, "the faulting instruction");
        let (c, _) = run(&[0x5888], &[(1, 0x4000_0000), (2, 0)], 1);
        assert_eq!(c.ipsr(), EXC_HARDFAULT);
    }

    #[test]
    fn pc_relative_and_sp_relative_addresses() {
        // ldr r0, [pc, #8] (0x4802) at CODE + 2: Align(CODE + 6, 4) + 8.
        let (mut c, mut ram) = thumb(&[0xBF00, 0x4802]);
        ram.put32(CODE + 4 + 8, 0x55);
        c.step(&mut ram);
        c.step(&mut ram);
        assert_eq!(c.r[0], 0x55);
        // adr r0, #132 (0xA021) at CODE + 2: Align(CODE + 6, 4) + 132.
        let (c, _) = run(&[0xBF00, 0xA021], &[], 2);
        assert_eq!(c.r[0], CODE + 4 + 132);
        // add r0, sp, #16 (0xA804); add sp, #16 (0xB004); sub sp, #508 (0xB0FF).
        assert_eq!(one(0xA804, &[]).r[0], STACK_TOP + 16);
        assert_eq!(one(0xB004, &[]).r[13], STACK_TOP + 16);
        assert_eq!(one(0xB0FF, &[]).r[13], STACK_TOP - 508);
    }

    #[test]
    fn extends_and_byte_reversal() {
        let x = 0x1234_8081;
        assert_eq!(one(0xB208, &[(1, x)]).r[0], 0xFFFF_8081); // sxth
        assert_eq!(one(0xB248, &[(1, x)]).r[0], 0xFFFF_FF81); // sxtb
        assert_eq!(one(0xB288, &[(1, x)]).r[0], 0x8081); // uxth
        assert_eq!(one(0xB2C8, &[(1, x)]).r[0], 0x81); // uxtb
        assert_eq!(one(0xBA08, &[(1, x)]).r[0], 0x8180_3412); // rev
        assert_eq!(one(0xBA48, &[(1, x)]).r[0], 0x3412_8180); // rev16
        assert_eq!(one(0xBAC8, &[(1, x)]).r[0], 0xFFFF_8180); // revsh
    }

    #[test]
    fn push_and_pop_with_lr_and_pc() {
        // push {r0, r4, lr} (0xB511) then pop {r0, r4, pc} (0xBD11).
        let (mut c, mut ram) = thumb(&[0xB511, 0xBD11]);
        c.r[0] = 10;
        c.r[4] = 40;
        c.r[14] = CODE + 0x31;
        let cycles = c.step(&mut ram);
        assert_eq!(cycles, 4, "1 + 3 registers");
        assert_eq!(c.r[13], STACK_TOP - 12);
        assert_eq!(ram.get32(STACK_TOP - 12), 10, "lowest register lowest");
        assert_eq!(ram.get32(STACK_TOP - 8), 40);
        assert_eq!(ram.get32(STACK_TOP - 4), CODE + 0x31);
        c.r[0] = 0;
        c.r[4] = 0;
        let cycles = c.step(&mut ram);
        assert_eq!(cycles, 6, "3 + 3 registers when the PC is loaded");
        assert_eq!((c.r[0], c.r[4], c.r[13]), (10, 40, STACK_TOP));
        assert_eq!(c.pc(), CODE + 0x30);
    }

    #[test]
    fn stm_and_ldm_write_back_unless_the_base_is_loaded() {
        let base = RAM_BASE + 0x1000;
        // stmia r0!, {r1, r2} (0xC006).
        let (c, ram) = run(&[0xC006], &[(0, base), (1, 11), (2, 22)], 1);
        assert_eq!(
            (ram.get32(base), ram.get32(base + 4), c.r[0]),
            (11, 22, base + 8)
        );
        // ldmia r0!, {r1, r2} (0xC806).
        let (mut c, mut ram) = thumb(&[0xC806, 0xC803]);
        ram.put32(base, 5);
        ram.put32(base + 4, 6);
        c.r[0] = base;
        c.step(&mut ram);
        assert_eq!((c.r[1], c.r[2], c.r[0]), (5, 6, base + 8));
        // ldmia r0, {r0, r1} (0xC803): r0 is loaded, not written back.
        c.r[0] = base;
        c.step(&mut ram);
        assert_eq!((c.r[0], c.r[1]), (5, 6));
    }

    #[test]
    fn conditional_and_unconditional_branches() {
        // beq .+8 (0xD002): taken when Z, 2 cycles; 1 cycle not taken.
        let (mut c, mut ram) = thumb(&[0xD002]);
        c.z = true;
        assert_eq!(c.step(&mut ram), 2);
        assert_eq!(c.pc(), CODE + 8);
        let (mut c, mut ram) = thumb(&[0xD002]);
        assert_eq!(c.step(&mut ram), 1);
        assert_eq!(c.pc(), CODE + 2);
        // bne .-4 (0xD1FC).
        assert_eq!(one(0xD1FC, &[]).pc(), CODE - 4);
        // b .+100 (0xE030) and b .-2044 (0xE400).
        assert_eq!(one(0xE030, &[]).pc(), CODE + 100);
        assert_eq!(one(0xE400, &[]).pc(), CODE + 4 - 2048);
        // Every condition against every flag combination, from the table in
        // A6.3: cond -> predicate over (N, Z, C, V).
        type Pred = fn(bool, bool, bool, bool) -> bool;
        let preds: [Pred; 14] = [
            |_, z, _, _| z,
            |_, z, _, _| !z,
            |_, _, c, _| c,
            |_, _, c, _| !c,
            |n, _, _, _| n,
            |n, _, _, _| !n,
            |_, _, _, v| v,
            |_, _, _, v| !v,
            |_, z, c, _| c && !z,
            |_, z, c, _| !c || z,
            |n, _, _, v| n == v,
            |n, _, _, v| n != v,
            |n, z, _, v| !z && n == v,
            |n, z, _, v| z || n != v,
        ];
        for bits in 0..16 {
            let (n, z, cf, v) = (bits & 8 != 0, bits & 4 != 0, bits & 2 != 0, bits & 1 != 0);
            let mut c = Core::new();
            (c.n, c.z, c.c, c.v) = (n, z, cf, v);
            for (cond, p) in preds.iter().enumerate() {
                assert_eq!(
                    c.condition(cond as u32),
                    p(n, z, cf, v),
                    "cond {cond} {bits:04b}"
                );
            }
        }
    }

    #[test]
    fn bl_links_and_reaches_both_ways() {
        // bl far (0xF001 0xF824) from 0x4000B8 to 0x401104: +0x1048 from PC+4.
        let (c, _) = run(&[0xF001, 0xF824], &[], 1);
        assert_eq!(c.pc(), CODE + 4 + 0x1048);
        assert_eq!(c.r[14], CODE + 5);
        // bl back (0xF7FF 0xFFA0) from 0x4000BC to 0x400000: -0xC0 from PC+4.
        let (mut c, mut ram) = thumb(&[0xBF00, 0xBF00, 0xF7FF, 0xFFA0]);
        c.r[15] = CODE + 4;
        let cycles = c.step(&mut ram);
        assert_eq!(cycles, 3);
        assert_eq!(c.pc(), CODE + 8 - 0xC0);
    }

    #[test]
    fn msr_and_mrs_move_special_registers() {
        // msr primask, r0; msr psp, r2; msr apsr_nzcvq, r4; mrs r0, primask;
        // mrs r2, psp; mrs r4, apsr; mrs r5, ipsr; mrs r6, xpsr.
        let code = [
            0xF380, 0x8810, 0xF382, 0x8809, 0xF384, 0x8800, 0xF3EF, 0x8010, 0xF3EF, 0x8209, 0xF3EF,
            0x8400, 0xF3EF, 0x8505, 0xF3EF, 0x8603,
        ];
        let (mut c, mut ram) = thumb(&code);
        c.r[0] = 1;
        c.r[2] = 0x2000_4003;
        c.r[4] = 0x9000_0000;
        for _ in 0..3 {
            assert_eq!(c.step(&mut ram), 3);
        }
        assert!(c.primask());
        assert_eq!(c.psp(), 0x2000_4000, "SP values are word aligned");
        assert_eq!(flags(&c), "N--V");
        c.r[0] = 0;
        for _ in 0..5 {
            c.step(&mut ram);
        }
        assert_eq!(
            (c.r[0], c.r[2], c.r[4], c.r[5]),
            (1, 0x2000_4000, 0x9000_0000, 0)
        );
        assert_eq!(c.r[6], 0x9000_0000, "xPSR: flags and IPSR; T reads as zero");
    }

    #[test]
    fn control_switches_thread_mode_to_the_process_stack() {
        // msr psp, r2; msr control, r3 (SPSEL); mrs r1, msp; mrs r3, control.
        let code = [
            0xF382, 0x8809, 0xF383, 0x8814, 0xF3EF, 0x8108, 0xF3EF, 0x8314,
        ];
        let (c, _) = run(&code, &[(2, 0x2000_3000), (3, 2)], 4);
        assert_eq!(c.r[13], 0x2000_3000);
        assert_eq!(c.r[1], STACK_TOP);
        assert_eq!(c.r[3], 2);
    }

    #[test]
    fn barriers_hints_and_cps() {
        // dsb, dmb, isb: three cycles each, no effect.
        let (c, _) = run(&[0xF3BF, 0x8F4F, 0xF3BF, 0x8F5F, 0xF3BF, 0x8F6F], &[], 3);
        assert_eq!(c.pc(), CODE + 12);
        // cpsid i (0xB672), cpsie i (0xB662).
        let (c, _) = run(&[0xB672], &[], 1);
        assert!(c.primask());
        let (c, _) = run(&[0xB672, 0xB662], &[], 2);
        assert!(!c.primask());
        // nop (0x46C0 from `nop`, 0xBF00 as the hint), yield (0xBF10).
        let (c, _) = run(&[0x46C0, 0xBF00, 0xBF10], &[], 3);
        assert_eq!(c.pc(), CODE + 6);
        // wfi (0xBF30) parks the core after the instruction.
        let (mut c, mut ram) = thumb(&[0xBF30, 0xBF00]);
        c.step(&mut ram);
        assert_eq!(c.wait, Wait::Interrupt);
        assert_eq!(c.pc(), CODE + 2);
        assert_eq!(c.step(&mut ram), 0, "waiting");
    }

    #[test]
    fn wfe_consumes_an_event_that_sev_set() {
        // sev (0xBF40); wfe (0xBF20); wfe.
        let (mut c, mut ram) = thumb(&[0xBF40, 0xBF20, 0xBF20]);
        c.step(&mut ram);
        c.step(&mut ram);
        assert_eq!(c.wait, Wait::None, "the event was pending");
        c.step(&mut ram);
        assert_eq!(c.wait, Wait::Event);
        c.send_event();
        assert_eq!(c.wait, Wait::None);
    }

    #[test]
    fn svc_enters_its_handler_and_bx_lr_returns() {
        // svc #5 (0xDF05); the handler is `bx lr` (0x4770).
        let (mut c, mut ram) = thumb(&[0xDF05, 0xBF00]);
        ram.put16(handler(EXC_SVCALL), 0x4770);
        c.step(&mut ram);
        assert_eq!(c.ipsr(), EXC_SVCALL);
        assert_eq!(c.pc(), handler(EXC_SVCALL));
        assert_eq!(ram.get32(c.r[13] + 24), CODE + 2, "returns after the SVC");
        c.step(&mut ram);
        assert_eq!(c.ipsr(), 0);
        assert_eq!(c.pc(), CODE + 2);
        assert_eq!(c.r[13], STACK_TOP);
    }

    #[test]
    fn pop_pc_with_exc_return_leaves_the_handler() {
        // PendSV handler: push {r0, r4, lr}; pop {r0, r4, pc}.
        let (mut c, mut ram) = thumb(&[0xBF00, 0xBF00]);
        ram.put16(handler(EXC_PENDSV), 0xB511);
        ram.put16(handler(EXC_PENDSV) + 2, 0xBD11);
        c.exc.pending |= 1 << EXC_PENDSV;
        c.step(&mut ram);
        c.step(&mut ram);
        c.step(&mut ram);
        assert_eq!(c.ipsr(), 0);
        assert_eq!(c.pc(), CODE);
        assert_eq!(c.r[13], STACK_TOP);
    }

    #[test]
    fn udf_and_bkpt_and_unknown_32_bit_encodings_fault() {
        for code in [
            &[0xDE00u16][..],
            &[0xBE00],
            &[0xF7F0, 0xA000],
            &[0xE800, 0x0000],
        ] {
            let (mut c, mut ram) = thumb(code);
            c.step(&mut ram);
            assert_eq!(c.ipsr(), EXC_HARDFAULT, "{code:04x?}");
        }
    }
}

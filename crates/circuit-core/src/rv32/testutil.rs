// SPDX-License-Identifier: GPL-2.0-or-later
//! Instruction builders and a flat RAM bus shared by the module tests.
//!
//! The encoders are spelled out from the operand layouts in the RISC-V
//! Unprivileged ISA specification (20191213): chapter 2 for the base formats,
//! chapter 16 ("C" Standard Extension, v2.0) for the compressed ones. The
//! `builders_match_known_encodings` test anchors them to words an assembler
//! produces, so a misread layout cannot hide behind a decoder that shares it.

use super::*;

/// Where the test RAM starts. Nonzero, so a stray jump to 0 faults.
pub(crate) const RAM_BASE: u32 = 0x4000_0000;
pub(crate) const RAM_SIZE: usize = 0x1_0000;

/// A flat little-endian RAM window; everything outside it faults.
pub(crate) struct Ram {
    pub bytes: Vec<u8>,
}

impl Ram {
    pub fn new() -> Self {
        Ram {
            bytes: vec![0; RAM_SIZE],
        }
    }

    fn index(&self, addr: u32, width: Width) -> Result<usize, BusFault> {
        let off = addr.wrapping_sub(RAM_BASE) as usize;
        if off + width as usize <= self.bytes.len() {
            Ok(off)
        } else {
            Err(BusFault)
        }
    }
}

impl Bus for Ram {
    fn read(&mut self, addr: u32, width: Width) -> Result<u32, BusFault> {
        let i = self.index(addr, width)?;
        let mut v = 0u32;
        for k in (0..width as usize).rev() {
            v = (v << 8) | self.bytes[i + k] as u32;
        }
        Ok(v)
    }

    fn write(&mut self, addr: u32, width: Width, value: u32) -> Result<(), BusFault> {
        let i = self.index(addr, width)?;
        for k in 0..width as usize {
            self.bytes[i + k] = (value >> (8 * k)) as u8;
        }
        Ok(())
    }
}

/// One instruction of a test program: a 32-bit word or a compressed one.
#[derive(Clone, Copy)]
pub(crate) enum Ins {
    W(u32),
    C(u16),
}

/// A hart at `RAM_BASE` with `program` laid out from there.
pub(crate) fn prog(program: &[Ins]) -> (Hart, Ram) {
    let mut ram = Ram::new();
    let mut at = 0usize;
    for ins in program {
        match *ins {
            Ins::W(w) => {
                ram.bytes[at..at + 4].copy_from_slice(&w.to_le_bytes());
                at += 4;
            }
            Ins::C(c) => {
                ram.bytes[at..at + 2].copy_from_slice(&c.to_le_bytes());
                at += 2;
            }
        }
    }
    let mut hart = Hart::new();
    hart.pc = RAM_BASE;
    (hart, ram)
}

/// Step `n` instructions.
pub(crate) fn run(hart: &mut Hart, ram: &mut Ram, n: usize) {
    for _ in 0..n {
        hart.step(ram);
    }
}

// ---- 32-bit formats (spec §2.2, §2.3) -------------------------------------

pub(crate) fn r_type(funct7: u32, rs2: u32, rs1: u32, funct3: u32, rd: u32, opcode: u32) -> u32 {
    (funct7 << 25) | (rs2 << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | opcode
}

pub(crate) fn i_type(imm: i32, rs1: u32, funct3: u32, rd: u32, opcode: u32) -> u32 {
    ((imm as u32 & 0xFFF) << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | opcode
}

pub(crate) fn s_type(imm: i32, rs2: u32, rs1: u32, funct3: u32, opcode: u32) -> u32 {
    let imm = imm as u32;
    ((imm >> 5 & 0x7F) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | ((imm & 0x1F) << 7)
        | opcode
}

pub(crate) fn b_type(imm: i32, rs2: u32, rs1: u32, funct3: u32) -> u32 {
    let imm = imm as u32;
    ((imm >> 12 & 1) << 31)
        | ((imm >> 5 & 0x3F) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | ((imm >> 1 & 0xF) << 8)
        | ((imm >> 11 & 1) << 7)
        | 0x63
}

pub(crate) fn u_type(imm20: u32, rd: u32, opcode: u32) -> u32 {
    (imm20 << 12) | (rd << 7) | opcode
}

pub(crate) fn j_type(imm: i32, rd: u32) -> u32 {
    let imm = imm as u32;
    ((imm >> 20 & 1) << 31)
        | ((imm >> 1 & 0x3FF) << 21)
        | ((imm >> 11 & 1) << 20)
        | ((imm >> 12 & 0xFF) << 12)
        | (rd << 7)
        | 0x6F
}

pub(crate) fn addi(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(imm, rs1, 0, rd, 0x13)
}
pub(crate) fn lui(rd: u32, imm20: u32) -> u32 {
    u_type(imm20, rd, 0x37)
}
pub(crate) fn auipc(rd: u32, imm20: u32) -> u32 {
    u_type(imm20, rd, 0x17)
}
pub(crate) fn jal(rd: u32, imm: i32) -> u32 {
    j_type(imm, rd)
}
pub(crate) fn jalr(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(imm, rs1, 0, rd, 0x67)
}
/// `funct3` of the six branches.
pub(crate) const BEQ: u32 = 0;
pub(crate) const BNE: u32 = 1;
pub(crate) const BLT: u32 = 4;
pub(crate) const BGE: u32 = 5;
pub(crate) const BLTU: u32 = 6;
pub(crate) const BGEU: u32 = 7;
pub(crate) fn branch(funct3: u32, rs1: u32, rs2: u32, imm: i32) -> u32 {
    b_type(imm, rs2, rs1, funct3)
}
/// `funct3` of the loads (`LB`..`LHU`) and stores (`SB`..`SW`).
pub(crate) fn load(funct3: u32, rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(imm, rs1, funct3, rd, 0x03)
}
pub(crate) fn store(funct3: u32, rs2: u32, rs1: u32, imm: i32) -> u32 {
    s_type(imm, rs2, rs1, funct3, 0x23)
}
pub(crate) fn op_imm(funct3: u32, rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(imm, rs1, funct3, rd, 0x13)
}
pub(crate) fn op(funct7: u32, funct3: u32, rd: u32, rs1: u32, rs2: u32) -> u32 {
    r_type(funct7, rs2, rs1, funct3, rd, 0x33)
}
pub(crate) fn csr_op(funct3: u32, rd: u32, rs1_or_uimm: u32, csr: u32) -> u32 {
    (csr << 20) | (rs1_or_uimm << 15) | (funct3 << 12) | (rd << 7) | 0x73
}
pub(crate) const CSRRW: u32 = 1;
pub(crate) const CSRRS: u32 = 2;
pub(crate) const CSRRC: u32 = 3;
pub(crate) const CSRRWI: u32 = 5;
pub(crate) const CSRRSI: u32 = 6;
pub(crate) const CSRRCI: u32 = 7;

pub(crate) const NOP: u32 = 0x0000_0013;
pub(crate) const ECALL: u32 = 0x0000_0073;
pub(crate) const EBREAK: u32 = 0x0010_0073;
pub(crate) const MRET: u32 = 0x3020_0073;
pub(crate) const WFI: u32 = 0x1050_0073;

// ---- compressed formats (spec §16.2) ---------------------------------------

/// Bit `n` of `v`, placed at bit `at`.
fn bit(v: u32, n: u32, at: u32) -> u16 {
    ((v >> n & 1) << at) as u16
}

/// A register in the compressed `rd'`/`rs1'`/`rs2'` range (x8..x15).
fn short(r: u32) -> u16 {
    assert!((8..16).contains(&r), "x{r} has no three-bit encoding");
    (r - 8) as u16
}

pub(crate) fn c_addi(rd: u32, imm: i32) -> u16 {
    let i = imm as u32;
    0x0001 | bit(i, 5, 12) | ((rd as u16) << 7) | ((i & 0x1F) << 2) as u16
}
pub(crate) fn c_li(rd: u32, imm: i32) -> u16 {
    0x4000 | c_addi(rd, imm)
}
pub(crate) fn c_lui(rd: u32, imm20: u32) -> u16 {
    // nzimm[17:12] is the U-type immediate's low six bits.
    0x6001 | bit(imm20, 5, 12) | ((rd as u16) << 7) | ((imm20 & 0x1F) << 2) as u16
}
pub(crate) fn c_addi16sp(imm: i32) -> u16 {
    let i = imm as u32;
    0x6101
        | bit(i, 9, 12)
        | bit(i, 4, 6)
        | bit(i, 6, 5)
        | bit(i, 8, 4)
        | bit(i, 7, 3)
        | bit(i, 5, 2)
}
pub(crate) fn c_addi4spn(rd: u32, uimm: u32) -> u16 {
    bit(uimm, 5, 12)
        | bit(uimm, 4, 11)
        | bit(uimm, 9, 10)
        | bit(uimm, 8, 9)
        | bit(uimm, 7, 8)
        | bit(uimm, 6, 7)
        | bit(uimm, 2, 6)
        | bit(uimm, 3, 5)
        | (short(rd) << 2)
}
fn c_jump_imm(imm: i32) -> u16 {
    let i = imm as u32;
    bit(i, 11, 12)
        | bit(i, 4, 11)
        | bit(i, 9, 10)
        | bit(i, 8, 9)
        | bit(i, 10, 8)
        | bit(i, 6, 7)
        | bit(i, 7, 6)
        | bit(i, 3, 5)
        | bit(i, 2, 4)
        | bit(i, 1, 3)
        | bit(i, 5, 2)
}
pub(crate) fn c_j(imm: i32) -> u16 {
    0xA001 | c_jump_imm(imm)
}
pub(crate) fn c_jal(imm: i32) -> u16 {
    0x2001 | c_jump_imm(imm)
}
fn c_branch_imm(imm: i32) -> u16 {
    let i = imm as u32;
    bit(i, 8, 12)
        | bit(i, 4, 11)
        | bit(i, 3, 10)
        | bit(i, 7, 6)
        | bit(i, 6, 5)
        | bit(i, 2, 4)
        | bit(i, 1, 3)
        | bit(i, 5, 2)
}
pub(crate) fn c_beqz(rs1: u32, imm: i32) -> u16 {
    0xC001 | c_branch_imm(imm) | (short(rs1) << 7)
}
pub(crate) fn c_bnez(rs1: u32, imm: i32) -> u16 {
    0xE001 | c_branch_imm(imm) | (short(rs1) << 7)
}
/// `C.SRLI` (`kind` 0), `C.SRAI` (1), `C.ANDI` (2).
pub(crate) fn c_alu_imm(kind: u16, rd: u32, imm: i32) -> u16 {
    let i = imm as u32;
    0x8001 | bit(i, 5, 12) | (kind << 10) | (short(rd) << 7) | ((i & 0x1F) << 2) as u16
}
/// `C.SUB` (`kind` 0), `C.XOR` (1), `C.OR` (2), `C.AND` (3).
pub(crate) fn c_alu(kind: u16, rd: u32, rs2: u32) -> u16 {
    0x8C01 | (short(rd) << 7) | (kind << 5) | (short(rs2) << 2)
}
pub(crate) fn c_slli(rd: u32, shamt: u32) -> u16 {
    0x0002 | bit(shamt, 5, 12) | ((rd as u16) << 7) | ((shamt & 0x1F) << 2) as u16
}
pub(crate) fn c_lwsp(rd: u32, uimm: u32) -> u16 {
    0x4002
        | bit(uimm, 5, 12)
        | ((rd as u16) << 7)
        | ((uimm >> 2 & 7) << 4) as u16
        | ((uimm >> 6 & 3) << 2) as u16
}
pub(crate) fn c_swsp(rs2: u32, uimm: u32) -> u16 {
    0xC002 | ((uimm >> 2 & 0xF) << 9) as u16 | ((uimm >> 6 & 3) << 7) as u16 | ((rs2 as u16) << 2)
}
pub(crate) fn c_lw(rd: u32, rs1: u32, uimm: u32) -> u16 {
    0x4000
        | ((uimm >> 3 & 7) << 10) as u16
        | (short(rs1) << 7)
        | bit(uimm, 2, 6)
        | bit(uimm, 6, 5)
        | (short(rd) << 2)
}
pub(crate) fn c_sw(rs2: u32, rs1: u32, uimm: u32) -> u16 {
    0x8000 | c_lw(rs2, rs1, uimm)
}
pub(crate) fn c_jr(rs1: u32) -> u16 {
    0x8002 | ((rs1 as u16) << 7)
}
pub(crate) fn c_jalr(rs1: u32) -> u16 {
    0x9002 | ((rs1 as u16) << 7)
}
pub(crate) fn c_mv(rd: u32, rs2: u32) -> u16 {
    0x8002 | ((rd as u16) << 7) | ((rs2 as u16) << 2)
}
pub(crate) fn c_add(rd: u32, rs2: u32) -> u16 {
    0x9002 | ((rd as u16) << 7) | ((rs2 as u16) << 2)
}
pub(crate) const C_NOP: u16 = 0x0001;
pub(crate) const C_EBREAK: u16 = 0x9002;

// ABI register names used by the tests.
pub(crate) const RA: u32 = 1;
pub(crate) const SP: u32 = 2;
pub(crate) const T0: u32 = 5;
pub(crate) const T1: u32 = 6;
pub(crate) const S0: u32 = 8;
pub(crate) const S1: u32 = 9;
pub(crate) const A0: u32 = 10;
pub(crate) const A1: u32 = 11;
pub(crate) const A2: u32 = 12;
pub(crate) const A5: u32 = 15;

#[test]
fn builders_match_known_encodings() {
    // Words as GNU as / objdump print them for RV32IMC.
    assert_eq!(addi(A0, A0, 1), 0x0015_0513, "addi a0,a0,1");
    assert_eq!(lui(A0, 0x12345), 0x1234_5537, "lui a0,0x12345");
    assert_eq!(jalr(0, RA, 0), 0x0000_8067, "ret");
    assert_eq!(c_addi(SP, -16), 0x1141, "c.addi sp,-16");
    assert_eq!(c_addi(SP, 16), 0x0141, "c.addi sp,16");
    assert_eq!(c_addi(SP, -32), 0x1101, "c.addi sp,-32");
    assert_eq!(c_addi16sp(32), 0x6105, "c.addi16sp 32");
    assert_eq!(c_swsp(RA, 12), 0xC606, "sw ra,12(sp)");
    assert_eq!(c_lwsp(RA, 12), 0x40B2, "lw ra,12(sp)");
    assert_eq!(c_swsp(RA, 28), 0xCE06, "sw ra,28(sp)");
    assert_eq!(c_lwsp(RA, 28), 0x40F2, "lw ra,28(sp)");
    assert_eq!(c_li(A0, 1), 0x4505, "li a0,1");
    assert_eq!(c_addi4spn(A0, 16), 0x0808, "addi a0,sp,16");
    assert_eq!(c_mv(A0, A1), 0x852E, "mv a0,a1");
    assert_eq!(c_add(A0, A1), 0x952E, "add a0,a1");
    assert_eq!(c_jr(RA), 0x8082, "ret");
    assert_eq!(c_jr(A5), 0x8782, "jr a5");
    assert_eq!(c_jalr(A5), 0x9782, "jalr a5");
}

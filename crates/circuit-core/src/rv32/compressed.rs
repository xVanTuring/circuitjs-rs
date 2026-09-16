// SPDX-License-Identifier: GPL-2.0-or-later
//! The C extension: each 16-bit instruction is expanded into the 32-bit
//! instruction it abbreviates and executed by the ordinary decoder.
//!
//! The spec defines every compressed instruction that way (unprivileged spec
//! 20191213, chapter 16, "C" Standard Extension v2.0: "each RVC instruction
//! expands into a single 32-bit instruction"), so expanding keeps the two
//! instruction sets from drifting apart — a load, a branch or a link behaves
//! identically in either length. The only difference that survives the
//! expansion is the length, which the executor takes for the link address and
//! the fall-through.
//!
//! HINT encodings (a C.ADDI with `rd` = x0, a C.MV into x0, a zero C.SRLI
//! shift, ...) expand to instructions that write x0 or change nothing, which
//! is exactly the "no-op" the spec asks of a hart that does not use them.
//! Reserved encodings, and the RV64-only ones, are illegal instructions.

use super::*;

impl Hart {
    pub(super) fn exec_compressed<B: Bus>(&mut self, bus: &mut B, c: u16) {
        match expand(c) {
            Some(inst) => self.exec(bus, inst, 2),
            None => self.illegal(c as u32),
        }
    }
}

/// Sign-extend the low `bits` bits of `v`.
fn sext(v: u32, bits: u32) -> u32 {
    let sh = 32 - bits;
    (((v << sh) as i32) >> sh) as u32
}

// 32-bit encoders for the expansions (unprivileged spec figure 2.3).
fn enc_i(imm: u32, rs1: u32, funct3: u32, rd: u32, opcode: u32) -> u32 {
    (imm & 0xFFF) << 20 | rs1 << 15 | funct3 << 12 | rd << 7 | opcode
}
fn enc_s(imm: u32, rs2: u32, rs1: u32, funct3: u32) -> u32 {
    (imm >> 5 & 0x7F) << 25 | rs2 << 20 | rs1 << 15 | funct3 << 12 | (imm & 0x1F) << 7 | 0x23
}
fn enc_r(funct7: u32, rs2: u32, rs1: u32, funct3: u32, rd: u32) -> u32 {
    funct7 << 25 | rs2 << 20 | rs1 << 15 | funct3 << 12 | rd << 7 | 0x33
}
fn enc_b(imm: u32, rs1: u32, funct3: u32) -> u32 {
    (imm >> 12 & 1) << 31
        | (imm >> 5 & 0x3F) << 25
        | rs1 << 15
        | funct3 << 12
        | (imm >> 1 & 0xF) << 8
        | (imm >> 11 & 1) << 7
        | 0x63
}
fn enc_j(imm: u32, rd: u32) -> u32 {
    (imm >> 20 & 1) << 31
        | (imm >> 1 & 0x3FF) << 21
        | (imm >> 11 & 1) << 20
        | (imm >> 12 & 0xFF) << 12
        | rd << 7
        | 0x6F
}

/// The C.J / C.JAL offset: `imm[11|4|9:8|10|6|7|3:1|5]` in bits 12:2.
fn jump_offset(c: u32) -> u32 {
    sext(
        (c >> 12 & 1) << 11
            | (c >> 11 & 1) << 4
            | (c >> 9 & 3) << 8
            | (c >> 8 & 1) << 10
            | (c >> 7 & 1) << 6
            | (c >> 6 & 1) << 7
            | (c >> 3 & 7) << 1
            | (c >> 2 & 1) << 5,
        12,
    )
}

/// The C.BEQZ / C.BNEZ offset: `imm[8|4:3]` in bits 12:10,
/// `imm[7:6|2:1|5]` in bits 6:2.
fn branch_offset(c: u32) -> u32 {
    sext(
        (c >> 12 & 1) << 8
            | (c >> 10 & 3) << 3
            | (c >> 5 & 3) << 6
            | (c >> 3 & 3) << 1
            | (c >> 2 & 1) << 5,
        9,
    )
}

/// The 32-bit instruction a compressed one stands for, or `None` for an
/// illegal encoding (spec table 16.5's opcode map, then §16.3–§16.8).
pub(super) fn expand(c: u16) -> Option<u32> {
    let c = c as u32;
    let funct3 = c >> 13;
    // Full-width register fields.
    let rd = c >> 7 & 0x1F;
    let rs2 = c >> 2 & 0x1F;
    // Three-bit fields naming x8..x15.
    let r_hi = (c >> 7 & 7) + 8; // bits 9:7
    let r_lo = (c >> 2 & 7) + 8; // bits 4:2
                                 // imm[5] in bit 12 and imm[4:0] in bits 6:2, as C.ADDI/C.LI/C.ANDI use it.
    let imm6 = sext((c >> 12 & 1) << 5 | (c >> 2 & 0x1F), 6);
    let shamt_high = c >> 12 & 1 != 0;

    match (c & 3, funct3) {
        // C.ADDI4SPN: nzuimm[5:4|9:6|2|3] in bits 12:5. Zero is reserved,
        // which also makes the all-zero word illegal.
        (0b00, 0b000) => {
            let u =
                (c >> 11 & 3) << 4 | (c >> 7 & 0xF) << 6 | (c >> 6 & 1) << 2 | (c >> 5 & 1) << 3;
            (u != 0).then(|| enc_i(u, 2, 0, r_lo, 0x13))
        }
        // C.LW / C.SW: uimm[5:3] in bits 12:10, uimm[2] in bit 6, uimm[6] in bit 5.
        (0b00, 0b010) | (0b00, 0b110) => {
            let u = (c >> 10 & 7) << 3 | (c >> 6 & 1) << 2 | (c >> 5 & 1) << 6;
            Some(if funct3 == 0b010 {
                enc_i(u, r_hi, 2, r_lo, 0x03)
            } else {
                enc_s(u, r_lo, r_hi, 2)
            })
        }
        // C.ADDI (C.NOP and HINTs included).
        (0b01, 0b000) => Some(enc_i(imm6, rd, 0, rd, 0x13)),
        (0b01, 0b001) => Some(enc_j(jump_offset(c), 1)),
        // C.LI
        (0b01, 0b010) => Some(enc_i(imm6, 0, 0, rd, 0x13)),
        (0b01, 0b011) if rd == 2 => {
            // C.ADDI16SP: nzimm[9] in bit 12, nzimm[4|6|8:7|5] in bits 6:2.
            let v = sext(
                (c >> 12 & 1) << 9
                    | (c >> 6 & 1) << 4
                    | (c >> 5 & 1) << 6
                    | (c >> 3 & 3) << 7
                    | (c >> 2 & 1) << 5,
                10,
            );
            (v != 0).then(|| enc_i(v, 2, 0, 2, 0x13))
        }
        // C.LUI: nzimm[17] in bit 12, nzimm[16:12] in bits 6:2.
        (0b01, 0b011) => (imm6 != 0).then_some(imm6 << 12 | rd << 7 | 0x37),
        (0b01, 0b100) => match c >> 10 & 3 {
            // C.SRLI / C.SRAI: shamt[5] must be zero on RV32.
            0 if !shamt_high => Some(enc_i(c >> 2 & 0x1F, r_hi, 5, r_hi, 0x13)),
            1 if !shamt_high => Some(enc_i(0x400 | (c >> 2 & 0x1F), r_hi, 5, r_hi, 0x13)),
            2 => Some(enc_i(imm6, r_hi, 7, r_hi, 0x13)),
            // C.SUB / C.XOR / C.OR / C.AND; bit 12 set is C.SUBW/C.ADDW (RV64).
            3 if !shamt_high => {
                let (funct7, funct3) = match c >> 5 & 3 {
                    0 => (0x20, 0),
                    1 => (0, 4),
                    2 => (0, 6),
                    _ => (0, 7),
                };
                Some(enc_r(funct7, r_lo, r_hi, funct3, r_hi))
            }
            _ => None,
        },
        (0b01, 0b101) => Some(enc_j(jump_offset(c), 0)),
        // C.BEQZ / C.BNEZ
        (0b01, 0b110) => Some(enc_b(branch_offset(c), r_hi, 0)),
        (0b01, 0b111) => Some(enc_b(branch_offset(c), r_hi, 1)),
        // C.SLLI
        (0b10, 0b000) if !shamt_high => Some(enc_i(c >> 2 & 0x1F, rd, 1, rd, 0x13)),
        // C.LWSP: uimm[5] in bit 12, uimm[4:2|7:6] in bits 6:2; rd = x0 is
        // reserved.
        (0b10, 0b010) if rd != 0 => {
            let u = (c >> 12 & 1) << 5 | (c >> 4 & 7) << 2 | (c >> 2 & 3) << 6;
            Some(enc_i(u, 2, 2, rd, 0x03))
        }
        (0b10, 0b100) => match (c >> 12 & 1, rd, rs2) {
            (0, 0, 0) => None, // C.JR with rs1 = x0 is reserved
            (0, _, 0) => Some(enc_i(0, rd, 0, 0, 0x67)),
            (0, _, _) => Some(enc_r(0, rs2, 0, 0, rd)), // C.MV
            (_, 0, 0) => Some(0x0010_0073),             // C.EBREAK
            (_, _, 0) => Some(enc_i(0, rd, 0, 1, 0x67)), // C.JALR
            _ => Some(enc_r(0, rs2, rd, 0, rd)),        // C.ADD
        },
        // C.SWSP: uimm[5:2|7:6] in bits 12:7.
        (0b10, 0b110) => {
            let u = (c >> 9 & 0xF) << 2 | (c >> 7 & 3) << 6;
            Some(enc_s(u, rs2, 2, 2))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::testutil::*;
    use super::*;

    #[test]
    fn every_compressed_form_expands_to_the_instruction_it_abbreviates() {
        let cases: &[(u16, u32, &str)] = &[
            (C_NOP, addi(0, 0, 0), "c.nop"),
            (c_addi(A0, -32), addi(A0, A0, -32), "c.addi min"),
            (c_addi(A0, 31), addi(A0, A0, 31), "c.addi max"),
            (c_li(A5, -1), addi(A5, 0, -1), "c.li"),
            (c_lui(A0, 1), lui(A0, 1), "c.lui 1"),
            (c_lui(A0, 0x1F), lui(A0, 0x1F), "c.lui max"),
            (c_lui(A0, 0xFFFE0), lui(A0, 0xFFFE0), "c.lui min"),
            (c_lui(T0, 0xFFFFF), lui(T0, 0xFFFFF), "c.lui -1"),
            (c_addi16sp(-512), addi(SP, SP, -512), "c.addi16sp min"),
            (c_addi16sp(496), addi(SP, SP, 496), "c.addi16sp max"),
            (c_addi16sp(-16 * 9), addi(SP, SP, -144), "c.addi16sp"),
            (c_addi4spn(S1, 4), addi(S1, SP, 4), "c.addi4spn min"),
            (c_addi4spn(A5, 1020), addi(A5, SP, 1020), "c.addi4spn max"),
            (
                c_addi4spn(S0, 0x2A8),
                addi(S0, SP, 0x2A8),
                "c.addi4spn mixed bits",
            ),
            (c_lw(A0, S1, 124), load(2, A0, S1, 124), "c.lw max"),
            (c_lw(S0, A5, 0x44), load(2, S0, A5, 0x44), "c.lw"),
            (c_sw(A0, S1, 124), store(2, A0, S1, 124), "c.sw max"),
            (c_sw(A5, S0, 0x38), store(2, A5, S0, 0x38), "c.sw"),
            (c_lwsp(A0, 252), load(2, A0, SP, 252), "c.lwsp max"),
            (c_lwsp(T1, 0x64), load(2, T1, SP, 0x64), "c.lwsp"),
            (c_swsp(A0, 252), store(2, A0, SP, 252), "c.swsp max"),
            (c_swsp(T1, 0x9C), store(2, T1, SP, 0x9C), "c.swsp"),
            (c_j(-2048), jal(0, -2048), "c.j min"),
            (c_j(2046), jal(0, 2046), "c.j max"),
            (c_j(0x2AA), jal(0, 0x2AA), "c.j alternating"),
            (c_j(-0x556), jal(0, -0x556), "c.j alternating negative"),
            (c_jal(0x554), jal(RA, 0x554), "c.jal"),
            (c_beqz(S0, -256), branch(BEQ, S0, 0, -256), "c.beqz min"),
            (c_beqz(A5, 254), branch(BEQ, A5, 0, 254), "c.beqz max"),
            (
                c_bnez(A0, 0xAA),
                branch(BNE, A0, 0, 0xAA),
                "c.bnez alternating",
            ),
            (
                c_bnez(S1, -0xAC),
                branch(BNE, S1, 0, -0xAC),
                "c.bnez negative",
            ),
            (c_alu_imm(0, S0, 31), op_imm(5, S0, S0, 31), "c.srli"),
            (c_alu_imm(1, A5, 7), op_imm(5, A5, A5, 0x400 | 7), "c.srai"),
            (c_alu_imm(2, A0, -32), op_imm(7, A0, A0, -32), "c.andi min"),
            (c_alu_imm(2, A0, 17), op_imm(7, A0, A0, 17), "c.andi"),
            (c_alu(0, S0, A5), op(0x20, 0, S0, S0, A5), "c.sub"),
            (c_alu(1, A0, S1), op(0, 4, A0, A0, S1), "c.xor"),
            (c_alu(2, A1, A2), op(0, 6, A1, A1, A2), "c.or"),
            (c_alu(3, A5, S0), op(0, 7, A5, A5, S0), "c.and"),
            (c_slli(T0, 31), op_imm(1, T0, T0, 31), "c.slli"),
            (c_jr(A5), jalr(0, A5, 0), "c.jr"),
            (c_jalr(T1), jalr(RA, T1, 0), "c.jalr"),
            (c_mv(A0, A1), op(0, 0, A0, 0, A1), "c.mv"),
            (c_add(A0, T0), op(0, 0, A0, A0, T0), "c.add"),
            (C_EBREAK, EBREAK, "c.ebreak"),
        ];
        for &(c, want, name) in cases {
            assert_eq!(expand(c), Some(want), "{name}: {c:#06x}");
        }
    }

    #[test]
    fn reserved_and_rv64_only_encodings_are_illegal() {
        let cases: &[(u16, &str)] = &[
            (0x0000, "all zero"),
            (c_addi4spn(S1, 0), "c.addi4spn with zero offset"),
            (c_lui(A0, 0), "c.lui zero"),
            (c_addi16sp(0), "c.addi16sp zero"),
            (c_lwsp(0, 8), "c.lwsp into x0"),
            (c_jr(0), "c.jr x0"),
            (c_slli(A0, 32), "c.slli shamt[5]"),
            (c_alu_imm(0, S0, 32), "c.srli shamt[5]"),
            (c_alu_imm(1, S0, 32), "c.srai shamt[5]"),
            (0x9C01, "c.subw"),
            (0x9C21, "c.addw"),
            (0x9C41, "reserved 1001 11.. 10 ..01"),
            (0x2002, "c.fldsp (no F)"),
            (0x6002, "c.flwsp (no F)"),
            (0x8000, "reserved c.funct3 100 on op 00"),
        ];
        for &(c, name) in cases {
            assert_eq!(expand(c), None, "{name}: {c:#06x}");
        }
    }

    #[test]
    fn an_illegal_compressed_instruction_traps_with_its_sixteen_bits() {
        let (mut h, mut ram) = prog(&[Ins::C(c_jr(0))]);
        h.set_csr(MTVEC, RAM_BASE + 0x100);
        h.step(&mut ram);
        assert_eq!(h.csr(MCAUSE), Exception::IllegalInstruction as u32);
        assert_eq!(h.csr(MTVAL), 0x8002);
        assert_eq!(h.csr(MEPC), RAM_BASE);
    }

    #[test]
    fn a_leaf_call_in_compressed_code_links_two_bytes_on_and_restores_the_stack() {
        // 0x00  c.jal  +6        -> 0x06
        // 0x02  c.addi a0, 1
        // 0x04  c.j    0         (park)
        // 0x06  c.addi sp, -16
        // 0x08  c.swsp ra, 12
        // 0x0A  c.li   a0, 20
        // 0x0C  c.lwsp ra, 12
        // 0x0E  c.addi sp, 16
        // 0x10  c.jr   ra
        let (mut h, mut ram) = prog(&[
            Ins::C(c_jal(6)),
            Ins::C(c_addi(A0, 1)),
            Ins::C(c_j(0)),
            Ins::C(c_addi(SP, -16)),
            Ins::C(c_swsp(RA, 12)),
            Ins::C(c_li(A0, 20)),
            Ins::C(c_lwsp(RA, 12)),
            Ins::C(c_addi(SP, 16)),
            Ins::C(c_jr(RA)),
        ]);
        let top = RAM_BASE + 0x1000;
        h.set_x(SP as usize, top);
        run(&mut h, &mut ram, 1);
        assert_eq!(h.x(RA as usize), RAM_BASE + 2, "c.jal links pc + 2");
        run(&mut h, &mut ram, 6);
        assert_eq!(h.pc, RAM_BASE + 2);
        // The saved return address sits at sp + 12 in the callee's frame.
        let slot = 0x1000 - 16 + 12;
        assert_eq!(&ram.bytes[slot..slot + 4], &(RAM_BASE + 2).to_le_bytes());
        run(&mut h, &mut ram, 1);
        assert_eq!(h.x(A0 as usize), 21);
        assert_eq!(h.x(SP as usize), top);
        run(&mut h, &mut ram, 3);
        assert_eq!(h.pc, RAM_BASE + 4, "c.j 0 jumps to itself");
    }

    #[test]
    fn compressed_branches_fall_through_by_two() {
        let (mut h, mut ram) = prog(&[Ins::C(c_beqz(A0, 0x40)), Ins::C(c_bnez(A0, 0x40))]);
        h.set_x(A0 as usize, 1);
        h.step(&mut ram);
        assert_eq!(h.pc, RAM_BASE + 2);
        h.step(&mut ram);
        assert_eq!(h.pc, RAM_BASE + 2 + 0x40);
    }

    #[test]
    fn c_jalr_through_ra_jumps_to_the_old_ra() {
        let (mut h, mut ram) = prog(&[Ins::C(c_jalr(RA))]);
        h.set_x(RA as usize, RAM_BASE + 0x80);
        h.step(&mut ram);
        assert_eq!(h.pc, RAM_BASE + 0x80);
        assert_eq!(h.x(RA as usize), RAM_BASE + 2);
    }
}

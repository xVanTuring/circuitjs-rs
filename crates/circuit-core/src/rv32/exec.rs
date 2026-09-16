// SPDX-License-Identifier: GPL-2.0-or-later
//! The 32-bit instruction decoder and executor: RV32I, the M extension,
//! Zicsr, Zifencei, and the machine-mode `SYSTEM` instructions.
//!
//! Encodings are from the unprivileged spec (20191213): chapter 24's opcode
//! map and instruction listings, chapter 7 for M's division corner cases,
//! chapter 9 for Zicsr's "no write when the source is zero" rules. The
//! privileged spec (20211203) gives `mret` and `wfi` their encodings.
//!
//! Every arm that completes moves `pc` itself; an arm that raises an
//! exception leaves `pc` on the faulting instruction for trap entry to save.

use super::*;

fn rd(i: u32) -> usize {
    (i >> 7 & 0x1F) as usize
}
fn rs1(i: u32) -> usize {
    (i >> 15 & 0x1F) as usize
}
fn rs2(i: u32) -> usize {
    (i >> 20 & 0x1F) as usize
}
fn funct3(i: u32) -> u32 {
    i >> 12 & 7
}
fn funct7(i: u32) -> u32 {
    i >> 25
}

/// The five immediate layouts (spec figure 2.4); all sign-extend from bit 31.
fn imm_i(i: u32) -> u32 {
    ((i as i32) >> 20) as u32
}
fn imm_s(i: u32) -> u32 {
    (((i as i32) >> 25) << 5) as u32 | (i >> 7 & 0x1F)
}
fn imm_b(i: u32) -> u32 {
    ((((i as i32) >> 31) as u32) << 12)
        | (i >> 7 & 1) << 11
        | (i >> 25 & 0x3F) << 5
        | (i >> 8 & 0xF) << 1
}
fn imm_u(i: u32) -> u32 {
    i & 0xFFFF_F000
}
fn imm_j(i: u32) -> u32 {
    ((((i as i32) >> 31) as u32) << 20)
        | (i >> 12 & 0xFF) << 12
        | (i >> 20 & 1) << 11
        | (i >> 21 & 0x3FF) << 1
}

const ECALL: u32 = 0x0000_0073;
const EBREAK: u32 = 0x0010_0073;
const MRET: u32 = 0x3020_0073;
const WFI: u32 = 0x1050_0073;

impl Hart {
    /// Execute `inst`, which is `len` bytes long (2 for an expanded
    /// compressed instruction: the link address and fall-through follow it).
    pub(super) fn exec<B: Bus>(&mut self, bus: &mut B, inst: u32, len: u32) {
        let pc = self.pc;
        let next = pc.wrapping_add(len);
        match inst & 0x7F {
            // LUI
            0x37 => {
                self.set_x(rd(inst), imm_u(inst));
                self.pc = next;
            }
            // AUIPC
            0x17 => {
                self.set_x(rd(inst), pc.wrapping_add(imm_u(inst)));
                self.pc = next;
            }
            // JAL
            0x6F => {
                self.set_x(rd(inst), next);
                self.pc = pc.wrapping_add(imm_j(inst));
            }
            // JALR: the base is read before the link is written, since the two
            // may be the same register.
            0x67 if funct3(inst) == 0 => {
                let target = self.x[rs1(inst)].wrapping_add(imm_i(inst)) & !1;
                self.set_x(rd(inst), next);
                self.pc = target;
            }
            0x63 => {
                let (a, b) = (self.x[rs1(inst)], self.x[rs2(inst)]);
                let taken = match funct3(inst) {
                    0 => a == b,
                    1 => a != b,
                    4 => (a as i32) < (b as i32),
                    5 => (a as i32) >= (b as i32),
                    6 => a < b,
                    7 => a >= b,
                    _ => return self.illegal(inst),
                };
                self.pc = if taken {
                    pc.wrapping_add(imm_b(inst))
                } else {
                    next
                };
            }
            0x03 => {
                let (width, signed) = match funct3(inst) {
                    0 => (Width::Byte, true),
                    1 => (Width::Half, true),
                    2 => (Width::Word, false),
                    4 => (Width::Byte, false),
                    5 => (Width::Half, false),
                    _ => return self.illegal(inst),
                };
                let addr = self.x[rs1(inst)].wrapping_add(imm_i(inst));
                let Ok(v) = bus.read(addr, width) else {
                    return self.trap(Exception::LoadAccessFault, addr);
                };
                let v = match (width, signed) {
                    (Width::Byte, true) => v as u8 as i8 as u32,
                    (Width::Half, true) => v as u16 as i16 as u32,
                    _ => v,
                };
                self.set_x(rd(inst), v);
                self.pc = next;
            }
            0x23 => {
                let width = match funct3(inst) {
                    0 => Width::Byte,
                    1 => Width::Half,
                    2 => Width::Word,
                    _ => return self.illegal(inst),
                };
                let addr = self.x[rs1(inst)].wrapping_add(imm_s(inst));
                if bus.write(addr, width, self.x[rs2(inst)]).is_err() {
                    return self.trap(Exception::StoreAccessFault, addr);
                }
                self.pc = next;
            }
            // OP-IMM
            0x13 => {
                let a = self.x[rs1(inst)];
                let imm = imm_i(inst);
                let shamt = imm & 0x1F;
                let v = match (funct3(inst), funct7(inst)) {
                    (0, _) => a.wrapping_add(imm),
                    (2, _) => ((a as i32) < (imm as i32)) as u32,
                    (3, _) => (a < imm) as u32,
                    (4, _) => a ^ imm,
                    (6, _) => a | imm,
                    (7, _) => a & imm,
                    // funct7 covers shamt[5], which must be zero on RV32.
                    (1, 0x00) => a << shamt,
                    (5, 0x00) => a >> shamt,
                    (5, 0x20) => ((a as i32) >> shamt) as u32,
                    _ => return self.illegal(inst),
                };
                self.set_x(rd(inst), v);
                self.pc = next;
            }
            // OP, and M on funct7 = 1
            0x33 => {
                let (a, b) = (self.x[rs1(inst)], self.x[rs2(inst)]);
                let v = match (funct7(inst), funct3(inst)) {
                    (0x00, 0) => a.wrapping_add(b),
                    (0x20, 0) => a.wrapping_sub(b),
                    (0x00, 1) => a << (b & 0x1F),
                    (0x00, 2) => ((a as i32) < (b as i32)) as u32,
                    (0x00, 3) => (a < b) as u32,
                    (0x00, 4) => a ^ b,
                    (0x00, 5) => a >> (b & 0x1F),
                    (0x20, 5) => ((a as i32) >> (b & 0x1F)) as u32,
                    (0x00, 6) => a | b,
                    (0x00, 7) => a & b,
                    (0x01, f) => mul_div(f, a, b),
                    _ => return self.illegal(inst),
                };
                self.set_x(rd(inst), v);
                self.pc = next;
            }
            // MISC-MEM: FENCE and FENCE.I have nothing to synchronise in an
            // interpreter.
            0x0F if funct3(inst) <= 1 => self.pc = next,
            0x73 => self.exec_system(bus, inst, next),
            _ => self.illegal(inst),
        }
    }

    fn exec_system<B: Bus>(&mut self, bus: &mut B, inst: u32, next: u32) {
        let f3 = funct3(inst);
        if f3 == 0 {
            match inst {
                ECALL => self.trap(Exception::EcallFromM, 0),
                // mtval gets the breakpoint's address (privileged spec
                // §3.1.16), as QEMU reports it.
                EBREAK => self.trap(Exception::Breakpoint, self.pc),
                MRET => self.mret(),
                WFI => {
                    self.pc = next;
                    self.waiting = true;
                }
                _ => self.illegal(inst),
            }
            return;
        }
        if f3 == 4 {
            return self.illegal(inst);
        }
        let csr = (inst >> 20) as u16;
        let field = rs1(inst);
        // The immediate forms take the rs1 field itself as a zero-extended
        // five-bit value.
        let src = if f3 & 4 != 0 {
            field as u32
        } else {
            self.x[field]
        };
        // CSRRW/CSRRWI into x0 do not read the CSR at all (Zicsr §9.1), which
        // matters once a read can have side effects.
        let old = if f3 & 3 == 1 && rd(inst) == 0 {
            0
        } else {
            bus.csr_read(csr).unwrap_or_else(|| self.csrs.read(csr))
        };
        let new = match f3 & 3 {
            1 => Some(src),
            // CSRRS/CSRRC with a zero source do not write at all, so they
            // can read a read-only CSR.
            2 => (field != 0).then_some(old | src),
            _ => (field != 0).then_some(old & !src),
        };
        if let Some(v) = new {
            if !bus.csr_write(csr, v) && self.csrs.write(csr, v).is_err() {
                return self.illegal(inst);
            }
        }
        self.set_x(rd(inst), old);
        self.pc = next;
    }

    pub(super) fn illegal(&mut self, inst: u32) {
        self.trap(Exception::IllegalInstruction, inst);
    }
}

/// The M extension (spec §7.1–§7.2), including the defined results for
/// division by zero and signed overflow — neither traps.
fn mul_div(funct3: u32, a: u32, b: u32) -> u32 {
    let (sa, sb) = (a as i32, b as i32);
    match funct3 {
        0 => a.wrapping_mul(b),
        1 => ((sa as i64 * sb as i64) >> 32) as u32,
        2 => ((sa as i64 * b as i64) >> 32) as u32,
        3 => ((a as u64 * b as u64) >> 32) as u32,
        4 if b == 0 => u32::MAX,
        4 => sa.wrapping_div(sb) as u32,
        5 if b == 0 => u32::MAX,
        5 => a / b,
        6 if b == 0 => a,
        6 => sa.wrapping_rem(sb) as u32,
        _ if b == 0 => a,
        _ => a % b,
    }
}

#[cfg(test)]
mod tests {
    use super::super::testutil::*;
    use super::*;

    /// Run a single 32-bit instruction with `a0`/`a1` preset; returns the
    /// hart afterwards.
    fn one(inst: u32, a0: u32, a1: u32) -> Hart {
        let (mut h, mut ram) = prog(&[Ins::W(inst)]);
        h.set_x(A0 as usize, a0);
        h.set_x(A1 as usize, a1);
        h.set_csr(MTVEC, RAM_BASE + 0x800);
        h.step(&mut ram);
        h
    }

    fn a2_of(inst: u32, a0: u32, a1: u32) -> u32 {
        let h = one(inst, a0, a1);
        assert_eq!(h.pc, RAM_BASE + 4, "{inst:#010x} fell through");
        h.x(A2 as usize)
    }

    fn assert_illegal(inst: u32) {
        let h = one(inst, 0, 0);
        assert_eq!(
            h.csr(MCAUSE),
            Exception::IllegalInstruction as u32,
            "{inst:#010x}"
        );
        assert_eq!(h.csr(MTVAL), inst, "mtval holds the instruction");
        assert_eq!(h.csr(MEPC), RAM_BASE);
        assert_eq!(h.pc, RAM_BASE + 0x800);
    }

    #[test]
    fn lui_and_auipc() {
        assert_eq!(a2_of(lui(A2, 0xFFFFF), 0, 0), 0xFFFF_F000);
        // auipc adds to its own address: 0x4000_0000 + 0x1234_5000.
        assert_eq!(a2_of(auipc(A2, 0x12345), 0, 0), 0x5234_5000);
    }

    #[test]
    fn immediate_arithmetic_and_comparisons() {
        assert_eq!(a2_of(op_imm(0, A2, A0, -1), 5, 0), 4, "addi");
        assert_eq!(a2_of(op_imm(0, A2, A0, 1), u32::MAX, 0), 0, "addi wraps");
        // slti is signed: -1 < 0.
        assert_eq!(a2_of(op_imm(2, A2, A0, 0), u32::MAX, 0), 1, "slti");
        // sltiu sign-extends the immediate first, then compares unsigned:
        // `sltiu rd, rs, -1` is "rs != 0xFFFF_FFFF".
        assert_eq!(a2_of(op_imm(3, A2, A0, -1), 7, 0), 1, "sltiu");
        assert_eq!(a2_of(op_imm(3, A2, A0, -1), u32::MAX, 0), 0, "sltiu max");
        assert_eq!(
            a2_of(op_imm(4, A2, A0, -1), 0x0F0F_0F0F, 0),
            0xF0F0_F0F0,
            "xori -1 is not"
        );
        assert_eq!(a2_of(op_imm(6, A2, A0, 0x700), 0x0F, 0), 0x70F, "ori");
        assert_eq!(
            a2_of(op_imm(7, A2, A0, -16), 0x1234_5678, 0),
            0x1234_5670,
            "andi"
        );
    }

    #[test]
    fn immediate_shifts() {
        assert_eq!(a2_of(op_imm(1, A2, A0, 31), 1, 0), 0x8000_0000, "slli");
        assert_eq!(
            a2_of(op_imm(5, A2, A0, 4), 0x8000_0000, 0),
            0x0800_0000,
            "srli"
        );
        assert_eq!(
            a2_of(op_imm(5, A2, A0, 0x400 | 4), 0x8000_0000, 0),
            0xF800_0000,
            "srai"
        );
        // shamt[5] = 1 is RV64-only.
        assert_illegal(op_imm(1, A2, A0, 32));
        assert_illegal(op_imm(5, A2, A0, 0x400 | 32));
        assert_illegal(op_imm(5, A2, A0, 0x200 | 4));
    }

    #[test]
    fn register_arithmetic() {
        assert_eq!(a2_of(op(0, 0, A2, A0, A1), 3, u32::MAX), 2, "add wraps");
        assert_eq!(a2_of(op(0x20, 0, A2, A0, A1), 3, 5), (-2i32) as u32, "sub");
        // Shift amounts use the low five bits of rs2: 33 shifts by 1.
        assert_eq!(a2_of(op(0, 1, A2, A0, A1), 3, 33), 6, "sll");
        assert_eq!(
            a2_of(op(0, 5, A2, A0, A1), 0x8000_0000, 33),
            0x4000_0000,
            "srl"
        );
        assert_eq!(
            a2_of(op(0x20, 5, A2, A0, A1), 0x8000_0000, 33),
            0xC000_0000,
            "sra"
        );
        assert_eq!(a2_of(op(0, 2, A2, A0, A1), u32::MAX, 1), 1, "slt: -1 < 1");
        assert_eq!(a2_of(op(0, 3, A2, A0, A1), u32::MAX, 1), 0, "sltu: max > 1");
        assert_eq!(a2_of(op(0, 4, A2, A0, A1), 0b1100, 0b1010), 0b0110, "xor");
        assert_eq!(a2_of(op(0, 6, A2, A0, A1), 0b1100, 0b1010), 0b1110, "or");
        assert_eq!(a2_of(op(0, 7, A2, A0, A1), 0b1100, 0b1010), 0b1000, "and");
        assert_illegal(op(0x20, 1, A2, A0, A1));
        assert_illegal(op(0x40, 0, A2, A0, A1));
    }

    #[test]
    fn multiplication() {
        let min = 0x8000_0000;
        assert_eq!(
            a2_of(op(1, 0, A2, A0, A1), min, 2),
            0,
            "mul keeps the low half"
        );
        assert_eq!(
            a2_of(op(1, 0, A2, A0, A1), u32::MAX, u32::MAX),
            1,
            "mul -1*-1"
        );
        // (-2^31)^2 = 2^62: high half 2^30.
        assert_eq!(a2_of(op(1, 1, A2, A0, A1), min, min), 0x4000_0000, "mulh");
        assert_eq!(
            a2_of(op(1, 1, A2, A0, A1), u32::MAX, u32::MAX),
            0,
            "mulh -1*-1"
        );
        // -1 * (2^32 - 1) = -(2^32 - 1) = 0xFFFF_FFFF_0000_0001.
        assert_eq!(
            a2_of(op(1, 2, A2, A0, A1), u32::MAX, u32::MAX),
            u32::MAX,
            "mulhsu"
        );
        // (2^32 - 1)^2 = 0xFFFF_FFFE_0000_0001.
        assert_eq!(
            a2_of(op(1, 3, A2, A0, A1), u32::MAX, u32::MAX),
            0xFFFF_FFFE,
            "mulhu"
        );
    }

    #[test]
    fn division_truncates_and_its_corner_cases_do_not_trap() {
        let m7 = (-7i32) as u32;
        assert_eq!(
            a2_of(op(1, 4, A2, A0, A1), m7, 2),
            (-3i32) as u32,
            "div rounds toward zero"
        );
        assert_eq!(
            a2_of(op(1, 6, A2, A0, A1), m7, 2),
            u32::MAX,
            "rem takes the dividend's sign"
        );
        assert_eq!(a2_of(op(1, 5, A2, A0, A1), m7, 2), 0x7FFF_FFFC, "divu");
        assert_eq!(a2_of(op(1, 7, A2, A0, A1), m7, 2), 1, "remu");
        // Division by zero (spec table 7.1).
        assert_eq!(a2_of(op(1, 4, A2, A0, A1), 9, 0), u32::MAX);
        assert_eq!(a2_of(op(1, 5, A2, A0, A1), 9, 0), u32::MAX);
        assert_eq!(a2_of(op(1, 6, A2, A0, A1), 9, 0), 9);
        assert_eq!(a2_of(op(1, 7, A2, A0, A1), 9, 0), 9);
        // Signed overflow.
        assert_eq!(
            a2_of(op(1, 4, A2, A0, A1), 0x8000_0000, u32::MAX),
            0x8000_0000
        );
        assert_eq!(a2_of(op(1, 6, A2, A0, A1), 0x8000_0000, u32::MAX), 0);
    }

    #[test]
    fn jal_links_and_jumps_relative() {
        let h = one(jal(RA, -8), 0, 0);
        assert_eq!(h.pc, RAM_BASE - 8);
        assert_eq!(h.x(RA as usize), RAM_BASE + 4);
        let h = one(jal(RA, 0x7_FFFE), 0, 0);
        assert_eq!(h.pc, RAM_BASE + 0x7_FFFE);
    }

    #[test]
    fn jalr_reads_its_base_before_linking_and_clears_bit_zero() {
        let h = one(jalr(A0, A0, 3), RAM_BASE + 0x100, 0);
        assert_eq!(h.pc, RAM_BASE + 0x102, "0x103 with bit 0 cleared");
        assert_eq!(h.x(A0 as usize), RAM_BASE + 4);
        assert_illegal(i_type(0, A0, 1, 0, 0x67));
    }

    #[test]
    fn branches_compare_signed_and_unsigned() {
        let m1 = u32::MAX;
        let cases = [
            (BEQ, 5, 5, true),
            (BEQ, 5, 6, false),
            (BNE, 5, 6, true),
            (BLT, m1, 1, true),
            (BLTU, m1, 1, false),
            (BGE, 1, m1, true),
            (BGE, 1, 1, true),
            (BGEU, 1, m1, false),
            (BGEU, m1, m1, true),
        ];
        for (f3, a, b, taken) in cases {
            let h = one(branch(f3, A0, A1, -0x800), a, b);
            let want = if taken {
                RAM_BASE - 0x800
            } else {
                RAM_BASE + 4
            };
            assert_eq!(h.pc, want, "funct3 {f3} a {a:#x} b {b:#x}");
        }
        assert_illegal(branch(2, A0, A1, 8));
        assert_illegal(branch(3, A0, A1, 8));
    }

    #[test]
    fn loads_sign_or_zero_extend() {
        let (mut h, mut ram) = prog(&[
            Ins::W(load(0, A2, A0, 0x100)),
            Ins::W(load(4, S0, A0, 0x100)),
            Ins::W(load(1, S1, A0, 0x100)),
            Ins::W(load(5, T0, A0, 0x100)),
            Ins::W(load(2, T1, A0, 0x100)),
        ]);
        ram.bytes[0x100..0x104].copy_from_slice(&0x1234_8081u32.to_le_bytes());
        h.set_x(A0 as usize, RAM_BASE);
        run(&mut h, &mut ram, 5);
        assert_eq!(h.x(A2 as usize), 0xFFFF_FF81, "lb");
        assert_eq!(h.x(S0 as usize), 0x81, "lbu");
        assert_eq!(h.x(S1 as usize), 0xFFFF_8081, "lh");
        assert_eq!(h.x(T0 as usize), 0x8081, "lhu");
        assert_eq!(h.x(T1 as usize), 0x1234_8081, "lw");
        assert_illegal(load(3, A2, A0, 0));
        assert_illegal(load(6, A2, A0, 0));
    }

    #[test]
    fn stores_write_their_width_only() {
        let (mut h, mut ram) = prog(&[
            Ins::W(store(0, A1, A0, 0x100)),
            Ins::W(store(1, A1, A0, 0x105)),
            Ins::W(store(2, A1, A0, -4)),
        ]);
        h.set_x(A0 as usize, RAM_BASE + 0x200);
        h.set_x(A1 as usize, 0xA1B2_C3D4);
        run(&mut h, &mut ram, 3);
        assert_eq!(&ram.bytes[0x300..0x308], &[0xD4, 0, 0, 0, 0, 0xD4, 0xC3, 0]);
        assert_eq!(&ram.bytes[0x1FC..0x200], &[0xD4, 0xC3, 0xB2, 0xA1]);
        assert_illegal(store(3, A1, A0, 0));
    }

    #[test]
    fn access_faults_report_the_address_and_change_nothing() {
        let h = one(load(2, A2, A0, 4), 0x1000, 0);
        assert_eq!(h.csr(MCAUSE), Exception::LoadAccessFault as u32);
        assert_eq!(h.csr(MTVAL), 0x1004);
        assert_eq!(h.csr(MEPC), RAM_BASE);
        assert_eq!(h.x(A2 as usize), 0);
        let h = one(store(2, A1, A0, -1), 0x2000, 0);
        assert_eq!(h.csr(MCAUSE), Exception::StoreAccessFault as u32);
        assert_eq!(h.csr(MTVAL), 0x1FFF);
        assert_eq!(h.pc, RAM_BASE + 0x800);
    }

    #[test]
    fn unknown_major_opcodes_and_system_functions_are_illegal() {
        assert_illegal(0xFFFF_FFFF);
        assert_illegal(0x0000_007F);
        assert_illegal(0x0000_4073); // SYSTEM funct3 4
        assert_illegal(0x0020_0073); // funct3 0, not one of the four
        assert_illegal(0x0000_200F); // MISC-MEM funct3 2
    }

    #[test]
    fn fence_and_fence_i_are_no_ops() {
        assert_eq!(one(0x0000_000F, 0, 0).pc, RAM_BASE + 4);
        assert_eq!(one(0x0000_100F, 0, 0).pc, RAM_BASE + 4);
    }

    #[test]
    fn ebreak_reports_its_address() {
        let h = one(super::EBREAK, 0, 0);
        assert_eq!(h.csr(MCAUSE), Exception::Breakpoint as u32);
        assert_eq!(h.csr(MTVAL), RAM_BASE);
        assert_eq!(h.csr(MEPC), RAM_BASE);
    }

    #[test]
    fn csrrw_swaps_even_when_rd_is_rs1() {
        let (mut h, mut ram) = prog(&[Ins::W(csr_op(CSRRW, A0, A0, MSCRATCH as u32))]);
        h.set_csr(MSCRATCH, 111);
        h.set_x(A0 as usize, 222);
        h.step(&mut ram);
        assert_eq!(h.x(A0 as usize), 111);
        assert_eq!(h.csr(MSCRATCH), 222);
    }

    #[test]
    fn csrrs_and_csrrc_set_and_clear_bits() {
        let (mut h, mut ram) = prog(&[
            Ins::W(csr_op(CSRRS, A2, A0, MSCRATCH as u32)),
            Ins::W(csr_op(CSRRC, S0, A1, MSCRATCH as u32)),
            Ins::W(csr_op(CSRRSI, S1, 0x1F, MSCRATCH as u32)),
            Ins::W(csr_op(CSRRCI, T0, 0x03, MSCRATCH as u32)),
            Ins::W(csr_op(CSRRWI, T1, 0x15, MSCRATCH as u32)),
        ]);
        h.set_csr(MSCRATCH, 0xF000);
        h.set_x(A0 as usize, 0x0F00);
        h.set_x(A1 as usize, 0xC000);
        run(&mut h, &mut ram, 5);
        assert_eq!(h.x(A2 as usize), 0xF000);
        assert_eq!(h.x(S0 as usize), 0xFF00);
        assert_eq!(h.x(S1 as usize), 0x3F00);
        assert_eq!(h.x(T0 as usize), 0x3F1F);
        assert_eq!(h.x(T1 as usize), 0x3F1C);
        assert_eq!(h.csr(MSCRATCH), 0x15);
    }

    #[test]
    fn reading_a_read_only_csr_is_legal_but_writing_it_is_not() {
        let h = one(csr_op(CSRRS, A2, 0, MHARTID as u32), 0, 0);
        assert_eq!(h.pc, RAM_BASE + 4, "csrrs with rs1 = x0 does not write");
        let h = one(csr_op(CSRRCI, A2, 0, MHARTID as u32), 0, 0);
        assert_eq!(h.pc, RAM_BASE + 4, "csrrci with uimm = 0 does not write");
        assert_illegal(csr_op(CSRRW, A2, A0, MHARTID as u32));
        // A zero *value* in a nonzero register still counts as a write.
        assert_illegal(csr_op(CSRRS, A2, A1, MHARTID as u32));
        let h = one(csr_op(CSRRW, A2, A0, MHARTID as u32), 7, 0);
        assert_eq!(
            h.x(A2 as usize),
            0,
            "the faulting instruction does not link rd"
        );
    }

    /// A bus whose chip implements CSR 0x7E2 as a counter of its reads.
    struct CountingCsr {
        ram: Ram,
        reads: u32,
        written: Option<u32>,
    }

    impl Bus for CountingCsr {
        fn read(&mut self, addr: u32, width: Width) -> Result<u32, BusFault> {
            self.ram.read(addr, width)
        }
        fn write(&mut self, addr: u32, width: Width, value: u32) -> Result<(), BusFault> {
            self.ram.write(addr, width, value)
        }
        fn csr_read(&mut self, addr: u16) -> Option<u32> {
            (addr == 0x7E2).then(|| {
                self.reads += 1;
                self.reads
            })
        }
        fn csr_write(&mut self, addr: u16, value: u32) -> bool {
            if addr == 0x7E2 {
                self.written = Some(value);
            }
            addr == 0x7E2
        }
    }

    #[test]
    fn the_bus_can_take_over_a_csr() {
        let (mut h, ram) = prog(&[
            Ins::W(csr_op(CSRRS, A0, 0, 0x7E2)),
            Ins::W(csr_op(CSRRS, A1, 0, 0x7E2)),
            Ins::W(csr_op(CSRRWI, A2, 9, 0x7E2)),
            Ins::W(csr_op(CSRRW, 0, A1, MSCRATCH as u32)),
            Ins::W(csr_op(CSRRWI, 0, 4, 0x7E2)),
        ]);
        let mut bus = CountingCsr {
            ram,
            reads: 0,
            written: None,
        };
        for _ in 0..5 {
            h.step(&mut bus);
        }
        assert_eq!(h.x(A0 as usize), 1);
        assert_eq!(h.x(A1 as usize), 2);
        assert_eq!(h.x(A2 as usize), 3);
        assert_eq!(bus.written, Some(4));
        assert_eq!(bus.reads, 3, "csrrwi into x0 does not read");
        assert_eq!(h.csr(0x7E2), 0, "the hart's own copy was never touched");
        assert_eq!(h.csr(MSCRATCH), 2, "other CSRs are still the hart's");
    }

    #[test]
    fn mstatus_written_by_software_enables_interrupts() {
        let (mut h, mut ram) = prog(&[Ins::W(csr_op(CSRRSI, 0, MSTATUS_MIE, MSTATUS as u32))]);
        h.step(&mut ram);
        assert!(h.interrupts_enabled());
    }
}

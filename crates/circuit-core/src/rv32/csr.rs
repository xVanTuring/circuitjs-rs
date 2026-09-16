// SPDX-License-Identifier: GPL-2.0-or-later
//! The CSR file of a machine-mode-only RV32IMC hart.
//!
//! Addresses, field positions and write rules are from the privileged spec
//! (20211203), chapter 2 (the CSR address map: the top two bits `0b11` mark a
//! CSR read-only) and chapter 3 (the machine-level CSRs).
//!
//! The machine-level CSRs the hart itself uses have their WARL rules applied.
//! Every other address — physical memory protection, performance counters,
//! vendor-specific CSRs such as the ESP32-C3's `mpcer`/`mpcmr`/`mpccr` at
//! 0x7E0..0x7E2 — reads back what was last written. Software that configures
//! those registers during start-up then carries on, and the SoC model can
//! read them through [`super::Hart::csr`] when one of them starts to matter.
//! Real hardware would raise an illegal-instruction exception for an address
//! it does not implement; firmware built for a real chip never relies on it.

/// `mstatus`: the global interrupt enable and its stack.
pub const MSTATUS: u16 = 0x300;
/// `misa`: base width and extensions.
pub const MISA: u16 = 0x301;
pub const MIE: u16 = 0x304;
/// `mtvec`: trap handler base, low two bits the mode (0 direct, 1 vectored).
pub const MTVEC: u16 = 0x305;
pub const MSCRATCH: u16 = 0x340;
pub const MEPC: u16 = 0x341;
pub const MCAUSE: u16 = 0x342;
pub const MTVAL: u16 = 0x343;
pub const MIP: u16 = 0x344;
pub const MHARTID: u16 = 0xF14;

pub const MSTATUS_MIE: u32 = 1 << 3;
pub const MSTATUS_MPIE: u32 = 1 << 7;
/// `MPP`, bits 12:11. Machine mode is the only mode, so it always reads 0b11.
pub const MSTATUS_MPP: u32 = 3 << 11;

/// `misa` for RV32IMC: MXL = 1 (32-bit) in bits 31:30, then one bit per
/// extension letter — C (bit 2), I (bit 8), M (bit 12).
pub const MISA_RV32IMC: u32 = 0x4000_0000 | 1 << 2 | 1 << 8 | 1 << 12;

/// Every CSR address fits in twelve bits.
const CSR_COUNT: usize = 4096;

pub(super) struct Csrs {
    values: Vec<u32>,
}

/// A write the CSR does not accept: software writing a read-only CSR takes an
/// illegal-instruction exception.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ReadOnly;

impl Csrs {
    pub fn new() -> Self {
        let mut c = Csrs {
            values: vec![0; CSR_COUNT],
        };
        c.force(MSTATUS, MSTATUS_MPP);
        c.force(MISA, MISA_RV32IMC);
        c
    }

    pub fn read(&self, addr: u16) -> u32 {
        self.values[addr as usize & (CSR_COUNT - 1)]
    }

    /// A software write, through the CSR's write rules.
    pub fn write(&mut self, addr: u16, v: u32) -> Result<(), ReadOnly> {
        if addr >> 10 == 0b11 {
            return Err(ReadOnly);
        }
        let v = match addr {
            // Only the enable and its stack exist; MPP is WARL with one legal
            // value.
            MSTATUS => (v & (MSTATUS_MIE | MSTATUS_MPIE)) | MSTATUS_MPP,
            // WARL, and this hart implements a single fixed set: writes are
            // ignored.
            MISA => return Ok(()),
            // Modes 2 and 3 are reserved; keep the vectored bit only.
            MTVEC => v & !2,
            // IALIGN is 16 with the C extension: bit 0 of mepc is always 0.
            MEPC => v & !1,
            _ => v,
        };
        self.force(addr, v);
        Ok(())
    }

    /// Store without the write rules: the hart's own trap entry and return.
    pub fn force(&mut self, addr: u16, v: u32) {
        self.values[addr as usize & (CSR_COUNT - 1)] = v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_csrs_refuse_writes() {
        let mut c = Csrs::new();
        assert_eq!(c.write(MHARTID, 5), Err(ReadOnly));
        assert_eq!(c.write(0xC00, 5), Err(ReadOnly), "cycle is read-only too");
        assert_eq!(c.read(MHARTID), 0);
    }

    #[test]
    fn mstatus_keeps_only_the_enable_its_stack_and_machine_mode() {
        let mut c = Csrs::new();
        c.write(MSTATUS, 0xFFFF_FFFF).unwrap();
        assert_eq!(c.read(MSTATUS), MSTATUS_MIE | MSTATUS_MPIE | MSTATUS_MPP);
        c.write(MSTATUS, 0).unwrap();
        assert_eq!(
            c.read(MSTATUS),
            MSTATUS_MPP,
            "MPP cannot leave machine mode"
        );
    }

    #[test]
    fn misa_ignores_writes() {
        let mut c = Csrs::new();
        c.write(MISA, 0).unwrap();
        assert_eq!(c.read(MISA), 0x4000_1104);
    }

    #[test]
    fn mepc_is_even_and_mtvec_has_no_reserved_mode() {
        let mut c = Csrs::new();
        c.write(MEPC, 0x4000_0003).unwrap();
        assert_eq!(c.read(MEPC), 0x4000_0002);
        c.write(MTVEC, 0x4038_0003).unwrap();
        assert_eq!(c.read(MTVEC), 0x4038_0001);
    }

    #[test]
    fn other_csrs_read_back_what_was_written() {
        let mut c = Csrs::new();
        for addr in [
            MSCRATCH, MCAUSE, MTVAL, MIE, 0x3A0, 0x3B0, 0x7E0, 0x7E1, 0x7E2,
        ] {
            c.write(addr, 0x1234_5678 ^ addr as u32).unwrap();
            assert_eq!(c.read(addr), 0x1234_5678 ^ addr as u32, "csr {addr:#x}");
        }
    }
}

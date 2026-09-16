// SPDX-License-Identifier: GPL-2.0-or-later
//! A 32-bit RISC-V hart: RV32IMC with Zicsr, machine mode only.
//!
//! This is **not** a port of CircuitJS1: the reference simulator has no
//! microcontroller element. The normative sources are *The RISC-V Instruction
//! Set Manual*, Volume I: Unprivileged ISA (20191213) — the base encodings,
//! the M extension's division corner cases, the C extension's expansions —
//! and Volume II: Privileged Architecture (20211203) for the machine-mode
//! CSRs, trap entry, `mret` and `wfi`.
//!
//! The hart knows nothing about a particular chip. Memory and peripherals sit
//! behind the [`Bus`] trait, and interrupts arrive from outside: the SoC model
//! decides *which* line is due (the ESP32-C3's interrupt matrix, priorities
//! and threshold are memory-mapped, not CSRs) and calls
//! [`Hart::take_interrupt`]. Everything else — the instruction set, the CSR
//! file, exceptions — is here.
//!
//! # Reproducibility
//!
//! Integer arithmetic only, no clock, no randomness: the same program on the
//! same bus executes the same instruction sequence on every platform.
//!
//! # Layout
//!
//! | module | contents |
//! |---|---|
//! | `exec` | the 32-bit decoder and executor (I, M, Zicsr, `SYSTEM`) |
//! | `compressed` | the C extension, expanded into the 32-bit instruction it abbreviates |
//! | `csr` | the CSR file and its write rules |

mod compressed;
mod csr;
mod exec;

#[cfg(test)]
pub(crate) mod testutil;

pub use csr::{
    MCAUSE, MEPC, MHARTID, MIE, MIP, MISA, MISA_RV32IMC, MSCRATCH, MSTATUS, MSTATUS_MIE,
    MSTATUS_MPIE, MSTATUS_MPP, MTVAL, MTVEC,
};

use csr::Csrs;

/// The size of one bus access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    Byte = 1,
    Half = 2,
    Word = 4,
}

/// A bus access nothing answered. The hart turns it into the access-fault
/// exception that matches what it was doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BusFault;

/// Memory and peripherals, as the hart sees them: little-endian, 32-bit
/// addressed. `&mut self` on reads because peripheral registers may change
/// when read.
pub trait Bus {
    fn read(&mut self, addr: u32, width: Width) -> Result<u32, BusFault>;
    fn write(&mut self, addr: u32, width: Width, value: u32) -> Result<(), BusFault>;

    /// Fetch sixteen bits of an instruction. With the C extension every
    /// instruction starts on a 16-bit boundary and its length is known only
    /// after the first half is read, so fetches come in halves. A bus can
    /// override this to give instruction memory a faster path.
    fn fetch16(&mut self, addr: u32) -> Result<u16, BusFault> {
        self.read(addr, Width::Half).map(|v| v as u16)
    }

    /// A CSR the chip implements itself — a vendor counter that has to follow
    /// the chip's clock, say — or `None` to leave it to the hart's CSR file.
    fn csr_read(&mut self, _addr: u16) -> Option<u32> {
        None
    }

    /// A write to a CSR the chip implements itself; `false` leaves it to the
    /// hart's CSR file.
    fn csr_write(&mut self, _addr: u16, _value: u32) -> bool {
        false
    }
}

/// Synchronous exceptions, numbered as `mcause` reports them (privileged spec
/// table 3.6). Misaligned instruction addresses cannot happen: with the C
/// extension every even address is a valid instruction boundary, and `jalr`
/// clears bit 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exception {
    InstructionAccessFault = 1,
    IllegalInstruction = 2,
    Breakpoint = 3,
    LoadAccessFault = 5,
    StoreAccessFault = 7,
    EcallFromM = 11,
}

/// `mcause`'s interrupt bit.
pub const MCAUSE_INTERRUPT: u32 = 0x8000_0000;

/// One RV32IMC hart in machine mode.
pub struct Hart {
    /// The integer registers. `x[0]` is kept at zero by every write path.
    x: [u32; 32],
    pub pc: u32,
    csrs: Csrs,
    /// Set by `wfi`, cleared when an interrupt is taken or the host calls
    /// [`Hart::wake`]. While it is set [`Hart::step`] does nothing, so the
    /// host can skip ahead to the next interrupt.
    pub waiting: bool,
}

impl Default for Hart {
    fn default() -> Self {
        Self::new()
    }
}

impl Hart {
    /// A hart out of reset: registers zero, `pc` zero, interrupts disabled,
    /// running in machine mode. The host sets `pc` to its reset vector.
    pub fn new() -> Self {
        Hart {
            x: [0; 32],
            pc: 0,
            csrs: Csrs::new(),
            waiting: false,
        }
    }

    /// Integer register `i`.
    pub fn x(&self, i: usize) -> u32 {
        self.x[i]
    }

    /// Set integer register `i`; writes to `x0` are discarded.
    pub fn set_x(&mut self, i: usize, v: u32) {
        if i != 0 {
            self.x[i] = v;
        }
    }

    /// A CSR as software reads it.
    pub fn csr(&self, addr: u16) -> u32 {
        self.csrs.read(addr)
    }

    /// Write a CSR through its write rules, as software would (read-only
    /// CSRs ignore the host too).
    pub fn set_csr(&mut self, addr: u16, v: u32) {
        let _ = self.csrs.write(addr, v);
    }

    /// Whether `mstatus.MIE` lets interrupts in.
    pub fn interrupts_enabled(&self) -> bool {
        self.csrs.read(MSTATUS) & MSTATUS_MIE != 0
    }

    /// Execute one instruction, or nothing while waiting for an interrupt.
    pub fn step<B: Bus>(&mut self, bus: &mut B) {
        if self.waiting {
            return;
        }
        let pc = self.pc;
        let lo = match bus.fetch16(pc) {
            Ok(v) => v,
            Err(BusFault) => return self.trap(Exception::InstructionAccessFault, pc),
        };
        if lo & 3 != 3 {
            return self.exec_compressed(bus, lo);
        }
        let next = pc.wrapping_add(2);
        let hi = match bus.fetch16(next) {
            Ok(v) => v,
            Err(BusFault) => return self.trap(Exception::InstructionAccessFault, next),
        };
        self.exec(bus, (hi as u32) << 16 | lo as u32, 4);
    }

    /// Clear a `wfi` wait without taking an interrupt: the hart resumes at
    /// the instruction after the `wfi`. The privileged spec wakes a hart on
    /// any interrupt that is pending and enabled, whether or not `mstatus.MIE`
    /// lets it be taken.
    pub fn wake(&mut self) {
        self.waiting = false;
    }

    /// Enter the handler for interrupt `cause` if `mstatus.MIE` allows it.
    /// In vectored mode (`mtvec` mode 1) the handler is `base + 4 * cause`,
    /// otherwise `base`. Returns whether the interrupt was taken.
    pub fn take_interrupt(&mut self, cause: u32) -> bool {
        if !self.interrupts_enabled() {
            return false;
        }
        self.waiting = false;
        let tvec = self.csrs.read(MTVEC);
        let base = tvec & !3;
        let target = if tvec & 3 == 1 {
            base.wrapping_add(4 * cause)
        } else {
            base
        };
        self.enter_trap(MCAUSE_INTERRUPT | cause, 0, target);
        true
    }

    /// Raise a synchronous exception at the current `pc`.
    fn trap(&mut self, e: Exception, tval: u32) {
        let base = self.csrs.read(MTVEC) & !3;
        self.enter_trap(e as u32, tval, base);
    }

    /// Trap entry (privileged spec §3.1.6.1, §3.1.14–§3.1.16): the
    /// interrupted `pc` goes to `mepc`, `MIE` is stacked into `MPIE` and
    /// cleared, `MPP` records machine mode.
    fn enter_trap(&mut self, cause: u32, tval: u32, target: u32) {
        let status = self.csrs.read(MSTATUS);
        let mpie = if status & MSTATUS_MIE != 0 {
            MSTATUS_MPIE
        } else {
            0
        };
        self.csrs.force(
            MSTATUS,
            (status & !(MSTATUS_MIE | MSTATUS_MPIE)) | mpie | MSTATUS_MPP,
        );
        self.csrs.force(MEPC, self.pc);
        self.csrs.force(MCAUSE, cause);
        self.csrs.force(MTVAL, tval);
        self.pc = target;
    }

    /// `mret`: back to `mepc`, `MIE` restored from `MPIE`, `MPIE` set.
    fn mret(&mut self) {
        let status = self.csrs.read(MSTATUS);
        let mie = if status & MSTATUS_MPIE != 0 {
            MSTATUS_MIE
        } else {
            0
        };
        self.csrs.force(
            MSTATUS,
            (status & !MSTATUS_MIE) | mie | MSTATUS_MPIE | MSTATUS_MPP,
        );
        self.pc = self.csrs.read(MEPC);
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::*;
    use super::*;

    #[test]
    fn a_fresh_hart_is_in_machine_mode_with_interrupts_off() {
        let h = Hart::new();
        assert_eq!(h.pc, 0);
        assert!(!h.interrupts_enabled());
        // MPP is WARL and machine mode is the only mode: it reads 0b11.
        assert_eq!(h.csr(MSTATUS) & MSTATUS_MPP, MSTATUS_MPP);
        assert_eq!(h.csr(MISA), MISA_RV32IMC);
        assert_eq!(h.csr(MHARTID), 0);
    }

    #[test]
    fn x0_stays_zero() {
        let (mut h, mut ram) = prog(&[Ins::W(addi(0, 0, 5)), Ins::C(c_li(0, 7))]);
        run(&mut h, &mut ram, 2);
        assert_eq!(h.x(0), 0);
        assert_eq!(h.pc, RAM_BASE + 6);
    }

    #[test]
    fn fetch_outside_memory_is_an_instruction_access_fault() {
        let (mut h, mut ram) = prog(&[]);
        h.set_csr(MTVEC, RAM_BASE + 0x100);
        h.pc = 0x1000;
        h.step(&mut ram);
        assert_eq!(h.csr(MCAUSE), Exception::InstructionAccessFault as u32);
        assert_eq!(h.csr(MEPC), 0x1000);
        assert_eq!(h.csr(MTVAL), 0x1000);
        assert_eq!(h.pc, RAM_BASE + 0x100);
    }

    #[test]
    fn a_32_bit_instruction_straddling_the_end_of_memory_faults_on_its_second_half() {
        let (mut h, mut ram) = prog(&[]);
        let last = RAM_BASE + RAM_SIZE as u32 - 2;
        ram.bytes[RAM_SIZE - 2..].copy_from_slice(&(NOP as u16).to_le_bytes());
        h.pc = last;
        h.step(&mut ram);
        assert_eq!(h.csr(MCAUSE), Exception::InstructionAccessFault as u32);
        // mepc is the instruction; mtval is the half that could not be read.
        assert_eq!(h.csr(MEPC), last);
        assert_eq!(h.csr(MTVAL), last + 2);
    }

    #[test]
    fn ecall_traps_to_mtvec_and_mret_returns_with_interrupts_restored() {
        let (mut h, mut ram) = prog(&[Ins::W(ECALL), Ins::W(NOP)]);
        // Handler at +0x40: mepc += 4; mret.
        let handler = [
            csr_op(CSRRS, T0, 0, MEPC as u32),
            addi(T0, T0, 4),
            csr_op(CSRRW, 0, T0, MEPC as u32),
            MRET,
        ];
        for (i, w) in handler.iter().enumerate() {
            ram.bytes[0x40 + 4 * i..0x44 + 4 * i].copy_from_slice(&w.to_le_bytes());
        }
        h.set_csr(MTVEC, RAM_BASE + 0x40);
        h.set_csr(MSTATUS, MSTATUS_MIE);
        h.step(&mut ram);
        assert_eq!(h.pc, RAM_BASE + 0x40);
        assert_eq!(h.csr(MCAUSE), 11);
        assert_eq!(h.csr(MEPC), RAM_BASE, "mepc is the ecall itself");
        assert_eq!(h.csr(MTVAL), 0);
        assert!(!h.interrupts_enabled(), "trap entry clears MIE");
        assert_ne!(h.csr(MSTATUS) & MSTATUS_MPIE, 0, "and stacks it in MPIE");
        run(&mut h, &mut ram, 4);
        assert_eq!(h.pc, RAM_BASE + 4);
        assert!(h.interrupts_enabled(), "mret restores MIE from MPIE");
        assert_ne!(h.csr(MSTATUS) & MSTATUS_MPIE, 0, "and sets MPIE");
    }

    #[test]
    fn mret_with_mpie_clear_leaves_interrupts_off() {
        let (mut h, mut ram) = prog(&[Ins::W(MRET)]);
        h.set_csr(MEPC, RAM_BASE + 0x20);
        h.set_csr(MSTATUS, MSTATUS_MIE); // MPIE clear
        h.step(&mut ram);
        assert_eq!(h.pc, RAM_BASE + 0x20);
        assert!(!h.interrupts_enabled());
    }

    #[test]
    fn interrupts_vector_by_cause_in_vectored_mode() {
        let (mut h, _) = prog(&[]);
        h.pc = RAM_BASE + 0x1234;
        h.set_csr(MTVEC, (RAM_BASE + 0x100) | 1);
        assert!(!h.take_interrupt(7), "MIE clear: not taken");
        assert_eq!(h.pc, RAM_BASE + 0x1234);
        h.set_csr(MSTATUS, MSTATUS_MIE);
        assert!(h.take_interrupt(7));
        assert_eq!(h.pc, RAM_BASE + 0x100 + 4 * 7);
        assert_eq!(h.csr(MCAUSE), 0x8000_0007);
        assert_eq!(h.csr(MEPC), RAM_BASE + 0x1234);
        assert!(!h.interrupts_enabled());
    }

    #[test]
    fn interrupts_all_enter_at_base_in_direct_mode() {
        let (mut h, _) = prog(&[]);
        h.set_csr(MTVEC, RAM_BASE + 0x100);
        h.set_csr(MSTATUS, MSTATUS_MIE);
        assert!(h.take_interrupt(5));
        assert_eq!(h.pc, RAM_BASE + 0x100);
    }

    #[test]
    fn exceptions_enter_at_base_even_in_vectored_mode() {
        let (mut h, mut ram) = prog(&[Ins::W(EBREAK)]);
        h.set_csr(MTVEC, (RAM_BASE + 0x100) | 1);
        h.step(&mut ram);
        assert_eq!(h.pc, RAM_BASE + 0x100);
        assert_eq!(h.csr(MCAUSE), Exception::Breakpoint as u32);
    }

    #[test]
    fn wfi_parks_the_hart_until_an_interrupt_and_mepc_is_the_next_instruction() {
        let (mut h, mut ram) = prog(&[Ins::W(WFI), Ins::W(NOP)]);
        h.set_csr(MTVEC, RAM_BASE + 0x100);
        h.set_csr(MSTATUS, MSTATUS_MIE);
        h.step(&mut ram);
        assert!(h.waiting);
        assert_eq!(h.pc, RAM_BASE + 4);
        run(&mut h, &mut ram, 10);
        assert_eq!(h.pc, RAM_BASE + 4, "a waiting hart executes nothing");
        assert!(h.take_interrupt(3));
        assert!(!h.waiting);
        assert_eq!(h.csr(MEPC), RAM_BASE + 4);
    }

    #[test]
    fn wake_resumes_after_wfi_without_a_trap() {
        let (mut h, mut ram) = prog(&[Ins::W(WFI), Ins::W(addi(A0, 0, 9))]);
        h.step(&mut ram);
        assert!(h.waiting);
        h.wake();
        h.step(&mut ram);
        assert_eq!(h.x(A0 as usize), 9);
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! Flash self-programming (`SPM`) and `SPMCSR` (`0x57`), modelled from the
//! ATmega328P datasheet §27 ("Boot Loader Support — Read-While-Write
//! Self-Programming") and checked against `avr-libc`'s `<avr/boot.h>`.
//!
//! Supported operations (all guarded by the hardware's 4-cycle window after
//! writing `SPMCSR` with `SPMEN` set):
//! - Fill the 128-byte (64-word) temporary page buffer (`SPMEN` alone + `SPM`).
//! - Page erase (`PGERS | SPMEN` + `SPM`, 4.5 ms / 72 000 cycles at 16 MHz).
//! - Page write (`PGWRT | SPMEN` + `SPM`, 4.5 ms; bitwise AND programming into
//!   flash, then clears the temporary buffer).
//! - Re-enable the RWW section (`RWWSRE | SPMEN` + `SPM`, clears `RWWSB` and
//!   the temporary buffer).
//! - Boot lock bits write (`BLBSET | SPMEN` + `SPM`) and fuse/lock bit read
//!   (`BLBSET | SPMEN` + `LPM`).
//! - Device signature row read (`SIGRD | SPMEN` + `LPM`: `1E 95 0F` for the
//!   ATmega328P plus the RC oscillator calibration byte at `0x0001`).
//! - `SPM_READY` level-based interrupt (vector 25: asserted whenever `SPMIE`
//!   is set and `SPMEN` is clear).

use super::*;

/// `SPMCSR` data address on ATmega328P (I/O `0x37` + `0x20`).
pub const SPMCSR: usize = 0x57;

/// ATmega328P flash page size: 128 bytes = 64 instruction words.
pub const SPM_PAGE_BYTES: usize = 128;
pub const SPM_PAGE_WORDS: usize = SPM_PAGE_BYTES / 2;

/// `SPMCSR` bit masks (from `avr/iom328p.h`).
pub const SPMEN: u8 = 1 << 0;
pub const PGERS: u8 = 1 << 1;
pub const PGWRT: u8 = 1 << 2;
pub const BLBSET: u8 = 1 << 3;
pub const RWWSRE: u8 = 1 << 4;
pub const SIGRD: u8 = 1 << 5;
pub const RWWSB: u8 = 1 << 6;
pub const SPMIE: u8 = 1 << 7;

/// Command/strobe bits in `SPMCSR` cleared when an operation completes or the
/// 4-cycle window expires.
const SPM_ACTION_MASK: u8 = SPMEN | PGERS | PGWRT | BLBSET | RWWSRE | SIGRD;

/// Window length from `write_spmcsr` (which executes before the store's own
/// 1–2 cycles are added to `self.cycles`): `OUT` (1 cycle) + 3 `NOP`s (3
/// cycles) = 4 cycles still open; the 4th `NOP` (5 cycles total) expires it.
const SPM_WINDOW: u64 = 5;

/// Typical/max page erase or page write duration (4.5 ms at 16 MHz, datasheet
/// Table 27-10).
pub const SPM_OP_CYCLES: u64 = 72_000;

/// ATmega328P signature bytes and Arduino Uno default fuse bytes.
const SIGNATURE_0: u8 = 0x1E;
const OSCCAL_SIG: u8 = 0x9A;
const SIGNATURE_1: u8 = 0x95;
const SIGNATURE_2: u8 = 0x0F;
const FUSE_LOW: u8 = 0xFF;
const FUSE_EXT: u8 = 0xFD;
const FUSE_HIGH: u8 = 0xDE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpmOp {
    Erase,
    Write,
}

#[derive(Clone)]
pub(super) struct SpmState {
    page_buf: [u16; SPM_PAGE_WORDS],
    lock_bits: u8,
    window_until: u64,
    op: Option<SpmOp>,
    op_page: usize,
    op_done: Option<u64>,
}

impl Default for SpmState {
    fn default() -> Self {
        SpmState {
            page_buf: [0xFFFF; SPM_PAGE_WORDS],
            lock_bits: 0xFF,
            window_until: 0,
            op: None,
            op_page: 0,
            op_done: None,
        }
    }
}

impl Avr {
    /// Write to `SPMCSR` (`0x57`). `SPMIE` is plain read/write; `RWWSB` is
    /// hardware read-only; writing `SPMEN` while idle opens the 4-cycle window
    /// for `SPM` (or `LPM` when `SIGRD` or `BLBSET` is set).
    pub(super) fn write_spmcsr(&mut self, value: u8) {
        let rwwsb = self.data[SPMCSR] & RWWSB;
        let spmie = value & SPMIE;
        if self.spm.op_done.is_some() {
            // An erase or write is running: keep SPMEN and the active action
            // bits until hardware clears them on completion; only SPMIE updates.
            self.data[SPMCSR] = (self.data[SPMCSR] & !SPMIE) | spmie;
            return;
        }
        if value & SPMEN != 0 {
            self.spm.window_until = self.cycles + SPM_WINDOW;
            self.data[SPMCSR] = spmie | rwwsb | (value & SPM_ACTION_MASK);
        } else {
            self.spm.window_until = 0;
            self.data[SPMCSR] = spmie | rwwsb;
        }
    }

    /// Execute the `SPM` instruction (`0x95E8` or `0x95F8` with Z post-increment).
    pub(super) fn execute_spm(&mut self, post_inc: bool) {
        if self.spm.op_done.is_some() || self.cycles >= self.spm.window_until {
            return;
        }
        let csr = self.data[SPMCSR];
        if csr & SPMEN == 0 {
            return;
        }
        self.spm.window_until = 0;
        let z = self.reg16(30) as usize;
        let word_addr = (z >> 1) & (FLASH_WORDS - 1);
        let page_base = word_addr & !(SPM_PAGE_WORDS - 1);

        if csr & PGERS != 0 {
            self.spm.op = Some(SpmOp::Erase);
            self.spm.op_page = page_base;
            self.spm.op_done = Some(self.cycles + SPM_OP_CYCLES);
            self.data[SPMCSR] |= RWWSB | SPMEN;
        } else if csr & PGWRT != 0 {
            self.spm.op = Some(SpmOp::Write);
            self.spm.op_page = page_base;
            self.spm.op_done = Some(self.cycles + SPM_OP_CYCLES);
            self.data[SPMCSR] |= RWWSB | SPMEN;
        } else if csr & RWWSRE != 0 {
            self.spm.page_buf.fill(0xFFFF);
            self.data[SPMCSR] &= !(SPM_ACTION_MASK | RWWSB);
        } else if csr & BLBSET != 0 {
            // Lock bits can only be programmed from 1 to 0; bits 7..6 stay 1.
            self.spm.lock_bits &= self.reg(0) | 0xC0;
            self.data[SPMCSR] &= !SPM_ACTION_MASK;
        } else {
            // SPMEN alone: load r1:r0 into the temporary page buffer at Z[6:1].
            let slot = word_addr & (SPM_PAGE_WORDS - 1);
            let word = u16::from_le_bytes([self.reg(0), self.reg(1)]);
            self.spm.page_buf[slot] = word;
            self.data[SPMCSR] &= !SPM_ACTION_MASK;
        }

        if post_inc {
            self.set_reg16(30, (z as u16).wrapping_add(2));
        }
    }

    /// Byte read performed by `LPM` / `ELPM`: intercepts signature-row reads
    /// (`SIGRD | SPMEN`) and fuse/lock-bit reads (`BLBSET | SPMEN`) while the
    /// 4-cycle `SPMCSR` window is open, otherwise reads program flash normally.
    pub(super) fn lpm_read_byte(&mut self, z: usize) -> u8 {
        if self.spm.op_done.is_none() && self.cycles < self.spm.window_until {
            let csr = self.data[SPMCSR];
            if csr & (SIGRD | SPMEN) == (SIGRD | SPMEN) {
                self.spm.window_until = 0;
                self.data[SPMCSR] &= !SPM_ACTION_MASK;
                return match z & 0x1F {
                    0x00 => SIGNATURE_0,
                    0x01 => OSCCAL_SIG,
                    0x02 => SIGNATURE_1,
                    0x04 => SIGNATURE_2,
                    _ => 0xFF,
                };
            }
            if csr & (BLBSET | SPMEN) == (BLBSET | SPMEN) {
                self.spm.window_until = 0;
                self.data[SPMCSR] &= !SPM_ACTION_MASK;
                return match z {
                    0x0000 => FUSE_LOW,
                    0x0001 => self.spm.lock_bits,
                    0x0002 => FUSE_EXT,
                    0x0003 => FUSE_HIGH,
                    _ => 0xFF,
                };
            }
        }
        self.flash_byte(z)
    }

    /// `SPM_READY` (vector 25) is level-based: asserted whenever `SPMIE` is
    /// enabled and `SPMEN` is clear.
    pub(super) fn spm_ready_irq(&self, v: u32) -> bool {
        v == VEC_SPM_READY
            && self.read_data(SPMCSR) & SPMIE != 0
            && self.read_data(SPMCSR) & SPMEN == 0
    }

    /// Reset aborts any in-flight page operation and clears the temporary page
    /// buffer, while preserving non-volatile flash and lock bits.
    pub(super) fn reset_spm(&mut self) {
        let lock_bits = self.spm.lock_bits;
        self.spm = SpmState::default();
        self.spm.lock_bits = lock_bits;
        self.data[SPMCSR] = 0;
    }

    /// Advance the 4-cycle window and timed page erase/write operations.
    pub(super) fn tick_spm(&mut self) {
        if self.spm.op_done.is_none()
            && self.spm.window_until != 0
            && self.cycles >= self.spm.window_until
        {
            self.spm.window_until = 0;
            self.data[SPMCSR] &= !SPM_ACTION_MASK;
        }
        if let Some(done) = self.spm.op_done {
            if self.cycles >= done {
                let base = self.spm.op_page;
                match self.spm.op {
                    Some(SpmOp::Erase) => {
                        for i in 0..SPM_PAGE_WORDS {
                            self.flash[(base + i) & (FLASH_WORDS - 1)] = 0xFFFF;
                        }
                    }
                    Some(SpmOp::Write) => {
                        for i in 0..SPM_PAGE_WORDS {
                            self.flash[(base + i) & (FLASH_WORDS - 1)] &= self.spm.page_buf[i];
                        }
                        self.spm.page_buf.fill(0xFFFF);
                    }
                    None => {}
                }
                self.spm.op = None;
                self.spm.op_done = None;
                self.data[SPMCSR] &= !SPM_ACTION_MASK;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avr::testutil::*;

    const SPM: u16 = 0x95E8;
    const LPM_R16_Z: u16 = 0x9000 | (16 << 4) | 4;

    /// `OUT SPMCSR, r` (I/O 0x37).
    fn out_spmcsr(r: u16) -> u16 {
        let a = 0x37u16;
        0xB800 | ((a & 0x30) << 5) | ((r & 0x1F) << 4) | (a & 0x0F)
    }

    /// `STS SPMCSR, r` (two-word store, as `avr/boot.h` emits).
    fn sts_spmcsr(r: u16) -> [u16; 2] {
        [0x9200 | ((r & 0x1F) << 4), SPMCSR as u16]
    }

    #[test]
    fn spm_fills_buffer_erases_writes_and_reenables_rww() {
        // Target page 4 -> word 256 -> byte address 512 (0x0200).
        let page_word = 4 * SPM_PAGE_WORDS;
        let page_byte = (page_word * 2) as u16;

        let mut code = vec![
            // Seed target flash with non-FF data before erasing.
            // 1. Erase page 4: Z = 0x0200, OUT SPMCSR = PGERS|SPMEN, SPM.
            ldi(30, page_byte & 0xFF),
            ldi(31, page_byte >> 8),
            ldi(16, u16::from(PGERS | SPMEN)),
            out_spmcsr(16),
            SPM,
        ];
        let mut avr = prog(&code);
        avr.flash[page_word] = 0x1234;
        avr.flash[page_word + 1] = 0x5678;

        // Run the 5 instructions (5 cycles).
        avr.run(5);
        assert_ne!(avr.read_data(SPMCSR) & SPMEN, 0, "erase in flight");
        assert_ne!(avr.read_data(SPMCSR) & RWWSB, 0, "RWW section busy");
        assert_eq!(avr.flash[page_word], 0x1234, "not erased before 4.5 ms");

        // Just short of 4.5 ms, still busy; one more cycle completes erase.
        avr.run(SPM_OP_CYCLES - 2);
        assert_ne!(avr.read_data(SPMCSR) & SPMEN, 0);
        avr.run(2);
        assert_eq!(avr.read_data(SPMCSR) & SPMEN, 0, "erase finished");
        assert_ne!(avr.read_data(SPMCSR) & RWWSB, 0, "RWWSB waits for RWWSRE");
        assert_eq!(avr.flash[page_word], 0xFFFF);
        assert_eq!(avr.flash[page_word + 1], 0xFFFF);

        // 2. Fill temporary buffer words 0 and 1 via STS + SPM (avr/boot.h sequence),
        // then write page 4, then re-enable RWW.
        let sts16 = sts_spmcsr(16);
        code = vec![
            // Word 0 = 0xCAFE at byte 0x0200.
            ldi(16, 0xFE),
            rr(0x2C00, 0, 16), // mov r0, r16
            ldi(16, 0xCA),
            rr(0x2C00, 1, 16), // mov r1, r16
            ldi(30, page_byte & 0xFF),
            ldi(31, page_byte >> 8),
            ldi(16, u16::from(SPMEN)),
            sts16[0],
            sts16[1],
            SPM,
            // Word 1 = 0xBEEF at byte 0x0202.
            ldi(16, 0xEF),
            rr(0x2C00, 0, 16),
            ldi(16, 0xBE),
            rr(0x2C00, 1, 16),
            ldi(30, (page_byte + 2) & 0xFF),
            ldi(31, (page_byte + 2) >> 8),
            ldi(16, u16::from(SPMEN)),
            sts16[0],
            sts16[1],
            SPM,
            // Write page 4.
            ldi(30, page_byte & 0xFF),
            ldi(31, page_byte >> 8),
            ldi(16, u16::from(PGWRT | SPMEN)),
            sts16[0],
            sts16[1],
            SPM,
        ];
        for (i, &w) in code.iter().enumerate() {
            avr.flash[i] = w;
        }
        avr.pc = 0;
        avr.run(40);
        assert_ne!(avr.read_data(SPMCSR) & SPMEN, 0, "page write in flight");
        assert_eq!(avr.flash[page_word], 0xFFFF, "not programmed until 4.5 ms");

        avr.run(SPM_OP_CYCLES);
        assert_eq!(avr.read_data(SPMCSR) & SPMEN, 0);
        assert_eq!(avr.flash[page_word], 0xCAFE);
        assert_eq!(avr.flash[page_word + 1], 0xBEEF);
        assert_eq!(avr.flash[page_word + 2], 0xFFFF);

        // 3. Re-enable RWW (RWWSRE | SPMEN + SPM) clears RWWSB, and LPM reads back.
        let rww = [
            ldi(16, u16::from(RWWSRE | SPMEN)),
            out_spmcsr(16),
            SPM,
            ldi(30, page_byte & 0xFF),
            ldi(31, page_byte >> 8),
            LPM_R16_Z,
            0xCFFF, // rjmp .
        ];
        for (i, &w) in rww.iter().enumerate() {
            avr.flash[i] = w;
        }
        avr.pc = 0;
        avr.run(10);
        assert_eq!(avr.read_data(SPMCSR) & RWWSB, 0, "RWW re-enabled");
        assert_eq!(avr.reg(16), 0xFE, "LPM reads low byte of 0xCAFE");
    }

    #[test]
    fn spm_window_expires_after_four_cycles() {
        let page_byte = (4 * SPM_PAGE_WORDS * 2) as u16;
        // OUT SPMCSR (1 cycle) + 4 NOPs (4 cycles) -> window expired before SPM!
        let mut avr = prog(&[
            ldi(30, page_byte & 0xFF),
            ldi(31, page_byte >> 8),
            ldi(16, u16::from(PGERS | SPMEN)),
            out_spmcsr(16),
            0x0000,
            0x0000,
            0x0000,
            0x0000,
            SPM,
        ]);
        avr.flash[4 * SPM_PAGE_WORDS] = 0x1234;
        avr.run(10);
        assert_eq!(avr.read_data(SPMCSR) & SPMEN, 0, "window already closed");
        avr.run(SPM_OP_CYCLES);
        assert_eq!(
            avr.flash[4 * SPM_PAGE_WORDS],
            0x1234,
            "flash untouched when SPM arrived too late"
        );
    }

    #[test]
    fn lpm_reads_signature_row_fuses_and_lock_bits() {
        let sts17 = sts_spmcsr(17);
        let read_special = |avr: &mut Avr, csr: u8, addr: u16| -> u8 {
            let code = [
                ldi(30, addr & 0xFF),
                ldi(31, addr >> 8),
                ldi(17, u16::from(csr)),
                sts17[0],
                sts17[1],
                LPM_R16_Z,
            ];
            for (i, &w) in code.iter().enumerate() {
                avr.flash[i] = w;
            }
            avr.pc = 0;
            avr.run(10);
            avr.reg(16)
        };

        let mut avr = nops();
        // ATmega328P signature: 0x1E 0x95 0x0F at 0x0000, 0x0002, 0x0004.
        assert_eq!(read_special(&mut avr, SIGRD | SPMEN, 0x0000), 0x1E);
        assert_eq!(read_special(&mut avr, SIGRD | SPMEN, 0x0002), 0x95);
        assert_eq!(read_special(&mut avr, SIGRD | SPMEN, 0x0004), 0x0F);
        assert_eq!(read_special(&mut avr, SIGRD | SPMEN, 0x0001), OSCCAL_SIG);

        // Fuse & lock bits via BLBSET | SPMEN + LPM.
        assert_eq!(read_special(&mut avr, BLBSET | SPMEN, 0x0000), FUSE_LOW);
        assert_eq!(read_special(&mut avr, BLBSET | SPMEN, 0x0001), 0xFF);
        assert_eq!(read_special(&mut avr, BLBSET | SPMEN, 0x0002), FUSE_EXT);
        assert_eq!(read_special(&mut avr, BLBSET | SPMEN, 0x0003), FUSE_HIGH);

        // Write lock bits (BLBSET | SPMEN + SPM with r0 = 0xCF) and verify
        // they survive CPU reset.
        let set_lock = [
            ldi(16, 0xCF),
            rr(0x2C00, 0, 16), // mov r0, r16
            ldi(17, u16::from(BLBSET | SPMEN)),
            out_spmcsr(17),
            SPM,
        ];
        for (i, &w) in set_lock.iter().enumerate() {
            avr.flash[i] = w;
        }
        avr.pc = 0;
        avr.run(6);
        avr.reset_cpu();
        assert_eq!(read_special(&mut avr, BLBSET | SPMEN, 0x0001), 0xCF);
    }

    #[test]
    fn spm_ready_interrupt_is_level_based_and_vectors_to_25() {
        let page_byte = (6 * SPM_PAGE_WORDS * 2) as u16;
        let mut avr = prog(&[
            ldi(30, page_byte & 0xFF),
            ldi(31, page_byte >> 8),
            ldi(16, u16::from(SPMIE | PGERS | SPMEN)),
            out_spmcsr(16),
            SPM,
            SEI,
            0xCFFF, // rjmp . (wait for SPM_READY interrupt)
        ]);
        // Vector 25 -> word 50: clear SPMIE and record r20 = 0x42, then RETI.
        let vec = (VEC_SPM_READY * u32::from(VECTOR_STRIDE_WORDS)) as usize;
        avr.flash[vec] = ldi(20, 0x42);
        avr.flash[vec + 1] = ldi(16, 0);
        avr.flash[vec + 2] = out_spmcsr(16);
        avr.flash[vec + 3] = RETI;

        // Start erase + enable global interrupts; interrupt must stay silent while busy.
        avr.run(10);
        assert_ne!(avr.read_data(SPMCSR) & SPMEN, 0);
        assert!(!avr.peripheral_irq(VEC_SPM_READY));
        assert_eq!(avr.reg(20), 0);

        // Wait past 4.5 ms: SPMEN clears, SPM_READY vectors to word 50 and runs ISR.
        avr.run(SPM_OP_CYCLES + 20);
        assert_eq!(avr.read_data(SPMCSR) & SPMEN, 0);
        assert_eq!(avr.reg(20), 0x42, "SPM_READY ISR ran once erase completed");
        assert!(!avr.peripheral_irq(VEC_SPM_READY), "ISR cleared SPMIE");
    }
}

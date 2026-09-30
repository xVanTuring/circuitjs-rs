// SPDX-License-Identifier: GPL-2.0-or-later
//! The SPI master.
//!
//! There is no external slave: a transfer shifts the byte sent back into the
//! receive register, the MOSI-to-MISO jumper of a bench loopback. That is the
//! one wiring that makes a master's transfers observable without inventing a
//! device, and it is what a sketch reading `SPDR` after `SPIF` sees.

use super::*;

/// SPI registers, data addresses (ATmega328P).
pub const SPCR: usize = 0x4C;
pub const SPSR: usize = 0x4D;
pub const SPDR: usize = 0x4E;

/// `SPCR` bits.
const SPR0: u8 = 1 << 0;
const SPR1: u8 = 1 << 1;
const MSTR: u8 = 1 << 4;
const SPE: u8 = 1 << 6;
const SPIE: u8 = 1 << 7;

/// `SPSR` bits.
pub(super) const SPI2X: u8 = 1 << 0;
pub(super) const WCOL: u8 = 1 << 6;
pub(super) const SPIF: u8 = 1 << 7;

/// CPU cycles per SCK period, from the datasheet's divider table: `SPI2X`
/// halves whatever `SPR1:SPR0` selects (4, 16, 64, 128).
fn spi_clock_div(spcr: u8, spsr: u8) -> u64 {
    let base = match spcr & (SPR1 | SPR0) {
        0 => 4,
        SPR0 => 16,
        SPR1 => 64,
        _ => 128,
    };
    if spsr & SPI2X != 0 {
        base / 2
    } else {
        base
    }
}

/// The transfer in flight, and the state of the datasheet's flag-clearing
/// sequence (read `SPSR`, then access `SPDR`).
#[derive(Clone, Copy, Default)]
pub(super) struct SpiState {
    /// Cycle the transfer in flight finishes at; the divider was latched when
    /// it started, so this is the whole of what it needs.
    done: Option<u64>,
    /// A program read `SPSR` and has not touched `SPDR` since.
    pub(super) spsr_read: bool,
}

impl Avr {
    /// Writing the SPI data register starts a transfer in master mode. With
    /// the SPI disabled — or as a slave, whose clock comes from outside —
    /// the byte just sits in the register. A write while the shift register
    /// is still busy collides: the byte is dropped and `WCOL` is raised, the
    /// collision the Arduino core's `transfer()` never provokes because it
    /// waits for `SPIF` first.
    pub(super) fn write_spdr(&mut self, value: u8) {
        if self.spi.done.is_some() {
            self.data[SPSR] |= WCOL;
            return;
        }
        self.data[SPDR] = value;
        // Writing the data register clears the completion flag (datasheet
        // §19.5.2), which is what lets a streaming sketch reuse the register
        // without reading the status first.
        self.data[SPSR] &= !SPIF;
        let spcr = self.read_data(SPCR);
        if spcr & SPE != 0 && spcr & MSTR != 0 {
            let div = spi_clock_div(spcr, self.read_data(SPSR));
            self.spi.done = Some(self.cycles + 8 * div);
        }
    }

    /// The SPI's completion line is a plain flag plus its enable bit; the
    /// sketch clears `SPIF` by reading the status and data registers.
    pub(super) fn spi_irq(&self, v: u32) -> bool {
        v == VEC_SPI_STC && self.read_data(SPSR) & SPIF != 0 && self.read_data(SPCR) & SPIE != 0
    }

    /// A reset drops a transfer in flight; the shift register stops where the
    /// clock did, so nothing is received and no flag is raised.
    pub(super) fn reset_spi(&mut self) {
        self.spi = SpiState::default();
    }

    /// Finish an SPI transfer whose eight bit times have elapsed. The byte
    /// received is the byte sent: the model has no external slave, so the
    /// shift register's input is its own output — the MOSI-to-MISO jumper of
    /// a bench loopback, and the one wiring that makes a master's transfers
    /// observable. `SPDR` therefore already holds the received byte.
    pub(super) fn tick_spi(&mut self) {
        let Some(done) = self.spi.done else {
            return;
        };
        if self.cycles < done {
            return;
        }
        self.spi.done = None;
        self.data[SPSR] |= SPIF;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avr::testutil::*;

    /// The Arduino core's `SPI.begin()`: enabled, master, `SPR0` — which the
    /// datasheet's table makes a divider of 16, so a byte takes 128 cycles.
    fn begin_spi(avr: &mut Avr) {
        avr.write_data(SPCR, SPE | MSTR | SPR0);
    }

    #[test]
    fn a_transfer_takes_eight_bit_times() {
        // SPI.begin()'s divider is 16 CPU cycles per SCK period, and a byte
        // is eight periods: 128 cycles.
        let mut avr = nops();
        begin_spi(&mut avr);
        avr.write_data(SPDR, 0xA5);
        avr.run(127);
        assert_eq!(
            avr.read_data(SPSR) & SPIF,
            0,
            "still shifting at 127 cycles"
        );
        avr.run(1);
        assert_eq!(avr.read_data(SPSR) & SPIF, SPIF, "done at 128");
        // The model's shift register is looped back to itself, so the byte
        // received is the byte sent.
        assert_eq!(avr.read_data(SPDR), 0xA5);
    }

    #[test]
    fn the_divider_table_matches_the_datasheet() {
        // SPI2X halves whichever of 4, 16, 64, 128 SPR1:SPR0 selects, and
        // eight bit times is one byte.
        for (spr, spi2x, cycles) in [
            (0, 0, 32),
            (0, SPI2X, 16),
            (SPR0, 0, 128),
            (SPR0, SPI2X, 64),
            (SPR1, 0, 512),
            (SPR1, SPI2X, 256),
            (SPR1 | SPR0, 0, 1024),
            (SPR1 | SPR0, SPI2X, 512),
        ] {
            let mut avr = nops();
            avr.write_data(SPSR, spi2x);
            avr.write_data(SPCR, SPE | MSTR | spr);
            avr.write_data(SPDR, 0x01);
            avr.run(cycles - 1);
            assert_eq!(avr.read_data(SPSR) & SPIF, 0, "SPR{spr} SPI2X{spi2x}");
            avr.run(1);
            assert_eq!(avr.read_data(SPSR) & SPIF, SPIF, "SPR{spr} SPI2X{spi2x}");
        }
    }

    #[test]
    fn a_disabled_spi_does_not_start_a_transfer() {
        // With SPE clear the shift register never clocks, so the flag stays
        // down however long the sketch waits — and there is no master clock
        // as a slave either.
        for spcr in [MSTR | SPR0, SPE | SPR0] {
            let mut avr = nops();
            avr.write_data(SPCR, spcr);
            avr.write_data(SPDR, 0x3C);
            assert_eq!(
                avr.read_data(SPDR),
                0x3C,
                "the byte still lands in the register"
            );
            avr.run(4096);
            assert_eq!(avr.read_data(SPSR) & SPIF, 0, "SPCR {spcr:#04x}");
        }
    }

    #[test]
    fn a_write_during_a_transfer_collides_and_is_dropped() {
        let mut avr = nops();
        begin_spi(&mut avr);
        avr.write_data(SPDR, 0x11);
        avr.run(10);
        avr.write_data(SPDR, 0x22);
        assert_eq!(
            avr.read_data(SPSR) & WCOL,
            WCOL,
            "the second write collided"
        );
        assert_eq!(avr.read_data(SPDR), 0x11, "and was thrown away");
        avr.run(118);
        assert_eq!(avr.read_data(SPSR) & SPIF, SPIF);
        assert_eq!(avr.read_data(SPDR), 0x11, "the transfer in flight finished");
    }

    #[test]
    fn reading_the_status_register_then_the_data_register_clears_the_flags() {
        let mut avr = nops();
        begin_spi(&mut avr);
        avr.write_data(SPDR, 0x5A);
        avr.run(128);
        assert_eq!(avr.read_data(SPSR) & SPIF, SPIF);
        // The Arduino core's `transfer()`: `SPSR` first, then `SPDR`.
        let lds = rd(LDS, 16);
        let pc = avr.pc as usize; // the nops have left the program counter here
        avr.flash[pc] = lds;
        avr.flash[pc + 1] = SPSR as u16;
        avr.flash[pc + 2] = lds;
        avr.flash[pc + 3] = SPDR as u16;
        avr.run(4);
        assert_eq!(avr.reg(16), 0x5A, "the received byte, looped back");
        assert_eq!(avr.read_data(SPSR) & SPIF, 0, "the sequence cleared SPIF");
    }

    #[test]
    fn writing_the_data_register_clears_the_completion_flag() {
        // A sketch that streams bytes out without reading the status first
        // still sees a fresh flag per byte rather than a stuck one.
        let mut avr = nops();
        begin_spi(&mut avr);
        avr.write_data(SPDR, 0x01);
        avr.run(128);
        assert_eq!(avr.read_data(SPSR) & SPIF, SPIF);
        avr.write_data(SPDR, 0x02);
        assert_eq!(avr.read_data(SPSR) & SPIF, 0, "the new write reset it");
        avr.run(128);
        assert_eq!(avr.read_data(SPSR) & SPIF, SPIF);
    }

    #[test]
    fn spi_completion_raises_its_interrupt() {
        let mut avr = nops();
        begin_spi(&mut avr);
        avr.write_data(SPCR, SPE | MSTR | SPR0 | SPIE);
        assert!(!avr.peripheral_irq(VEC_SPI_STC), "nothing to report yet");
        avr.write_data(SPDR, 0x7E);
        avr.run(128);
        assert!(avr.peripheral_irq(VEC_SPI_STC));
        avr.write_data(SREG, F_I);
        avr.run(4);
        // _VECTOR(17) is SPI_STC: word 2 * 17 = 34.
        assert_eq!(avr.pc, 34, "the SPI vector was taken");
        assert_eq!(
            avr.read_data(SPSR) & SPIF,
            0,
            "entering the vector cleared the flag"
        );
    }

    #[test]
    fn a_reset_drops_a_transfer_in_flight() {
        let mut avr = nops();
        begin_spi(&mut avr);
        avr.write_data(SPDR, 0x42);
        avr.run(64);
        avr.reset_cpu();
        avr.run(4096);
        assert_eq!(
            avr.read_data(SPSR) & SPIF,
            0,
            "the transfer did not survive"
        );
        assert_eq!(avr.read_data(SPCR), 0, "nor did the enable");
    }
}

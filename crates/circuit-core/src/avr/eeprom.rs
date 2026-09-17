// SPDX-License-Identifier: GPL-2.0-or-later
//! The EEPROM array and its write timing.
//!
//! The 1 KiB array behaves as the datasheet describes: a read presents the
//! addressed byte in `EEDR`, a write needs `EEMPE` set within the four-cycle
//! window before `EEPE`, and `EEPE` then stays set for the erase-plus-write
//! time, which is what a sketch polling it (or `EE_READY`) waits on. The
//! contents survive a reset; only a fresh core starts them erased.

use super::*;

/// EEPROM registers, data addresses (ATmega328P).
pub const EECR: usize = 0x3F;
pub const EEDR: usize = 0x40;
pub const EEARL: usize = 0x41;
pub const EEARH: usize = 0x42;

/// 1 KiB of EEPROM on the 328P.
pub const EEPROM_SIZE: usize = 1024;

/// `EECR` bits.
const EERE: u8 = 1 << 0;
const EEPE: u8 = 1 << 1;
const EEMPE: u8 = 1 << 2;
const EERIE: u8 = 1 << 3;
const EEPM_MASK: u8 = 0b11 << 4;

/// `EEARH` carries the address bits above `EEARL`; the rest read zero.
pub(super) const EEARH_MASK: u8 = 0x03;

/// `EEMPE` must be followed by `EEPE` within four CPU cycles.
const EEMPE_WINDOW: u64 = 4;

/// Write timing from the datasheet, in CPU cycles at 16 MHz: 3.4 ms for the
/// atomic erase-and-write mode, 1.8 ms for either half. This is real time,
/// not CPU time, so a sketch's `while (EECR & (1 << EEPE))` waits it out.
const EE_ERASE_WRITE_CYCLES: u64 = 54_400;
const EE_HALF_CYCLES: u64 = 28_800;

/// How long a write started with these `EEPM` bits takes.
fn ee_write_cycles(value: u8) -> u64 {
    match (value >> 4) & 3 {
        0 => EE_ERASE_WRITE_CYCLES, // erase and write, atomically
        _ => EE_HALF_CYCLES,        // erase only, or write only
    }
}

/// The write in flight and the `EEMPE` window.
#[derive(Clone, Copy, Default)]
pub(super) struct EepromState {
    /// Cycle the `EEMPE` window closes at; zero when it is not open.
    eempe_until: u64,
    /// Cycle a running write finishes at.
    write_done: Option<u64>,
    /// Address and value latched when the write started.
    addr: usize,
    value: u8,
}

impl Avr {
    /// `EECR` is mostly strobes: `EERE` starts a read (the hardware clears it
    /// when `EEDR` is loaded, which this model does immediately), `EEMPE`
    /// opens a four-cycle window, and `EEPE` starts the write — but only
    /// inside that window. That pairing is how the silicon guards against a
    /// stray store starting an erase.
    pub(super) fn write_eecr(&mut self, value: u8) {
        let plain = EERIE | EEPM_MASK;
        let busy = self.ee.write_done.is_some();
        let mut cur = (self.data[EECR] & !plain) | (value & plain);
        if value & EEMPE != 0 {
            self.ee.eempe_until = self.cycles + EEMPE_WINDOW;
        }
        if busy {
            cur |= EEPE; // the write runs on; further strobes are ignored
        } else if value & EEPE != 0 && self.cycles < self.ee.eempe_until {
            self.ee.addr = self.ee_address();
            self.ee.value = self.data[EEDR];
            self.ee.write_done = Some(self.cycles + ee_write_cycles(value));
            self.ee.eempe_until = 0; // the window is consumed
            cur |= EEPE;
        }
        if !busy && value & EERE != 0 {
            let addr = self.ee_address();
            self.data[EEDR] = self.eeprom[addr];
        }
        self.data[EECR] = cur;
    }

    fn ee_address(&self) -> usize {
        (usize::from(self.data[EEARH]) << 8 | usize::from(self.data[EEARL])) & (EEPROM_SIZE - 1)
    }

    /// The EEPROM contents. They survive a reset, as on the chip.
    pub fn eeprom(&self) -> &[u8; EEPROM_SIZE] {
        &self.eeprom
    }

    /// The EEPROM-ready interrupt is a level, not a flag: it asks for service
    /// whenever the EEPROM is idle and the interrupt is enabled, exactly as
    /// the datasheet describes it ("the interrupt will trigger as long as the
    /// interrupt condition is present").
    pub(super) fn ee_ready_irq(&self, v: u32) -> bool {
        v == VEC_EE_READY && self.read_data(EECR) & EERIE != 0 && self.read_data(EECR) & EEPE == 0
    }

    /// A reset aborts a write in flight but keeps what was written: the
    /// EEPROM behaves like the rest of the memory, not like a register.
    pub(super) fn reset_eeprom(&mut self) {
        self.ee = EepromState::default();
        self.data[EECR] = 0;
    }

    /// Complete an EEPROM write whose erase+write time has elapsed.
    pub(super) fn tick_eeprom(&mut self) {
        if self.cycles >= self.ee.eempe_until {
            self.ee.eempe_until = 0; // the EEMPE window has closed
        }
        if let Some(done) = self.ee.write_done {
            if self.cycles >= done {
                self.eeprom[self.ee.addr] = self.ee.value;
                self.ee.write_done = None;
                self.data[EECR] &= !EEPE;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avr::testutil::*;

    /// The documented write sequence: `EEMPE`, then `EEPE` inside the
    /// window. `avr-libc` writes both with `EECR |= (1 << ...)`, so this
    /// mirrors that read-modify-write (a plain store of `EEMPE` would clear
    /// whatever else the sketch had set, `EERIE` included).
    fn ee_write(avr: &mut Avr, addr: u8, value: u8) {
        avr.write_data(EEARL, addr);
        avr.write_data(EEDR, value);
        let v = avr.read_data(EECR) | EEMPE;
        avr.write_data(EECR, v);
        let v = avr.read_data(EECR) | EEPE;
        avr.write_data(EECR, v);
    }

    #[test]
    fn an_eeprom_read_loads_eedr_from_the_addressed_byte() {
        let mut avr = Avr::new();
        avr.eeprom[0x10] = 0xAB;
        avr.write_data(EEARH, 0);
        avr.write_data(EEARL, 0x10);
        avr.write_data(EECR, EERE);
        assert_eq!(avr.read_data(EEDR), 0xAB);
        assert_eq!(avr.read_data(EECR) & EERE, 0, "the hardware clears EERE");
    }

    #[test]
    fn eearh_keeps_only_the_two_address_bits() {
        let mut avr = Avr::new();
        avr.write_data(EEARH, 0xFF);
        assert_eq!(
            avr.read_data(EEARH),
            0x03,
            "the unimplemented bits read zero"
        );
        // A 10-bit address: 0x0304 addresses byte 0x304 of the array.
        avr.eeprom[0x304] = 0x77;
        avr.write_data(EEARL, 0x04);
        avr.write_data(EECR, EERE);
        assert_eq!(avr.read_data(EEDR), 0x77);
    }

    #[test]
    fn an_eeprom_write_needs_the_eempe_window() {
        let mut avr = nops();
        avr.write_data(EEARL, 0x20);
        avr.write_data(EEDR, 0x55);
        // EEPE on its own does nothing: EEMPE opens a four-cycle window that
        // must still be open when EEPE arrives.
        avr.write_data(EECR, EEPE);
        avr.run(60_000);
        assert_eq!(avr.read_data(EECR) & EEPE, 0, "no write started");
        assert_eq!(avr.eeprom[0x20], 0xFF, "the byte is untouched");

        avr.write_data(EECR, EEMPE);
        avr.run(5);
        avr.write_data(EECR, EEPE);
        assert_eq!(
            avr.read_data(EECR) & EEPE,
            0,
            "the window had already closed"
        );

        ee_write(&mut avr, 0x20, 0x55);
        assert_eq!(
            avr.read_data(EECR) & EEPE,
            EEPE,
            "this time the write is running"
        );
        avr.run(EE_ERASE_WRITE_CYCLES);
        assert_eq!(avr.read_data(EECR) & EEPE, 0);
        assert_eq!(avr.eeprom[0x20], 0x55);
    }

    #[test]
    fn an_eeprom_write_takes_the_erase_and_write_time() {
        // EEPM = 00 is the atomic erase-and-write: 3.4 ms at 16 MHz, 54_400
        // cycles, and the byte only changes at the very end.
        let mut avr = nops();
        ee_write(&mut avr, 7, 0x42);
        avr.run(EE_ERASE_WRITE_CYCLES - 1);
        assert_eq!(avr.read_data(EECR) & EEPE, EEPE, "one cycle short");
        assert_eq!(
            avr.eeprom[7], 0xFF,
            "the write is not visible until it ends"
        );
        avr.run(1);
        assert_eq!(avr.eeprom[7], 0x42);
        assert_eq!(avr.read_data(EECR) & EEPE, 0, "and EEPE clears with it");
    }

    #[test]
    fn the_eeprom_ready_interrupt_is_a_level() {
        let mut avr = nops();
        avr.write_data(EECR, EERIE);
        assert!(
            avr.peripheral_irq(VEC_EE_READY),
            "idle and enabled: always asking"
        );
        ee_write(&mut avr, 0, 1);
        assert!(
            !avr.peripheral_irq(VEC_EE_READY),
            "silent while a write runs"
        );
        avr.run(EE_ERASE_WRITE_CYCLES);
        assert!(
            avr.peripheral_irq(VEC_EE_READY),
            "asking again when the write ends"
        );
        avr.write_data(EECR, 0); // the enable bit is the only way to silence it
        assert!(!avr.peripheral_irq(VEC_EE_READY));
    }

    #[test]
    fn eeprom_contents_survive_a_reset() {
        let mut avr = nops();
        ee_write(&mut avr, 3, 0x99);
        avr.run(EE_ERASE_WRITE_CYCLES);
        avr.reset_cpu();
        assert_eq!(
            avr.read_data(EECR) & EEPE,
            0,
            "a reset aborts a write in flight"
        );
        avr.write_data(EEARL, 3);
        avr.write_data(EECR, EERE);
        assert_eq!(
            avr.read_data(EEDR),
            0x99,
            "but what was written stays written"
        );
    }
}

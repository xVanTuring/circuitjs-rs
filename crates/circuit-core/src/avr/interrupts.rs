// SPDX-License-Identifier: GPL-2.0-or-later
//! External (INT0/INT1) and pin-change interrupts.
//!
//! Both are fed by `Avr::sync_pins`, which is the one place the host's pin
//! samples enter the core: it compares the sampled byte with the `PINx` it is
//! about to overwrite and raises the flags the edge settings ask for. A
//! low-level external request has no flag at all — the request *is* the pin's
//! level — which is why `int_index`'s users re-read the pin.

use super::*;

/// External-interrupt registers, data addresses (ATmega328P).
pub const EIFR: usize = 0x3C;
pub const EIMSK: usize = 0x3D;
pub const EICRA: usize = 0x69;

/// Pin-change interrupt registers: `PCIFR`/`PCICR` bits 0..2 are the three
/// groups, each with a mask register over its port's pins.
pub const PCIFR: usize = 0x3B;
pub const PCICR: usize = 0x68;
pub const PCMSK: [usize; 3] = [0x6B, 0x6C, 0x6D];

/// `EIFR`/`EIMSK` bit for each vector.
pub(super) fn int_index(v: u32) -> Option<usize> {
    match v {
        VEC_INT0 => Some(0),
        VEC_INT1 => Some(1),
        _ => None,
    }
}

/// Which pin-change group (which port) a vector belongs to.
pub(super) fn pcint_group(v: u32) -> Option<usize> {
    match v {
        VEC_PCINT0 => Some(0),
        VEC_PCINT1 => Some(1),
        VEC_PCINT2 => Some(2),
        _ => None,
    }
}

impl Avr {
    /// Raise `INTFn` when PD2/PD3 moves the way `ISCn` selects. Low-level
    /// mode has no flag at all: there the request *is* the pin's level, which
    /// [`Avr::ext_irq`] reads directly (and which an ISR cannot clear).
    pub(super) fn note_int_edge(&mut self, index: usize, changed: u8, bits: u8) {
        let bit = 1 << (2 + index);
        if changed & bit == 0 {
            return;
        }
        let high = bits & bit != 0;
        let triggered = match (self.read_data(EICRA) >> (2 * index)) & 3 {
            1 => true,  // any edge
            2 => !high, // falling edge
            3 => high,  // rising edge
            _ => false, // low level: no flag to raise
        };
        if triggered {
            self.data[EIFR] |= 1 << index;
        }
    }

    /// The two external-interrupt lines. An edge-triggered request is a flag
    /// plus its enable bit; a low-level request (`ISCn` = 0) is the pin being
    /// low, which stays asserted until the ISR changes the pin.
    pub(super) fn ext_irq(&self, v: u32) -> bool {
        let Some(index) = int_index(v) else {
            return false;
        };
        if self.read_data(EIMSK) & (1 << index) == 0 {
            return false;
        }
        if (self.read_data(EICRA) >> (2 * index)) & 3 == 0 {
            self.read_data(DATA_PIN[2]) & (1 << (2 + index)) == 0
        } else {
            self.read_data(EIFR) & (1 << index) != 0
        }
    }

    /// A pin-change group requests service when any enabled pin has moved
    /// since the flag was last cleared.
    pub(super) fn pcint_irq(&self, v: u32) -> bool {
        let Some(group) = pcint_group(v) else {
            return false;
        };
        self.read_data(PCIFR) & (1 << group) != 0 && self.read_data(PCICR) & (1 << group) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avr::testutil::*;

    #[test]
    fn a_pin_change_raises_the_group_flag_for_enabled_pins() {
        let mut avr = Avr::new();
        avr.write_data(PCMSK[0], 0b0000_0001); // PB0 = D8
        avr.sync_pins(0, 0b0000_0000); // no change
        assert_eq!(avr.read_data(PCIFR) & 1, 0);
        avr.sync_pins(0, 0b0000_0001); // PB0 rose
        assert_eq!(
            avr.read_data(PCIFR) & 1,
            1,
            "an enabled pin moving raises PCIF0"
        );
        avr.write_data(PCIFR, 1); // write one to clear
        assert_eq!(avr.read_data(PCIFR) & 1, 0, "PCIFR is write-one-to-clear");
        avr.sync_pins(0, 0b0000_0011); // PB1 moved, but it is masked
        assert_eq!(avr.read_data(PCIFR) & 1, 0, "a masked pin is ignored");
        // PB0 falling back is enabled, so the flag comes back...
        avr.sync_pins(0, 0b0000_0010);
        assert_eq!(avr.read_data(PCIFR) & 1, 1);
        // ...and the mask gates the flag while the group enable gates the
        // interrupt.
        assert!(!avr.peripheral_irq(VEC_PCINT0), "PCIE0 is still clear");
        avr.write_data(PCICR, 1);
        assert!(avr.peripheral_irq(VEC_PCINT0));
    }

    #[test]
    fn an_external_pin_raises_its_flag_only_on_the_selected_edge() {
        let mut avr = Avr::new();
        // ISC0 = 3: rising edge.
        avr.write_data(EICRA, 3);
        avr.sync_pins(2, 0b0000_0100); // PD2 rises
        assert_eq!(avr.read_data(EIFR) & 1, 1);
        avr.write_data(EIFR, 1);
        avr.sync_pins(2, 0b0000_0000); // falls: not a rising edge
        assert_eq!(avr.read_data(EIFR) & 1, 0, "only the selected edge counts");
        // ISC0 = 2: falling edge.
        avr.write_data(EICRA, 2);
        avr.sync_pins(2, 0b0000_0100);
        assert_eq!(avr.read_data(EIFR) & 1, 0);
        avr.sync_pins(2, 0b0000_0000);
        assert_eq!(avr.read_data(EIFR) & 1, 1);
        // ISC0 = 1: either edge.
        avr.write_data(EICRA, 1);
        avr.write_data(EIFR, 1);
        avr.sync_pins(2, 0b0000_0100);
        assert_eq!(avr.read_data(EIFR) & 1, 1);
        avr.write_data(EIFR, 1);
        avr.sync_pins(2, 0b0000_0000);
        assert_eq!(avr.read_data(EIFR) & 1, 1);
    }

    #[test]
    fn a_low_level_external_request_follows_the_pin_and_cannot_be_cleared() {
        let mut avr = Avr::new();
        avr.write_data(EICRA, 0); // ISC0 = 0: low level
        avr.write_data(EIMSK, 1);
        avr.sync_pins(2, 0b0000_0000); // PD2 is low
        assert!(avr.peripheral_irq(VEC_INT0), "a low pin requests service");
        // There is no flag to clear in this mode: the level is the request.
        avr.write_data(EIFR, 1);
        assert!(
            avr.peripheral_irq(VEC_INT0),
            "clearing EIFR does not dismiss a level"
        );
        avr.sync_pins(2, 0b0000_0100); // released
        assert!(
            !avr.peripheral_irq(VEC_INT0),
            "the request ends with the level"
        );
        avr.sync_pins(2, 0b0000_0000);
        avr.write_data(EIMSK, 0); // the enable bit still gates it
        assert!(!avr.peripheral_irq(VEC_INT0));
    }

    #[test]
    fn an_external_interrupt_is_taken_and_its_flag_cleared_on_entry() {
        let mut avr = prog(&[0x0000; 16]);
        avr.write_data(EICRA, 3); // rising
        avr.write_data(EIMSK, 1);
        avr.write_data(SREG, F_I);
        avr.sync_pins(2, 0b0000_0100);
        avr.run(4);
        assert_eq!(avr.pc, 2, "INT0 is _VECTOR(1): word 2");
        assert_eq!(
            avr.read_data(EIFR) & 1,
            0,
            "entering the vector cleared the flag"
        );
        assert!(!avr.flag(F_I), "taking an interrupt clears I");
    }

    #[test]
    fn a_pin_change_interrupt_is_taken_at_its_group_vector() {
        let mut avr = prog(&[0x0000; 16]);
        avr.write_data(PCMSK[2], 0b0000_0001); // PD0 = D0
        avr.write_data(PCICR, 1 << 2); // group 2 is port D
        avr.write_data(SREG, F_I);
        avr.sync_pins(2, 0b0000_0001);
        avr.run(4);
        assert_eq!(avr.pc, 10, "PCINT2 is _VECTOR(5): word 10");
        assert_eq!(
            avr.read_data(PCIFR) & (1 << 2),
            0,
            "the group flag was cleared"
        );
    }
}

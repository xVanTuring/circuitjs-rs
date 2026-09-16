// SPDX-License-Identifier: GPL-2.0-or-later
//! The port pins as the outside world sees them, and every change to them
//! stamped with the CPU cycle it happened on.
//!
//! The element hosting the core meets the solver once per timestep, and a
//! timestep is tens of thousands of cycles on a firmware-centric board. A
//! pin that goes high and low again inside one — `shiftOut`'s clock, the
//! enable strobe of a parallel LCD, a servo pulse measured in microseconds —
//! is invisible to a voltage sampled at the step's end. So the core keeps a
//! log: whenever what a port presents on its pins changes, it records the
//! new direction and level bytes with a cycle stamp, and the host collects
//! the log after each run and replays it to whatever is wired to those pins
//! ([`crate::pin_trace`]).
//!
//! Two things change what a pin presents: a store to `DDRx`/`PORTx` (or to a
//! timer's `TCCRnA`, which connects or releases a compare output), and a
//! timer tick that moves a compare output. Both are hooked where they
//! happen, so the log costs nothing while the pins are still. The stamp is
//! the cycle count when the change took effect — for a store, the start of
//! the instruction that made it, to within that instruction's one to four
//! cycles; for a compare output, the tick that moved it.
//!
//! Stamps are counted from construction, not from the last reset: `cycles`
//! restarts at zero on a reset, and a consumer lining edges up needs a clock
//! that never runs backwards.

use super::*;

/// How many changes wait for the host before the oldest are dropped. A host
/// collects after every run, so this only bounds a core driven without one.
pub const MAX_PIN_CHANGES: usize = 1 << 16;

/// One port's pins right after a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortChange {
    /// [`Avr::cycle_stamp`] when the change took effect.
    pub cycle: u64,
    /// 0 = port B, 1 = C, 2 = D.
    pub port: usize,
    /// Which pins are outputs.
    pub ddr: u8,
    /// Each pin's level as [`Avr::pin_level`] gives it: the `PORTx` bit, or
    /// the compare output that has taken the pin over. On an input the bit is
    /// the pull-up enable.
    pub level: u8,
}

/// The log and what it needs to know to notice a change.
#[derive(Clone, Debug, Default)]
pub(super) struct PinLog {
    /// `(ddr, level)` per port as last logged.
    last: [(u8, u8); 3],
    changes: Vec<PortChange>,
    /// Cycles run before the last reset.
    epoch: u64,
}

impl Avr {
    /// Cycles since the core was constructed, across resets.
    pub fn cycle_stamp(&self) -> u64 {
        self.pins.epoch + self.cycles
    }

    /// All eight pins of `port` as [`Avr::pin_level`] gives them.
    pub fn port_levels(&self, port: usize) -> u8 {
        (0..8).fold(0, |acc, bit| {
            acc | (u8::from(self.pin_level(port, bit)) << bit)
        })
    }

    /// The changes logged since the host last collected them, oldest first.
    pub fn pin_changes(&self) -> &[PortChange] {
        &self.pins.changes
    }

    /// Collect the log, emptying it.
    pub fn take_pin_changes(&mut self) -> Vec<PortChange> {
        std::mem::take(&mut self.pins.changes)
    }

    /// Does a store to `addr` possibly change what a pin presents?
    pub(super) fn is_pin_register(addr: usize) -> bool {
        DATA_PORT.contains(&addr) || DATA_DDR.contains(&addr) || Self::is_compare_control(addr)
    }

    /// Log every port whose pins differ from what was last logged.
    pub(super) fn note_pins(&mut self) {
        let stamp = self.cycle_stamp();
        for (port, ddr) in DATA_DDR.into_iter().enumerate() {
            let now = (self.data[ddr], self.port_levels(port));
            if now == self.pins.last[port] {
                continue;
            }
            self.pins.last[port] = now;
            if self.pins.changes.len() >= MAX_PIN_CHANGES {
                self.pins.changes.drain(..MAX_PIN_CHANGES / 2);
            }
            self.pins.changes.push(PortChange {
                cycle: stamp,
                port,
                ddr: now.0,
                level: now.1,
            });
        }
    }

    /// Carry the clock across a reset; called before `cycles` is cleared.
    pub(super) fn carry_cycle_epoch(&mut self) {
        self.pins.epoch += self.cycles;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avr::testutil::*;

    /// `OUT A, Rr` for an I/O address below 0x10 (all three ports' DDR and
    /// PORT registers are).
    fn out(io: usize, r: u16) -> u16 {
        0xB800 | (r << 4) | io as u16
    }

    /// Timer0's data-space addresses, from `avr/iom328p.h`.
    const TCCR0A: usize = 0x44;
    const TCCR0B: usize = 0x45;
    const TCNT0: usize = 0x46;
    const OCR0A: usize = 0x47;

    #[test]
    fn a_port_write_is_logged_with_the_cycle_it_happened_on() {
        // ldi takes cycle 0; the first out runs at cycle 1, the second at 2,
        // and the third writes the same byte again, which changes nothing.
        let mut avr = prog(&[
            ldi(16, 0x20),
            out(IO_DDR[0], 16),
            out(IO_PORT[0], 16),
            out(IO_PORT[0], 16),
        ]);
        avr.run(4);
        assert_eq!(
            avr.take_pin_changes(),
            vec![
                PortChange {
                    cycle: 1,
                    port: 0,
                    ddr: 0x20,
                    level: 0x00
                },
                PortChange {
                    cycle: 2,
                    port: 0,
                    ddr: 0x20,
                    level: 0x20
                },
            ]
        );
        assert!(avr.pin_changes().is_empty(), "taking the log empties it");
    }

    #[test]
    fn an_input_with_its_port_bit_set_is_logged_as_a_pull_up() {
        let mut avr = prog(&[ldi(16, 0x04), out(IO_PORT[2], 16)]);
        avr.run(2);
        assert_eq!(
            avr.take_pin_changes(),
            vec![PortChange {
                cycle: 1,
                port: 2,
                ddr: 0x00,
                level: 0x04
            }]
        );
    }

    #[test]
    fn a_timer_compare_output_is_logged_at_every_edge() {
        // Timer0 in fast PWM, unprescaled, non-inverting on OC0A (PD6 = D6):
        // high while TCNT0 < OCR0A = 100, so 100 cycles high in every 256.
        let mut avr = nops();
        avr.write_data(DATA_DDR[2], 1 << 6);
        avr.write_data(OCR0A, 100);
        avr.write_data(TCCR0A, 0x83); // COM0A = 2, WGM = 3
        avr.write_data(TCCR0B, 0x01); // CS = 1
        avr.run(2000);

        let edges: Vec<(u64, bool)> = avr
            .take_pin_changes()
            .into_iter()
            .filter(|c| c.port == 2)
            .map(|c| (c.cycle, c.level & (1 << 6) != 0))
            .collect();
        // The first pulse is short: the pin only goes high on the first tick,
        // one cycle into the counter's first period. Count from the second.
        let rising: Vec<u64> = edges.iter().filter(|e| e.1).map(|e| e.0).skip(1).collect();
        let falling: Vec<u64> = edges.iter().filter(|e| !e.1).map(|e| e.0).collect();
        assert_eq!(rising.first(), Some(&256), "{edges:?}");
        assert!(rising.len() >= 7, "{edges:?}");
        for pair in rising.windows(2) {
            assert_eq!(pair[1] - pair[0], 256, "one PWM period: {edges:?}");
        }
        for r in &rising {
            let f = falling.iter().find(|&&f| f > *r).expect("it falls again");
            assert_eq!(f - r, 100, "high while TCNT0 < OCR0A: {edges:?}");
        }
    }

    #[test]
    fn stamps_keep_counting_through_a_reset() {
        // A reset zeroes `cycles`, but a consumer lining edges up against
        // each other needs a clock that never runs backwards.
        let mut avr = nops();
        avr.write_data(DATA_DDR[0], 1);
        avr.run(10);
        avr.write_data(DATA_PORT[0], 1);
        avr.reset_cpu(); // every pin released
        avr.run(5);
        avr.write_data(DATA_DDR[0], 1);
        let stamps: Vec<(u64, u8, u8)> = avr
            .take_pin_changes()
            .into_iter()
            .map(|c| (c.cycle, c.ddr, c.level))
            .collect();
        assert_eq!(stamps, vec![(0, 1, 0), (10, 1, 1), (10, 0, 0), (15, 1, 0)]);
        assert_eq!(avr.cycle_stamp(), 15);
    }

    #[test]
    fn a_log_nobody_collects_stays_bounded() {
        let mut avr = nops();
        avr.write_data(DATA_DDR[0], 0xFF);
        for i in 0..(3 * MAX_PIN_CHANGES) {
            avr.write_data(DATA_PORT[0], (i & 1) as u8);
        }
        let log = avr.take_pin_changes();
        assert!(log.len() <= MAX_PIN_CHANGES, "{}", log.len());
        // What is kept is the newest: the last write is the last entry.
        let last = log.last().expect("something is kept");
        assert_eq!(last.level, ((3 * MAX_PIN_CHANGES - 1) & 1) as u8);
    }

    #[test]
    fn taking_an_interrupt_runs_four_cycles_of_the_chip_clock() {
        // "The interrupt execution response for all the enabled AVR
        // interrupts is four clock cycles minimum" (datasheet §6.7.1). Those
        // cycles are the chip's: the counters keep running through them, and
        // an edge after the vector is four cycles later than one before it.
        let mut avr = prog(&[SEI, 0xCFFF]); // sei; rjmp .-1
        avr.write_data(TCCR0B, 0x01); // Timer0 unprescaled
        avr.run(1);
        assert_eq!(avr.cycles, 1);
        avr.irq_raise(2);
        let used = avr.run(4);
        assert_eq!(used, 4);
        assert_eq!(avr.cycles, 5, "the vector entry is on the clock");
        assert_eq!(avr.read_data(TCNT0), 5, "and TCNT0 counted through it");
    }
}

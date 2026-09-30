// SPDX-License-Identifier: GPL-2.0-or-later
//! The chip's time line: `clk_sys` cycles, and the wall time they add up to
//! while the firmware changes `clk_sys`'s frequency.
//!
//! The RP2040 starts on its ring oscillator, the SDK moves `clk_sys` to the
//! system PLL at 125 MHz, and arduino-pico then to 200 MHz (RP2040
//! datasheet §2.15; arduino-pico `cores/rp2040/main.cpp`). The model counts
//! time in `clk_sys` cycles, because that is what instructions, PWM and PIO
//! consume, and converts to nanoseconds and microseconds (the TIMER's 1 MHz
//! tick) exactly: each frequency change starts a new segment whose start is
//! kept as whole nanoseconds plus a remainder in units of 1/hz ns, so no
//! rounding accumulates. Only the remainder at a change is rescaled to the
//! new frequency, a truncation of under one nanosecond per change.

/// Converts between cycle counts and nanoseconds across frequency changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clock {
    hz: u64,
    /// The cycle the current segment starts at.
    base_cycle: u64,
    /// Time at `base_cycle`: `base_ns + base_rem / hz` nanoseconds.
    base_ns: u64,
    base_rem: u64,
}

const NS_PER_S: u128 = 1_000_000_000;

impl Clock {
    pub fn new(hz: u64) -> Self {
        Clock {
            hz: hz.max(1),
            base_cycle: 0,
            base_ns: 0,
            base_rem: 0,
        }
    }

    pub fn hz(&self) -> u64 {
        self.hz
    }

    /// Whole nanoseconds elapsed at `cycle` (not before the segment start).
    pub fn ns_at(&self, cycle: u64) -> u64 {
        let k = u128::from(cycle.saturating_sub(self.base_cycle));
        let numer = u128::from(self.base_rem) + k * NS_PER_S;
        self.base_ns + (numer / u128::from(self.hz)) as u64
    }

    /// Whole microseconds elapsed at `cycle`.
    pub fn us_at(&self, cycle: u64) -> u64 {
        self.ns_at(cycle) / 1000
    }

    /// The first cycle at which at least `ns` nanoseconds have passed.
    pub fn cycle_at_ns(&self, ns: u64) -> u64 {
        if ns <= self.base_ns {
            return self.base_cycle;
        }
        let need = u128::from(ns - self.base_ns) * u128::from(self.hz);
        let need = need.saturating_sub(u128::from(self.base_rem));
        let k = need.div_ceil(NS_PER_S);
        self.base_cycle
            .saturating_add(k.min(u128::from(u64::MAX)) as u64)
    }

    /// The first cycle at which at least `us` microseconds have passed.
    pub fn cycle_at_us(&self, us: u64) -> u64 {
        self.cycle_at_ns(us.saturating_mul(1000))
    }

    /// From `cycle` on, the clock runs at `hz`.
    pub fn set_hz(&mut self, cycle: u64, hz: u64) {
        let hz = hz.max(1);
        if hz == self.hz {
            return;
        }
        let cycle = cycle.max(self.base_cycle);
        let k = u128::from(cycle - self.base_cycle);
        let numer = u128::from(self.base_rem) + k * NS_PER_S;
        let old = u128::from(self.hz);
        self.base_ns += (numer / old) as u64;
        self.base_rem = ((numer % old) * u128::from(hz) / old) as u64;
        self.base_cycle = cycle;
        self.hz = hz;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_become_nanoseconds_and_back() {
        // 125 MHz: 8 ns a cycle.
        let c = Clock::new(125_000_000);
        assert_eq!(c.ns_at(125), 1000);
        assert_eq!(c.us_at(124), 0);
        assert_eq!(c.us_at(125), 1);
        assert_eq!(c.cycle_at_us(1), 125);
        assert_eq!(c.cycle_at_ns(9), 2, "8 ns is not yet 9");
    }

    #[test]
    fn an_awkward_frequency_carries_its_remainder() {
        // 133 MHz: 7.518... ns a cycle. A million cycles are 7518796.99 ns.
        let c = Clock::new(133_000_000);
        assert_eq!(c.ns_at(1_000_000), 7_518_796);
        // 133 cycles are exactly 1 µs, so 133 000 000 are exactly a second.
        assert_eq!(c.ns_at(133_000_000), 1_000_000_000);
        let t = c.cycle_at_ns(7_518_797);
        assert!(c.ns_at(t) >= 7_518_797 && c.ns_at(t - 1) < 7_518_797);
    }

    #[test]
    fn a_frequency_change_starts_a_new_segment() {
        // 6.5 MHz ring oscillator for 650 cycles (100 µs), then 200 MHz.
        let mut c = Clock::new(6_500_000);
        c.set_hz(650, 200_000_000);
        assert_eq!(c.hz(), 200_000_000);
        assert_eq!(c.ns_at(650), 100_000);
        assert_eq!(c.ns_at(850), 101_000, "200 cycles at 5 ns");
        assert_eq!(c.cycle_at_us(101), 850);
        assert_eq!(
            c.cycle_at_us(50),
            650,
            "earlier times clamp to the segment start"
        );
        // The remainder survives a change: 1 cycle at 3 Hz is 333333333.33 ns.
        let mut c = Clock::new(3);
        c.set_hz(1, 1_000_000_000);
        assert_eq!(c.ns_at(1), 333_333_333);
        assert_eq!(c.ns_at(2), 333_333_334);
    }
}

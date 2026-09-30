// SPDX-License-Identifier: GPL-2.0-or-later
//! The RP2040's microsecond TIMER (datasheet §4.6; pico-sdk
//! `hardware/regs/timer.h`): a 64-bit counter and four alarms that fire when
//! the counter's low 32 bits equal them, raising TIMER_IRQ_0..3.
//!
//! The counter is the model's elapsed microseconds plus whatever offset a
//! write to TIMEHW/TIMELW set; it does not depend on the watchdog tick
//! configuration (see `system.rs`). An alarm's firing time is worked out
//! when it is armed (the first microsecond, from then on, whose low word
//! matches), so a late look still fires it. PAUSE and DBGPAUSE are stored
//! only.

pub const BASE: u32 = 0x4005_4000;

#[derive(Clone, Debug, Default)]
pub struct Timer {
    /// Added to the model's microseconds to give the counter.
    offset: u64,
    /// TIMEHR latched by the last TIMELR read; TIMEHW waiting for TIMELW.
    latched_hi: u32,
    write_hi: u32,
    alarm: [u32; 4],
    /// The model microsecond each armed alarm fires at.
    due: [u64; 4],
    armed: u32,
    intr: u32,
    inte: u32,
    intf: u32,
    pause: u32,
    dbgpause: u32,
}

impl Timer {
    pub fn new() -> Self {
        Timer {
            dbgpause: 7,
            ..Default::default()
        }
    }

    /// The counter at model time `now_us`.
    pub fn value(&self, now_us: u64) -> u64 {
        now_us.wrapping_add(self.offset)
    }

    /// Fire the armed alarms whose time has come by `now_us`.
    pub fn update(&mut self, now_us: u64) {
        for n in 0..4 {
            if self.armed >> n & 1 != 0 && self.due[n] <= now_us {
                self.armed &= !(1 << n);
                self.intr |= 1 << n;
            }
        }
    }

    fn schedule(&mut self, n: usize, now_us: u64) {
        let low = self.value(now_us) as u32;
        self.due[n] = now_us + u64::from(self.alarm[n].wrapping_sub(low));
    }

    /// The model microsecond at which the next armed alarm fires.
    pub fn next_event_us(&self) -> Option<u64> {
        (0..4)
            .filter(|&n| self.armed >> n & 1 != 0)
            .map(|n| self.due[n])
            .min()
    }

    /// TIMER_IRQ_n's level.
    pub fn irq(&self, n: usize) -> bool {
        ((self.intr & self.inte) | self.intf) >> n & 1 != 0
    }

    pub fn read(&mut self, off: u32, now_us: u64) -> Option<u32> {
        let v = self.value(now_us);
        Some(match off {
            0x08 => self.latched_hi,
            0x0C => {
                self.latched_hi = (v >> 32) as u32;
                v as u32
            }
            0x10..=0x1C => self.alarm[(off as usize - 0x10) / 4],
            0x20 => self.armed,
            0x24 => (v >> 32) as u32,
            0x28 => v as u32,
            0x2C => self.dbgpause,
            0x30 => self.pause,
            0x34 => self.intr,
            0x38 => self.inte,
            0x3C => self.intf,
            0x40 => (self.intr & self.inte) | self.intf,
            0x00 | 0x04 => 0,
            _ => return None,
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now_us: u64) -> bool {
        match off {
            0x00 => self.write_hi = v,
            0x04 => {
                let want = u64::from(self.write_hi) << 32 | u64::from(v);
                self.offset = want.wrapping_sub(now_us);
                for n in 0..4 {
                    self.schedule(n, now_us);
                }
            }
            0x10..=0x1C => {
                let n = (off as usize - 0x10) / 4;
                self.alarm[n] = v;
                self.armed |= 1 << n;
                self.schedule(n, now_us);
                self.update(now_us);
            }
            // ARMED: write one to disarm.
            0x20 => self.armed &= !(v & 0xF),
            0x2C => self.dbgpause = v & 6,
            0x30 => self.pause = v & 1,
            // INTR: write one to clear.
            0x34 => self.intr &= !(v & 0xF),
            0x38 => self.inte = v & 0xF,
            0x3C => self.intf = v & 0xF,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_counter_is_microseconds_and_latches_its_high_half() {
        let mut t = Timer::new();
        let now = 0x1_0000_0005;
        assert_eq!(t.read(0x0C, now), Some(5), "TIMELR");
        assert_eq!(t.read(0x08, now + 10), Some(1), "TIMEHR as latched");
        assert_eq!(t.read(0x28, now), Some(5), "TIMERAWL");
        // Setting the time: TIMEHW then TIMELW.
        t.write(0x00, 0, now);
        t.write(0x04, 100, now);
        assert_eq!(t.value(now + 1), 101);
    }

    #[test]
    fn an_alarm_fires_when_the_low_word_matches() {
        let mut t = Timer::new();
        t.write(0x38, 1 << 2, 0); // INTE alarm 2
        t.write(0x18, 1000, 0); // ALARM2 = 1000
        assert_eq!(t.read(0x20, 0), Some(1 << 2), "armed");
        assert_eq!(t.next_event_us(), Some(1000));
        t.update(999);
        assert!(!t.irq(2));
        t.update(1003);
        assert!(t.irq(2), "a late look still fires it");
        assert_eq!(t.read(0x20, 1003), Some(0), "disarmed");
        assert_eq!(t.next_event_us(), None);
        t.write(0x34, 1 << 2, 1003);
        assert!(!t.irq(2));
    }

    #[test]
    fn a_target_in_the_past_waits_for_the_wrap() {
        let mut t = Timer::new();
        t.write(0x10, 5, 10);
        assert_eq!(t.next_event_us(), Some(10 + (1u64 << 32) - 5));
        // One equal to now fires at once.
        t.write(0x14, 10, 10);
        assert_eq!(t.read(0x34, 10), Some(2));
    }
}

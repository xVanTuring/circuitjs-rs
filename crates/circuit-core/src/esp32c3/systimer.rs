// SPDX-License-Identifier: GPL-2.0-or-later
//! The system timer (`SYSTIMER`): two 52-bit counters and three comparators.
//!
//! Register layout and reset values are from
//! `soc/esp32c3/register/soc/systimer_reg.h`; how software drives it is from
//! `hal/esp32c3/include/hal/systimer_ll.h` and ESP-IDF's `systimer_hal.c`
//! (FreeRTOS's tick on counter 1 and comparator 0 in period mode,
//! `esp_timer` on counter 0 and comparator 2 as a one-shot).
//!
//! The counters advance 16 times per microsecond — ESP-IDF converts with
//! `systimer_us_to_ticks(us) = us << 4` on this chip — which is one count
//! every 10 ticks of the model's clock.
//!
//! Behaviour the headers leave to interpretation:
//! * `TIMER_UNITn_UPDATE` captures the count into `UNITn_VALUE_HI/LO` and
//!   sets `VALUE_VALID` at once.
//! * A one-shot comparator fires when its counter is at or past the target
//!   loaded by `COMPn_LOAD`, once, until it is loaded or enabled again.
//! * A periodic comparator fires every `TARGETn_PERIOD` counts, the first
//!   time one period after it was put in period mode, loaded or enabled —
//!   whichever came last.
//! * Stalling a counter while the CPU is halted by a debugger is not
//!   modelled; nothing halts the CPU.

pub const BASE: u32 = 0x6002_3000;

pub const CONF: u32 = 0x00;
pub const UNIT0_OP: u32 = 0x04;
pub const UNIT1_OP: u32 = 0x08;
pub const UNIT0_LOAD_HI: u32 = 0x0C;
pub const TARGET0_HI: u32 = 0x1C;
pub const TARGET0_CONF: u32 = 0x34;
pub const UNIT0_VALUE_HI: u32 = 0x40;
pub const COMP0_LOAD: u32 = 0x50;
pub const COMP2_LOAD: u32 = 0x58;
pub const UNIT0_LOAD: u32 = 0x5C;
pub const UNIT1_LOAD: u32 = 0x60;
pub const INT_ENA: u32 = 0x64;
pub const INT_RAW: u32 = 0x68;
pub const INT_CLR: u32 = 0x6C;
pub const INT_ST: u32 = 0x70;
pub const DATE: u32 = 0xFC;

/// `TIMER_UNITn_WORK_EN` is bit 30 - n; `TARGETn_WORK_EN` is bit 24 - n.
const UNIT_WORK_EN: [u32; 2] = [1 << 30, 1 << 29];
const TARGET_WORK_EN: [u32; 3] = [1 << 24, 1 << 23, 1 << 22];
const OP_VALUE_VALID: u32 = 1 << 29;
const OP_UPDATE: u32 = 1 << 30;
const CONF_PERIOD_MODE: u32 = 1 << 30;
const CONF_UNIT_SEL: u32 = 1 << 31;
const PERIOD_MASK: u32 = 0x03FF_FFFF;
const HI_MASK: u32 = 0x000F_FFFF;
const COUNT_MASK: u64 = (1 << 52) - 1;

/// Model ticks per counter step.
pub const TICKS_PER_COUNT: u64 = 10;

pub struct Systimer {
    conf: u32,
    /// Per counter: the count at `since`, the load value, the last capture.
    count: [u64; 2],
    since: [u64; 2],
    load: [u64; 2],
    value: [u64; 2],
    valid: [bool; 2],
    /// Per comparator: the target register, its configuration, and the
    /// count at which it next fires (`None` once a one-shot has fired).
    target: [u64; 3],
    target_conf: [u32; 3],
    next: [Option<u64>; 3],
    int_ena: u32,
    int_raw: u32,
    date: u32,
}

impl Default for Systimer {
    fn default() -> Self {
        Systimer {
            conf: 0x4600_0000,
            count: [0; 2],
            since: [0; 2],
            load: [0; 2],
            value: [0; 2],
            valid: [false; 2],
            target: [0; 3],
            target_conf: [0; 3],
            next: [None; 3],
            int_ena: 0,
            int_raw: 0,
            date: 0x0200_6171,
        }
    }
}

impl Systimer {
    fn running(&self, unit: usize) -> bool {
        self.conf & UNIT_WORK_EN[unit] != 0
    }

    /// Counter `unit` at tick `now`.
    pub fn count_at(&self, unit: usize, now: u64) -> u64 {
        if !self.running(unit) {
            return self.count[unit];
        }
        (self.count[unit] + (now - self.since[unit]) / TICKS_PER_COUNT) & COUNT_MASK
    }

    fn rebase(&mut self, unit: usize, now: u64) {
        self.count[unit] = self.count_at(unit, now);
        self.since[unit] = now;
    }

    fn unit_of(&self, alarm: usize) -> usize {
        (self.target_conf[alarm] & CONF_UNIT_SEL != 0) as usize
    }

    fn periodic(&self, alarm: usize) -> bool {
        self.target_conf[alarm] & CONF_PERIOD_MODE != 0
    }

    fn period(&self, alarm: usize) -> u64 {
        (self.target_conf[alarm] & PERIOD_MASK) as u64
    }

    /// Load comparator `alarm`: the target register, or one period on from
    /// the current count.
    fn arm(&mut self, alarm: usize, now: u64) {
        let unit = self.unit_of(alarm);
        self.next[alarm] = Some(if self.periodic(alarm) {
            self.count_at(unit, now) + self.period(alarm).max(1)
        } else {
            self.target[alarm]
        });
    }

    /// The tick at which comparator `alarm` fires next, if it will.
    fn fires_at(&self, alarm: usize, now: u64) -> Option<u64> {
        if self.conf & TARGET_WORK_EN[alarm] == 0 {
            return None;
        }
        let unit = self.unit_of(alarm);
        let target = self.next[alarm]?;
        let count = self.count_at(unit, now);
        if count >= target {
            return Some(now);
        }
        if !self.running(unit) {
            return None;
        }
        Some(self.since[unit] + (target - self.count[unit]) * TICKS_PER_COUNT)
    }

    pub fn update(&mut self, now: u64) {
        for alarm in 0..3 {
            while let Some(at) = self.fires_at(alarm, now) {
                if at > now {
                    break;
                }
                self.int_raw |= 1 << alarm;
                if self.periodic(alarm) {
                    let next = self.next[alarm].unwrap_or(0) + self.period(alarm).max(1);
                    self.next[alarm] = Some(next);
                    // A period far behind (a long `wfi`) fires once, not
                    // once per missed period.
                    let unit = self.unit_of(alarm);
                    let count = self.count_at(unit, now);
                    if next <= count {
                        self.next[alarm] = Some(count + self.period(alarm).max(1));
                    }
                } else {
                    self.next[alarm] = None;
                }
            }
        }
    }

    pub fn next_event(&self, now: u64) -> u64 {
        (0..3)
            .filter_map(|a| self.fires_at(a, now))
            .min()
            .unwrap_or(u64::MAX)
    }

    /// The three comparator interrupt outputs.
    pub fn irq(&self) -> [bool; 3] {
        let st = self.int_raw & self.int_ena;
        [st & 1 != 0, st & 2 != 0, st & 4 != 0]
    }

    pub fn read(&self, off: u32) -> Option<u32> {
        Some(match off {
            CONF => self.conf,
            UNIT0_OP | UNIT1_OP => {
                let unit = ((off - UNIT0_OP) / 4) as usize;
                if self.valid[unit] {
                    OP_VALUE_VALID
                } else {
                    0
                }
            }
            0x0C | 0x14 => (self.load[((off - 0x0C) / 8) as usize] >> 32) as u32 & HI_MASK,
            0x10 | 0x18 => self.load[((off - 0x10) / 8) as usize] as u32,
            0x1C | 0x24 | 0x2C => (self.target[((off - 0x1C) / 8) as usize] >> 32) as u32 & HI_MASK,
            0x20 | 0x28 | 0x30 => self.target[((off - 0x20) / 8) as usize] as u32,
            0x34 | 0x38 | 0x3C => self.target_conf[((off - TARGET0_CONF) / 4) as usize],
            0x40 | 0x48 => (self.value[((off - 0x40) / 8) as usize] >> 32) as u32 & HI_MASK,
            0x44 | 0x4C => self.value[((off - 0x44) / 8) as usize] as u32,
            COMP0_LOAD..=UNIT1_LOAD if off % 4 == 0 => 0,
            INT_ENA => self.int_ena,
            INT_RAW => self.int_raw,
            INT_CLR => 0,
            INT_ST => self.int_raw & self.int_ena,
            DATE => self.date,
            _ => return None,
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        match off {
            CONF => {
                for unit in 0..2 {
                    self.rebase(unit, now);
                }
                let rising = !self.conf & v;
                self.conf = v;
                for (alarm, bit) in TARGET_WORK_EN.iter().enumerate() {
                    if rising & bit != 0 && self.periodic(alarm) {
                        self.arm(alarm, now);
                    }
                }
            }
            UNIT0_OP | UNIT1_OP => {
                let unit = ((off - UNIT0_OP) / 4) as usize;
                if v & OP_UPDATE != 0 {
                    self.value[unit] = self.count_at(unit, now);
                    self.valid[unit] = true;
                }
            }
            0x0C | 0x14 => {
                let u = ((off - 0x0C) / 8) as usize;
                self.load[u] = (self.load[u] & 0xFFFF_FFFF) | ((v & HI_MASK) as u64) << 32;
            }
            0x10 | 0x18 => {
                let u = ((off - 0x10) / 8) as usize;
                self.load[u] = (self.load[u] & !0xFFFF_FFFF) | v as u64;
            }
            0x1C | 0x24 | 0x2C => {
                let a = ((off - 0x1C) / 8) as usize;
                self.target[a] = (self.target[a] & 0xFFFF_FFFF) | ((v & HI_MASK) as u64) << 32;
            }
            0x20 | 0x28 | 0x30 => {
                let a = ((off - 0x20) / 8) as usize;
                self.target[a] = (self.target[a] & !0xFFFF_FFFF) | v as u64;
            }
            0x34 | 0x38 | 0x3C => {
                let a = ((off - TARGET0_CONF) / 4) as usize;
                let entering_period = !self.periodic(a) && v & CONF_PERIOD_MODE != 0;
                self.target_conf[a] = v & (CONF_UNIT_SEL | CONF_PERIOD_MODE | PERIOD_MASK);
                if entering_period {
                    self.arm(a, now);
                }
            }
            COMP0_LOAD..=COMP2_LOAD if off % 4 == 0 => {
                if v & 1 != 0 {
                    self.arm(((off - COMP0_LOAD) / 4) as usize, now);
                }
            }
            UNIT0_LOAD | UNIT1_LOAD => {
                if v & 1 != 0 {
                    let unit = ((off - UNIT0_LOAD) / 4) as usize;
                    self.count[unit] = self.load[unit];
                    self.since[unit] = now;
                }
            }
            0x40..=0x4C => {}
            INT_ENA => self.int_ena = v & 7,
            INT_CLR => self.int_raw &= !v,
            INT_RAW | INT_ST => {}
            DATE => self.date = v & 0x0FFF_FFFF,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const US: u64 = 160;

    fn w(t: &mut Systimer, off: u32, v: u32, now: u64) {
        assert!(t.write(off, v, now), "{off:#x}");
    }

    fn snapshot(t: &mut Systimer, unit: u32, now: u64) -> u64 {
        w(t, UNIT0_OP + 4 * unit, OP_UPDATE, now);
        assert_ne!(t.read(UNIT0_OP + 4 * unit).unwrap() & OP_VALUE_VALID, 0);
        let hi = t.read(UNIT0_VALUE_HI + 8 * unit).unwrap() as u64;
        let lo = t.read(UNIT0_VALUE_HI + 4 + 8 * unit).unwrap() as u64;
        hi << 32 | lo
    }

    #[test]
    fn counter_zero_runs_from_reset_at_16_counts_per_microsecond() {
        let mut t = Systimer::default();
        assert_eq!(snapshot(&mut t, 0, 1000 * US), 16_000);
        assert_eq!(
            snapshot(&mut t, 1, 1000 * US),
            0,
            "counter 1 is off at reset"
        );
    }

    #[test]
    fn loading_a_counter_sets_its_count() {
        let mut t = Systimer::default();
        w(&mut t, UNIT0_LOAD_HI, 0xFFF_FFFF, 0);
        w(&mut t, UNIT0_LOAD_HI + 4, 5, 0);
        w(&mut t, UNIT0_LOAD, 1, 100);
        // HI keeps 20 bits.
        assert_eq!(snapshot(&mut t, 0, 100 + 30), 0xF_FFFF_0000_0005 + 3);
    }

    /// The FreeRTOS tick as `vSystimerSetup` programs it at 1 kHz.
    fn os_tick(t: &mut Systimer, now: u64) {
        w(t, UNIT1_LOAD, 1, now);
        // Comparator 0 on counter 1.
        w(t, TARGET0_CONF, CONF_UNIT_SEL, now);
        // set_alarm_period: disable, period 1000 us, load, enable.
        let conf = t.read(CONF).unwrap();
        w(t, CONF, conf & !TARGET_WORK_EN[0], now);
        w(t, TARGET0_CONF, CONF_UNIT_SEL | 16_000, now);
        w(t, COMP0_LOAD, 1, now);
        let conf = t.read(CONF).unwrap();
        w(t, CONF, conf | TARGET_WORK_EN[0], now);
        // select_alarm_mode(PERIOD).
        w(
            t,
            TARGET0_CONF,
            CONF_UNIT_SEL | CONF_PERIOD_MODE | 16_000,
            now,
        );
        w(t, INT_ENA, 1, now);
        let conf = t.read(CONF).unwrap();
        w(t, CONF, conf | UNIT_WORK_EN[1], now);
    }

    #[test]
    fn a_periodic_comparator_ticks_every_period() {
        let mut t = Systimer::default();
        os_tick(&mut t, 0);
        // The one-shot load of target 0 fired before period mode took over.
        t.update(0);
        w(&mut t, INT_CLR, 1, 0);
        assert_eq!(t.irq(), [false; 3]);
        assert_eq!(t.next_event(0), 1000 * US);
        t.update(1000 * US - 1);
        assert_eq!(t.irq(), [false; 3]);
        t.update(1000 * US);
        assert_eq!(t.irq(), [true, false, false]);
        w(&mut t, INT_CLR, 1, 1000 * US);
        assert_eq!(t.next_event(1000 * US), 2000 * US);
    }

    #[test]
    fn a_long_gap_fires_a_periodic_comparator_once() {
        let mut t = Systimer::default();
        os_tick(&mut t, 0);
        t.update(0);
        w(&mut t, INT_CLR, 1, 0);
        t.update(5500 * US);
        assert_eq!(t.irq(), [true, false, false]);
        w(&mut t, INT_CLR, 1, 5500 * US);
        assert!(t.next_event(5500 * US) > 5500 * US);
    }

    #[test]
    fn a_one_shot_fires_at_its_target_once() {
        let mut t = Systimer::default();
        // esp_timer: comparator 2 on counter 0, target 32_000 counts (2 ms).
        w(&mut t, 0x2C, 0, 0);
        w(&mut t, 0x30, 32_000, 0);
        w(&mut t, COMP2_LOAD, 1, 0);
        w(&mut t, INT_ENA, 4, 0);
        let conf = t.read(CONF).unwrap();
        w(&mut t, CONF, conf | TARGET_WORK_EN[2], 0);
        assert_eq!(t.next_event(0), 2000 * US);
        t.update(2000 * US);
        assert_eq!(t.irq(), [false, false, true]);
        w(&mut t, INT_CLR, 4, 2000 * US);
        assert_eq!(t.next_event(2000 * US), u64::MAX);
    }

    #[test]
    fn reset_values() {
        let t = Systimer::default();
        assert_eq!(t.read(CONF), Some(0x4600_0000));
        assert_eq!(t.read(DATE), Some(0x0200_6171));
        assert_eq!(t.read(0x80), None);
    }
}

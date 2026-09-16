// SPDX-License-Identifier: GPL-2.0-or-later
//! Timer groups 0 and 1: the general-purpose timer T0, the main system
//! watchdog (MWDT), and — on group 0 — the RTC slow clock calibration.
//!
//! Register layout, field widths and reset values are from
//! `soc/esp32c3/register/soc/timer_group_reg.h`; how software drives the
//! blocks is from `hal/esp32c3/include/hal/timer_ll.h`, `mwdt_ll.h`, and the
//! calibration loop in ESP-IDF's `rtc_time.c` (start, wait the estimated time,
//! then poll `RTC_CALI_RDY` and read `RTC_CALI_VALUE`).
//!
//! Everything counts from the chip's tick clock: the APB clock (80 MHz) is
//! two ticks per cycle and the 40 MHz crystal four.
//!
//! Choices the documentation leaves open, and what this model does:
//! * A counter prescaler of 0 divides by 65536 and 1 by 2, as `timer_ll`
//!   programs them. Changing the divider restarts the prescaler phase.
//! * An alarm set at or behind the current count fires at once.
//! * Watchdog stages run 0, 1, 2, 3 and back to 0; each stage's action (off,
//!   interrupt, CPU reset, system reset) happens when its hold time runs out.
//!   Writes to the watchdog take effect at once (`WDT_CONF_UPDATE_EN` reads
//!   back as 0). The ROM's flash-boot protection is not modelled: the second
//!   stage bootloader has already switched it off when this model starts.
//! * The RTC slow clocks run at their nominal frequencies (`clk_tree_defs.h`),
//!   so a calibration result is exact. A calibration — one-shot (`START`) or
//!   continuous (`START_CYCLING`, on out of reset) — is ready once its
//!   `RTC_CALI_MAX` slow cycles have passed, and reports `RTC_CALI_TIMEOUT`
//!   while it has been running longer than `RTC_CALI_TIMEOUT_THRES` crystal
//!   cycles without being ready. Continuous calibration does not repeat: the
//!   first result stands until a new calibration starts.

use super::TICKS_PER_SECOND;

pub const TIMG0_BASE: u32 = 0x6001_F000;
pub const TIMG1_BASE: u32 = 0x6002_0000;

pub const T0CONFIG: u32 = 0x00;
pub const T0LO: u32 = 0x04;
pub const T0HI: u32 = 0x08;
pub const T0UPDATE: u32 = 0x0C;
pub const T0ALARMLO: u32 = 0x10;
pub const T0ALARMHI: u32 = 0x14;
pub const T0LOADLO: u32 = 0x18;
pub const T0LOADHI: u32 = 0x1C;
pub const T0LOAD: u32 = 0x20;
pub const WDTCONFIG0: u32 = 0x48;
pub const WDTCONFIG1: u32 = 0x4C;
pub const WDTCONFIG2: u32 = 0x50;
pub const WDTCONFIG5: u32 = 0x5C;
pub const WDTFEED: u32 = 0x60;
pub const WDTWPROTECT: u32 = 0x64;
pub const RTCCALICFG: u32 = 0x68;
pub const RTCCALICFG1: u32 = 0x6C;
pub const INT_ENA: u32 = 0x70;
pub const INT_RAW: u32 = 0x74;
pub const INT_ST: u32 = 0x78;
pub const INT_CLR: u32 = 0x7C;
pub const RTCCALICFG2: u32 = 0x80;
pub const NTIMERS_DATE: u32 = 0xF8;
pub const REGCLK: u32 = 0xFC;

// T0CONFIG
pub const T0_USE_XTAL: u32 = 1 << 9;
pub const T0_ALARM_EN: u32 = 1 << 10;
pub const T0_DIVCNT_RST: u32 = 1 << 12;
pub const T0_AUTORELOAD: u32 = 1 << 29;
pub const T0_INCREASE: u32 = 1 << 30;
pub const T0_EN: u32 = 1 << 31;
const T0_DIVIDER_SHIFT: u32 = 13;
/// T0 counts in 54 bits: `T0HI` holds the top 22.
const HI_MASK: u32 = 0x003F_FFFF;
const COUNT_MASK: u64 = (1 << 54) - 1;

// WDTCONFIG0
pub const WDT_USE_XTAL: u32 = 1 << 21;
pub const WDT_CONF_UPDATE_EN: u32 = 1 << 22;
pub const WDT_EN: u32 = 1 << 31;
/// `TIMG_WDT_WKEY_VALUE`.
pub const WDT_WKEY: u32 = 0x50D8_3AA1;
/// Stage actions (`TIMG_WDT_STG_SEL_*`).
pub const STG_OFF: u32 = 0;
pub const STG_INT: u32 = 1;
pub const STG_RESET_CPU: u32 = 2;
pub const STG_RESET_SYSTEM: u32 = 3;

// RTCCALICFG
pub const RTC_CALI_START_CYCLING: u32 = 1 << 12;
pub const RTC_CALI_RDY: u32 = 1 << 15;
pub const RTC_CALI_START: u32 = 1 << 31;
const RTC_CALI_CLK_SEL_SHIFT: u32 = 13;
const RTC_CALI_MAX_SHIFT: u32 = 16;
const RTC_CALI_VALUE_SHIFT: u32 = 7;

// Interrupt bits.
pub const INT_T0: u32 = 1 << 0;
pub const INT_WDT: u32 = 1 << 1;

/// The crystal the calibration counts against.
const XTAL_HZ: u64 = 40_000_000;
/// Ticks per APB and crystal clock cycle.
const APB_TICKS: u64 = 2;
const XTAL_TICKS: u64 = 4;

/// A reset a watchdog stage asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WdtReset {
    Cpu,
    System,
}

pub struct Timg {
    // T0
    t0config: u32,
    /// The count at `t0_since`; the counter moves one step per prescaled
    /// clock period after that.
    t0_count: u64,
    t0_since: u64,
    t0_latched: u64,
    t0_alarm: u64,
    t0_load: u64,
    // Watchdog
    wdt: [u32; 6],
    wdt_protect: u32,
    wdt_stage: usize,
    wdt_stage_since: u64,
    // Calibration
    calicfg: u32,
    calicfg2: u32,
    cali_since: u64,
    cali_ready_at: u64,
    cali_value: u32,
    // Interrupts and clocks
    int_ena: u32,
    int_raw: u32,
    regclk: u32,
    date: u32,
}

impl Default for Timg {
    fn default() -> Self {
        let mut t = Timg {
            t0config: T0_AUTORELOAD | T0_INCREASE | 1 << T0_DIVIDER_SHIFT,
            t0_count: 0,
            t0_since: 0,
            t0_latched: 0,
            t0_alarm: 0,
            t0_load: 0,
            // FLASHBOOT_MOD_EN, SYS/CPU_RESET_LENGTH 1, then prescale 1 and
            // the four hold defaults.
            wdt: [
                1 << 14 | 1 << 15 | 1 << 18,
                1 << 16,
                26_000_000,
                134_217_727,
                1_048_575,
                1_048_575,
            ],
            wdt_protect: 0,
            wdt_stage: 0,
            wdt_stage_since: 0,
            calicfg: RTC_CALI_START_CYCLING | 1 << RTC_CALI_CLK_SEL_SHIFT | 1 << RTC_CALI_MAX_SHIFT,
            calicfg2: 3 << 3 | 0x01FF_FFFF << 7,
            cali_since: 0,
            cali_ready_at: 0,
            cali_value: 0,
            int_ena: 0,
            int_raw: 0,
            regclk: 1 << 29 | 1 << 30,
            date: 33_579_409,
        };
        // Continuous calibration is on out of reset.
        t.start_calibration(0);
        t
    }
}

impl Timg {
    // ---- T0 ---------------------------------------------------------------

    /// Ticks per counter step.
    fn t0_period(&self) -> u64 {
        let div = match (self.t0config >> T0_DIVIDER_SHIFT) & 0xFFFF {
            0 => 65_536,
            1 => 2,
            d => d as u64,
        };
        let clk = if self.t0config & T0_USE_XTAL != 0 {
            XTAL_TICKS
        } else {
            APB_TICKS
        };
        div * clk
    }

    fn t0_count_at(&self, now: u64) -> u64 {
        if self.t0config & T0_EN == 0 {
            return self.t0_count;
        }
        let steps = (now - self.t0_since) / self.t0_period();
        let c = if self.t0config & T0_INCREASE != 0 {
            self.t0_count.wrapping_add(steps)
        } else {
            self.t0_count.wrapping_sub(steps)
        };
        c & COUNT_MASK
    }

    /// Freeze the count at `now` and count on from there.
    fn t0_rebase(&mut self, now: u64) {
        self.t0_count = self.t0_count_at(now);
        self.t0_since = now;
    }

    /// When the alarm fires, if it is armed.
    fn t0_alarm_at(&self, now: u64) -> Option<u64> {
        if self.t0config & (T0_EN | T0_ALARM_EN) != (T0_EN | T0_ALARM_EN) {
            return None;
        }
        let count = self.t0_count_at(now);
        let up = self.t0config & T0_INCREASE != 0;
        let reached = if up {
            count >= self.t0_alarm
        } else {
            count <= self.t0_alarm
        };
        if reached {
            return Some(now);
        }
        let steps = if up {
            self.t0_alarm - self.t0_count
        } else {
            self.t0_count - self.t0_alarm
        };
        Some(self.t0_since + steps * self.t0_period())
    }

    // ---- Watchdog ---------------------------------------------------------

    fn wdt_tick(&self) -> u64 {
        let prescale = ((self.wdt[1] >> 16) & 0xFFFF).max(1) as u64;
        let clk = if self.wdt[0] & WDT_USE_XTAL != 0 {
            XTAL_TICKS
        } else {
            APB_TICKS
        };
        prescale * clk
    }

    fn wdt_deadline(&self) -> Option<u64> {
        if self.wdt[0] & WDT_EN == 0 {
            return None;
        }
        let hold = self.wdt[2 + self.wdt_stage] as u64;
        Some(self.wdt_stage_since + hold * self.wdt_tick())
    }

    fn wdt_action(&self, stage: usize) -> u32 {
        (self.wdt[0] >> (29 - 2 * stage as u32)) & 3
    }

    fn wdt_restart(&mut self, now: u64) {
        self.wdt_stage = 0;
        self.wdt_stage_since = now;
    }

    // ---- Calibration ------------------------------------------------------

    /// The nominal frequency of the clock `RTC_CALI_CLK_SEL` names, as a
    /// fraction (numerator, denominator) in hertz.
    fn cali_clock(sel: u32) -> (u64, u64) {
        match sel {
            // RC_FAST / 256
            1 => (17_500_000, 256),
            // 32 kHz crystal
            2 => (32_768, 1),
            // The RTC slow clock multiplexer: the 136 kHz RC oscillator.
            _ => (136_000, 1),
        }
    }

    fn start_calibration(&mut self, now: u64) {
        let sel = (self.calicfg >> RTC_CALI_CLK_SEL_SHIFT) & 3;
        let cycles = ((self.calicfg >> RTC_CALI_MAX_SHIFT) & 0x7FFF) as u64;
        let (num, den) = Self::cali_clock(sel);
        self.cali_value = ((cycles * XTAL_HZ * den / num) & 0x01FF_FFFF) as u32;
        self.cali_since = now;
        self.cali_ready_at = now + (cycles * TICKS_PER_SECOND * den).div_ceil(num);
    }

    fn cali_running(&self) -> bool {
        self.calicfg & (RTC_CALI_START | RTC_CALI_START_CYCLING) != 0
    }

    fn cali_ready(&self, now: u64) -> bool {
        self.cali_running() && now >= self.cali_ready_at
    }

    fn cali_timed_out(&self, now: u64) -> bool {
        let thres = (self.calicfg2 >> 7) as u64;
        self.cali_running()
            && !self.cali_ready(now)
            && now >= self.cali_since + (thres + 1) * XTAL_TICKS
    }

    // ---- Bus --------------------------------------------------------------

    pub fn read(&self, off: u32, now: u64) -> Option<u32> {
        Some(match off {
            T0CONFIG => self.t0config,
            T0LO => self.t0_latched as u32,
            T0HI => (self.t0_latched >> 32) as u32 & HI_MASK,
            // The capture is immediate, so the update bit is never seen set.
            T0UPDATE => 0,
            T0ALARMLO => self.t0_alarm as u32,
            T0ALARMHI => (self.t0_alarm >> 32) as u32 & HI_MASK,
            T0LOADLO => self.t0_load as u32,
            T0LOADHI => (self.t0_load >> 32) as u32 & HI_MASK,
            T0LOAD => 0,
            WDTCONFIG0 => self.wdt[0] & !WDT_CONF_UPDATE_EN,
            o if (WDTCONFIG1..=WDTCONFIG5).contains(&o) && o % 4 == 0 => {
                self.wdt[((o - WDTCONFIG0) / 4) as usize]
            }
            WDTFEED => 0,
            WDTWPROTECT => self.wdt_protect,
            RTCCALICFG => {
                let ready = self.cali_ready(now);
                self.calicfg | if ready { RTC_CALI_RDY } else { 0 }
            }
            RTCCALICFG1 => self.cali_value << RTC_CALI_VALUE_SHIFT,
            RTCCALICFG2 => self.calicfg2 | self.cali_timed_out(now) as u32,
            INT_ENA => self.int_ena,
            INT_RAW => self.int_raw,
            INT_ST => self.int_raw & self.int_ena,
            INT_CLR => 0,
            NTIMERS_DATE => self.date,
            REGCLK => self.regclk,
            _ => return None,
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        let unlocked = self.wdt_protect == WDT_WKEY;
        match off {
            T0CONFIG => {
                self.t0_rebase(now);
                let old = self.t0config;
                self.t0config = v & !T0_DIVCNT_RST & 0xFFFF_F600;
                if (old ^ self.t0config) & T0_EN != 0 {
                    self.t0_since = now;
                }
            }
            T0UPDATE => {
                if v & (1 << 31) != 0 {
                    self.t0_latched = self.t0_count_at(now);
                }
            }
            T0ALARMLO => self.t0_alarm = (self.t0_alarm & !0xFFFF_FFFF) | v as u64,
            T0ALARMHI => {
                self.t0_alarm = (self.t0_alarm & 0xFFFF_FFFF) | ((v & HI_MASK) as u64) << 32
            }
            T0LOADLO => self.t0_load = (self.t0_load & !0xFFFF_FFFF) | v as u64,
            T0LOADHI => self.t0_load = (self.t0_load & 0xFFFF_FFFF) | ((v & HI_MASK) as u64) << 32,
            T0LOAD => {
                self.t0_count = self.t0_load;
                self.t0_since = now;
            }
            T0LO | T0HI => {}
            WDTCONFIG0..=WDTCONFIG5 if off % 4 == 0 => {
                if unlocked {
                    let i = ((off - WDTCONFIG0) / 4) as usize;
                    let was_enabled = self.wdt[0] & WDT_EN != 0;
                    self.wdt[i] = v;
                    if i == 0 && !was_enabled && v & WDT_EN != 0 {
                        self.wdt_restart(now);
                    }
                }
            }
            WDTFEED => {
                if unlocked {
                    self.wdt_restart(now);
                }
            }
            WDTWPROTECT => self.wdt_protect = v,
            RTCCALICFG => {
                let rising = !self.calicfg & v;
                let starting = rising & (RTC_CALI_START | RTC_CALI_START_CYCLING) != 0;
                self.calicfg = v & !RTC_CALI_RDY;
                if starting {
                    self.start_calibration(now);
                }
            }
            RTCCALICFG1 => {}
            RTCCALICFG2 => self.calicfg2 = v & !1,
            INT_ENA => self.int_ena = v & 3,
            INT_CLR => self.int_raw &= !v,
            INT_RAW | INT_ST => {}
            NTIMERS_DATE => self.date = v & 0x0FFF_FFFF,
            REGCLK => self.regclk = v & 0xE000_0000,
            _ => return false,
        }
        true
    }

    /// Run the timers up to `now`: fire alarms and watchdog stages that are
    /// due. Returns a reset a watchdog stage asked for.
    pub fn update(&mut self, now: u64) -> Option<WdtReset> {
        if let Some(at) = self.t0_alarm_at(now) {
            if at <= now {
                self.int_raw |= INT_T0;
                // The hardware disarms the alarm once it fires.
                self.t0_rebase(at);
                self.t0config &= !T0_ALARM_EN;
                if self.t0config & T0_AUTORELOAD != 0 {
                    self.t0_count = self.t0_load;
                }
                self.t0_since = at;
            }
        }
        let mut reset = None;
        while let Some(deadline) = self.wdt_deadline() {
            if deadline > now {
                break;
            }
            match self.wdt_action(self.wdt_stage) {
                STG_INT => self.int_raw |= INT_WDT,
                STG_RESET_CPU => reset = Some(WdtReset::Cpu),
                STG_RESET_SYSTEM => reset = Some(WdtReset::System),
                _ => {}
            }
            self.wdt_stage = (self.wdt_stage + 1) % 4;
            self.wdt_stage_since = deadline;
            if reset.is_some() {
                break;
            }
            // A stage with no hold time would spin forever.
            if self.wdt[2 + self.wdt_stage] == 0 {
                break;
            }
        }
        reset
    }

    /// The next tick at which `update` has something to do.
    pub fn next_event(&self, now: u64) -> u64 {
        let alarm = self.t0_alarm_at(now).unwrap_or(u64::MAX);
        let wdt = self.wdt_deadline().unwrap_or(u64::MAX);
        alarm.min(wdt)
    }

    /// The T0 and watchdog interrupt lines.
    pub fn irq(&self) -> (bool, bool) {
        let st = self.int_raw & self.int_ena;
        (st & INT_T0 != 0, st & INT_WDT != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(t: &mut Timg, off: u32, v: u32, now: u64) {
        assert!(t.write(off, v, now), "offset {off:#x}");
    }

    fn r(t: &Timg, off: u32, now: u64) -> u32 {
        t.read(off, now).unwrap()
    }

    fn capture(t: &mut Timg, now: u64) -> u64 {
        w(t, T0UPDATE, 1 << 31, now);
        (r(t, T0HI, now) as u64) << 32 | r(t, T0LO, now) as u64
    }

    #[test]
    fn reset_values_match_the_register_header() {
        let t = Timg::default();
        // divider 1, autoreload, increase.
        assert_eq!(r(&t, T0CONFIG, 0), 0x6000_2000);
        assert_eq!(r(&t, WDTCONFIG0, 0), 0x0004_C000);
        assert_eq!(r(&t, WDTCONFIG1, 0), 0x0001_0000);
        assert_eq!(r(&t, WDTCONFIG2, 0), 26_000_000);
        assert_eq!(r(&t, RTCCALICFG, 0), 0x0001_3000);
        assert_eq!(r(&t, NTIMERS_DATE, 0), 33_579_409);
        assert_eq!(r(&t, REGCLK, 0), 0x6000_0000);
    }

    #[test]
    fn t0_counts_prescaled_apb_or_crystal_cycles() {
        let mut t = Timg::default();
        // Divider 80 on the 80 MHz APB clock: one count per microsecond,
        // which is 160 ticks.
        w(&mut t, T0CONFIG, T0_EN | T0_INCREASE | 80 << 13, 1000);
        assert_eq!(capture(&mut t, 1000 + 160 * 250), 250);
        assert_eq!(capture(&mut t, 1000 + 160 * 250 + 159), 250);
        // Stopping holds the count.
        w(&mut t, T0CONFIG, T0_INCREASE | 80 << 13, 1000 + 160 * 300);
        assert_eq!(capture(&mut t, 5_000_000), 300);
        // On the crystal the same divider counts half as fast.
        w(
            &mut t,
            T0CONFIG,
            T0_EN | T0_USE_XTAL | T0_INCREASE | 80 << 13,
            5_000_000,
        );
        assert_eq!(capture(&mut t, 5_000_000 + 320 * 10), 310);
    }

    #[test]
    fn t0_loads_and_counts_down() {
        let mut t = Timg::default();
        w(&mut t, T0LOADLO, 0x0000_0010, 0);
        w(&mut t, T0LOADHI, 0xFFFF_FFFF, 0);
        w(&mut t, T0LOAD, 1, 0);
        assert_eq!(
            capture(&mut t, 0),
            0x003F_FFFF_0000_0010,
            "HI keeps 22 bits"
        );
        w(&mut t, T0LOADHI, 0, 0);
        w(&mut t, T0LOAD, 1, 0);
        w(&mut t, T0CONFIG, T0_EN | 2 << 13, 0);
        // Divider 2 on APB: 4 ticks a count, downwards.
        assert_eq!(capture(&mut t, 40), 6);
    }

    #[test]
    fn a_t0_alarm_fires_once_disarms_and_reloads() {
        let mut t = Timg::default();
        w(&mut t, INT_ENA, INT_T0, 0);
        w(&mut t, T0ALARMLO, 100, 0);
        w(&mut t, T0LOADLO, 7, 0);
        let cfg = T0_EN | T0_INCREASE | T0_AUTORELOAD | T0_ALARM_EN | 80 << 13;
        w(&mut t, T0CONFIG, cfg, 0);
        // 100 counts at 160 ticks each.
        assert_eq!(t.next_event(0), 16_000);
        assert_eq!(t.update(15_999), None);
        assert_eq!(t.irq(), (false, false));
        t.update(16_000);
        assert_eq!(t.irq(), (true, false));
        assert_eq!(r(&t, T0CONFIG, 16_000) & T0_ALARM_EN, 0, "alarm disarmed");
        assert_eq!(
            capture(&mut t, 16_000 + 160 * 3),
            10,
            "reloaded to 7, then 3 more"
        );
        assert_eq!(t.next_event(16_000), u64::MAX);
        w(&mut t, INT_CLR, INT_T0, 20_000);
        assert_eq!(t.irq(), (false, false));
    }

    #[test]
    fn an_alarm_already_passed_fires_at_once() {
        let mut t = Timg::default();
        w(&mut t, T0CONFIG, T0_EN | T0_INCREASE | 80 << 13, 0);
        w(&mut t, T0ALARMLO, 5, 1600);
        w(
            &mut t,
            T0CONFIG,
            T0_EN | T0_INCREASE | T0_ALARM_EN | 80 << 13,
            1600,
        );
        assert_eq!(t.next_event(1600), 1600);
    }

    #[test]
    fn the_watchdog_ignores_writes_until_unlocked() {
        let mut t = Timg::default();
        w(&mut t, WDTCONFIG2, 5, 0);
        assert_eq!(r(&t, WDTCONFIG2, 0), 26_000_000);
        w(&mut t, WDTWPROTECT, WDT_WKEY, 0);
        w(&mut t, WDTCONFIG2, 5, 0);
        assert_eq!(r(&t, WDTCONFIG2, 0), 5);
    }

    /// The interrupt watchdog as `esp_int_wdt` sets it up: prescaler 20000 on
    /// APB (4 kHz, 40000 ticks a count), stage 0 interrupt, stage 1 system
    /// reset.
    fn int_wdt(t: &mut Timg, hold0: u32, hold1: u32) {
        w(t, WDTWPROTECT, WDT_WKEY, 0);
        w(t, WDTCONFIG1, 20_000 << 16, 0);
        w(t, WDTCONFIG2, hold0, 0);
        w(t, WDTCONFIG3, hold1, 0);
        let stages = STG_INT << 29 | STG_RESET_SYSTEM << 27;
        w(t, WDTCONFIG0, WDT_EN | stages | WDT_CONF_UPDATE_EN, 0);
        w(t, INT_ENA, INT_WDT, 0);
    }
    const WDTCONFIG3: u32 = 0x54;

    #[test]
    fn a_fed_watchdog_never_fires() {
        let mut t = Timg::default();
        int_wdt(&mut t, 10, 20);
        assert_eq!(r(&t, WDTCONFIG0, 0) & WDT_CONF_UPDATE_EN, 0);
        for k in 1..100u64 {
            let now = k * 300_000;
            assert_eq!(t.update(now), None);
            w(&mut t, WDTFEED, 1, now);
        }
        assert_eq!(t.irq(), (false, false));
    }

    #[test]
    fn a_starved_watchdog_interrupts_then_resets() {
        let mut t = Timg::default();
        int_wdt(&mut t, 10, 20);
        assert_eq!(t.next_event(0), 400_000);
        assert_eq!(t.update(399_999), None);
        assert_eq!(t.update(400_000), None);
        assert_eq!(t.irq(), (false, true), "stage 0 interrupts");
        assert_eq!(t.next_event(400_000), 1_200_000);
        assert_eq!(t.update(1_200_000), Some(WdtReset::System));
    }

    #[test]
    fn the_continuous_calibration_from_reset_is_ready_after_one_slow_cycle() {
        let t = Timg::default();
        // One cycle of RC_FAST/256 (68.36 kHz): 2340.6 ticks, rounded up.
        assert_eq!(r(&t, RTCCALICFG, 2340) & RTC_CALI_RDY, 0);
        assert_ne!(r(&t, RTCCALICFG, 2341) & RTC_CALI_RDY, 0);
    }

    #[test]
    fn a_small_timeout_threshold_times_out_a_calibration_that_is_not_ready() {
        let mut t = Timg::default();
        let cfg = 1024 << 16;
        w(&mut t, RTCCALICFG, cfg, 10_000);
        w(&mut t, RTCCALICFG, cfg | RTC_CALI_START, 10_000);
        // rtc_time.c sets the threshold to 1 crystal cycle.
        w(&mut t, RTCCALICFG2, 1 << 7, 10_000);
        assert_eq!(r(&t, RTCCALICFG2, 10_007) & 1, 0);
        assert_eq!(r(&t, RTCCALICFG2, 10_008) & 1, 1, "two crystal cycles in");
        assert_eq!(
            r(&t, RTCCALICFG2, 10_000 + 1_204_706) & 1,
            0,
            "ready, so no timeout"
        );
    }

    #[test]
    fn calibration_counts_crystal_cycles_over_slow_clock_cycles() {
        let mut t = Timg::default();
        // rtc_clk_cal(RTC_CAL_RTC_MUX, 1024): select, clear, set the cycle
        // count, then start.
        let cfg = 1024 << 16;
        w(&mut t, RTCCALICFG, cfg, 0);
        w(&mut t, RTCCALICFG, cfg | RTC_CALI_START, 1000);
        // 1024 cycles of 136 kHz: 7.529 ms, 1_204_706 ticks rounded up.
        assert_eq!(r(&t, RTCCALICFG, 1000 + 1_204_705) & RTC_CALI_RDY, 0);
        assert_ne!(r(&t, RTCCALICFG, 1000 + 1_204_706) & RTC_CALI_RDY, 0);
        // 1024 * 40 MHz / 136 kHz = 301_176 crystal cycles.
        assert_eq!(r(&t, RTCCALICFG1, 2_000_000) >> 7, 301_176);
        // Clearing START drops RDY; the 8MD256 clock is 68.36 kHz.
        w(&mut t, RTCCALICFG, cfg | 1 << 13, 3_000_000);
        assert_eq!(r(&t, RTCCALICFG, 3_000_000) & RTC_CALI_RDY, 0);
        w(
            &mut t,
            RTCCALICFG,
            cfg | 1 << 13 | RTC_CALI_START,
            3_000_000,
        );
        // 1024 * 40 MHz * 256 / 17.5 MHz = 599_186.3.
        assert_eq!(r(&t, RTCCALICFG1, 9_000_000) >> 7, 599_186);
    }
}

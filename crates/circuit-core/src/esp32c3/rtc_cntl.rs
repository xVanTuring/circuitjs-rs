// SPDX-License-Identifier: GPL-2.0-or-later
//! The RTC controller (`RTC_CNTL`): the RTC timer, the reset cause, the
//! retention registers, and the RTC interrupt.
//!
//! Register offsets and reset values are from
//! `soc/esp32c3/register/soc/rtc_cntl_reg.h` (the reset value of every field
//! as the header's comments give it, folded into one value per register).
//! How software reads the timer is from ESP-IDF's `rtc_time_get`: set
//! `RTC_CNTL_TIME_UPDATE`, then read `TIME_LOW0`/`TIME_HIGH0`.
//!
//! What is modelled and what is only stored:
//! * The RTC timer counts cycles of the 136 kHz RC slow clock
//!   (`SOC_CLK_RC_SLOW_FREQ_APPROX`) from power-on; a software reset does not
//!   restart it.
//! * `RESET_STATE` reports the reset cause the chip last came up with.
//! * The interrupt enable has set/clear aliases; `INT_ST` is `RAW & ENA`.
//!   Nothing in the model raises an RTC interrupt yet, so the brownout
//!   detector and the RTC watchdog never fire.
//! * The RTC watchdog, super watchdog, clock, power and sleep registers keep
//!   what is written to them and do nothing else.

use super::TICKS_PER_SECOND;

pub const BASE: u32 = 0x6000_8000;

pub const TIME_UPDATE: u32 = 0x00C;
pub const TIME_LOW0: u32 = 0x010;
pub const TIME_HIGH0: u32 = 0x014;
pub const RESET_STATE: u32 = 0x038;
pub const INT_ENA: u32 = 0x040;
pub const INT_RAW: u32 = 0x044;
pub const INT_ST: u32 = 0x048;
pub const INT_CLR: u32 = 0x04C;
pub const STORE0: u32 = 0x050;
pub const STORE3: u32 = 0x05C;
pub const WDTFEED: u32 = 0x0A4;
pub const STORE4: u32 = 0x0B8;
/// `RTC_APB_FREQ_REG`: ESP-IDF records the APB clock here.
pub const STORE5: u32 = 0x0BC;
pub const STORE7: u32 = 0x0C4;
pub const INT_ENA_W1TS: u32 = 0x100;
pub const INT_ENA_W1TC: u32 = 0x104;
pub const DATE: u32 = 0x1FC;

/// `RTC_CNTL_TIME_UPDATE`: write 1 to capture the timer.
pub const TIME_UPDATE_BIT: u32 = 1 << 31;
/// `RTC_CNTL_SWD_FEED`, write-only, in `SWD_CONF`.
const SWD_CONF: u32 = 0x0AC;
const SWD_FEED: u32 = 1 << 31;
/// `RTC_CNTL_RESET_CAUSE_PROCPU`, bits 5:0.
const RESET_CAUSE_MASK: u32 = 0x3F;
/// The RC slow clock the timer counts.
const SLOW_CLOCK_HZ: u64 = 136_000;
/// `TIME_HIGH0` holds bits 47:32.
const TIME_HIGH_MASK: u32 = 0xFFFF;

/// Every register and its reset value, from the header.
const RESETS: &[(u32, u32)] = &[
    (0x000, 0x1c00a000), // OPTIONS0
    (0x004, 0x00000000), // SLP_TIMER0
    (0x008, 0x00000000), // SLP_TIMER1
    (0x00c, 0x00000000), // TIME_UPDATE
    (0x010, 0x00000000), // TIME_LOW0
    (0x014, 0x00000000), // TIME_HIGH0
    (0x018, 0x00000000), // STATE0
    (0x01c, 0x28140403), // TIMER1
    (0x020, 0x01000000), // TIMER2
    (0x024, 0x0a080a08), // TIMER3
    (0x028, 0x10200a08), // TIMER4
    (0x02c, 0x00008000), // TIMER5
    (0x030, 0x0a080000), // TIMER6
    (0x034, 0x00c40000), // ANA_CONF
    (0x038, 0x00003000), // RESET_STATE
    (0x03c, 0x00060000), // WAKEUP_STATE
    (0x040, 0x00000000), // INT_ENA
    (0x044, 0x00000000), // INT_RAW
    (0x048, 0x00000000), // INT_ST
    (0x04c, 0x00000000), // INT_CLR
    (0x050, 0x00000000), // STORE0
    (0x054, 0x00000000), // STORE1
    (0x058, 0x00000000), // STORE2
    (0x05c, 0x00000000), // STORE3
    (0x060, 0x00066c80), // EXT_XTL_CONF
    (0x064, 0x00000000), // EXT_WAKEUP_CONF
    (0x068, 0x00000000), // SLP_REJECT_CONF
    (0x06c, 0x00000000), // CPU_PERIOD_CONF
    (0x070, 0x11583218), // CLK_CONF
    (0x074, 0x00400000), // SLOW_CLK_CONF
    (0x078, 0x0ab0be0a), // SDIO_CONF
    (0x07c, 0x00010800), // BIAS_CONF
    (0x080, 0xa0000000), // RTC_CNTL (regulator)
    (0x084, 0x00000000), // PWC
    (0x088, 0x00555010), // DIG_PWC
    (0x08c, 0xaa805080), // DIG_ISO
    (0x090, 0x00013214), // WDTCONFIG0
    (0x094, 0x00030d40), // WDTCONFIG1
    (0x098, 0x00013880), // WDTCONFIG2
    (0x09c, 0x00000fff), // WDTCONFIG3
    (0x0a0, 0x00000fff), // WDTCONFIG4
    (0x0a4, 0x00000000), // WDTFEED
    (0x0a8, 0x50d83aa1), // WDTWPROTECT
    (0x0ac, 0x04b00000), // SWD_CONF
    (0x0b0, 0x8f1d312a), // SWD_WPROTECT
    (0x0b4, 0x00000000), // SW_CPU_STALL
    (0x0b8, 0x00000000), // STORE4
    (0x0bc, 0x00000000), // STORE5
    (0x0c0, 0x00000000), // STORE6
    (0x0c4, 0x00000000), // STORE7
    (0x0c8, 0x00000000), // LOW_POWER_ST
    (0x0cc, 0x00000000), // DIAG0
    (0x0d0, 0x00000000), // PAD_HOLD
    (0x0d4, 0x00000000), // DIG_PAD_HOLD
    (0x0d8, 0x43ff0010), // BROWN_OUT
    (0x0dc, 0x00000000), // TIME_LOW1
    (0x0e0, 0x00000000), // TIME_HIGH1
    (0x0e4, 0x00000000), // XTAL32K_CLK_FACTOR
    (0x0e8, 0x0ff00000), // XTAL32K_CONF
    (0x0ec, 0x00000000), // USB_CONF
    (0x0f0, 0x00000000), // SLP_REJECT_CAUSE
    (0x0f4, 0x00000000), // OPTION1
    (0x0f8, 0x00000000), // SLP_WAKEUP_CAUSE
    (0x0fc, 0x0000c800), // ULP_CP_TIMER_1
    (0x100, 0x00000000), // INT_ENA_W1TS
    (0x104, 0x00000000), // INT_ENA_W1TC
    (0x108, 0xa0d00000), // RETENTION_CTRL
    (0x10c, 0x00000007), // FIB_SEL
    (0x110, 0x00000000), // GPIO_WAKEUP
    (0x114, 0x00000000), // DBG_SEL
    (0x118, 0x00000000), // DBG_MAP
    (0x11c, 0x00000000), // SENSOR_CTRL
    (0x120, 0x00000000), // DBG_SAR_SEL
    (0x124, 0x00000000), // PG_CTRL
    (0x1fc, 0x02007270), // DATE
];

/// Offsets up to `DATE`, four bytes apart.
const SLOTS: usize = (DATE / 4) as usize + 1;

pub struct RtcCntl {
    regs: [u32; SLOTS],
    present: [bool; SLOTS],
}

impl Default for RtcCntl {
    fn default() -> Self {
        let mut r = RtcCntl {
            regs: [0; SLOTS],
            present: [false; SLOTS],
        };
        for &(off, v) in RESETS {
            r.regs[(off / 4) as usize] = v;
            r.present[(off / 4) as usize] = true;
        }
        r
    }
}

fn slot(off: u32) -> usize {
    (off / 4) as usize
}

fn is_store(off: u32) -> bool {
    (STORE0..=STORE3).contains(&off) || (STORE4..=STORE7).contains(&off)
}

impl RtcCntl {
    /// The RTC timer at `now`: slow clock cycles since power-on.
    pub fn timer(now: u64) -> u64 {
        ((now as u128 * SLOW_CLOCK_HZ as u128) / TICKS_PER_SECOND as u128) as u64
    }

    /// Record the cause the chip came out of reset with.
    pub fn set_reset_cause(&mut self, reason: u32) {
        let r = &mut self.regs[slot(RESET_STATE)];
        *r = (*r & !RESET_CAUSE_MASK) | (reason & RESET_CAUSE_MASK);
    }

    /// Carry the registers that survive a reset of the digital core (the
    /// eight `STORE` registers) over from the chip before the reset.
    pub fn retain_from(&mut self, before: &RtcCntl) {
        for (i, v) in before.regs.iter().enumerate() {
            if is_store(4 * i as u32) {
                self.regs[i] = *v;
            }
        }
    }

    /// Whether the RTC interrupt line is asserted.
    pub fn irq(&self) -> bool {
        self.regs[slot(INT_RAW)] & self.regs[slot(INT_ENA)] != 0
    }

    pub fn read(&self, off: u32) -> Option<u32> {
        if off % 4 != 0 || off > DATE || !self.present[slot(off)] {
            return None;
        }
        Some(match off {
            INT_ST => self.regs[slot(INT_RAW)] & self.regs[slot(INT_ENA)],
            TIME_UPDATE => self.regs[slot(off)] & !TIME_UPDATE_BIT,
            SWD_CONF => self.regs[slot(off)] & !SWD_FEED,
            INT_CLR | INT_ENA_W1TS | INT_ENA_W1TC | WDTFEED => 0,
            _ => self.regs[slot(off)],
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        if off % 4 != 0 || off > DATE || !self.present[slot(off)] {
            return false;
        }
        match off {
            TIME_UPDATE => {
                if v & TIME_UPDATE_BIT != 0 {
                    let t = Self::timer(now);
                    self.regs[slot(TIME_LOW0)] = t as u32;
                    self.regs[slot(TIME_HIGH0)] = (t >> 32) as u32 & TIME_HIGH_MASK;
                }
                self.regs[slot(off)] = v & !TIME_UPDATE_BIT;
            }
            TIME_LOW0 | TIME_HIGH0 | INT_RAW | INT_ST => {}
            RESET_STATE => {
                // The cause bits are read-only; the rest of the register is not.
                let r = &mut self.regs[slot(off)];
                *r = (*r & RESET_CAUSE_MASK) | (v & !RESET_CAUSE_MASK);
            }
            INT_CLR => self.regs[slot(INT_RAW)] &= !v,
            INT_ENA_W1TS => self.regs[slot(INT_ENA)] |= v,
            INT_ENA_W1TC => self.regs[slot(INT_ENA)] &= !v,
            _ => self.regs[slot(off)] = v,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_values_come_from_the_header() {
        let r = RtcCntl::default();
        assert_eq!(r.read(0x000), Some(0x1C00_A000));
        assert_eq!(r.read(0x070), Some(0x1158_3218));
        assert_eq!(r.read(DATE), Some(0x0200_7270));
        assert_eq!(r.read(0x128), None, "a gap in the map");
        assert_eq!(r.read(0x800), None);
    }

    #[test]
    fn the_timer_counts_slow_clock_cycles_once_captured() {
        let mut r = RtcCntl::default();
        // Two seconds: 272_000 cycles of 136 kHz. Nothing moves until the
        // capture bit is written.
        let now = 2 * TICKS_PER_SECOND;
        assert_eq!(r.read(TIME_LOW0), Some(0));
        assert!(r.write(TIME_UPDATE, TIME_UPDATE_BIT, now));
        assert_eq!(r.read(TIME_LOW0), Some(272_000));
        assert_eq!(r.read(TIME_HIGH0), Some(0));
        assert_eq!(
            r.read(TIME_UPDATE),
            Some(0),
            "the capture bit is write-only"
        );
        // Nine hours: 4_406_400_000 cycles, past 32 bits.
        r.write(TIME_UPDATE, TIME_UPDATE_BIT, 9 * 3600 * TICKS_PER_SECOND);
        assert_eq!(r.read(TIME_HIGH0), Some(1));
        assert_eq!(
            r.read(TIME_LOW0),
            Some((4_406_400_000u64 - (1 << 32)) as u32)
        );
    }

    #[test]
    fn the_reset_cause_is_read_only() {
        let mut r = RtcCntl::default();
        r.set_reset_cause(12);
        r.write(RESET_STATE, 0, 0);
        assert_eq!(r.read(RESET_STATE), Some(12));
    }

    #[test]
    fn interrupt_enable_has_set_and_clear_aliases() {
        let mut r = RtcCntl::default();
        r.write(INT_ENA_W1TS, 0b1010, 0);
        r.write(INT_ENA_W1TC, 0b0010, 0);
        assert_eq!(r.read(INT_ENA), Some(0b1000));
        r.regs[slot(INT_RAW)] = 0b1100;
        assert_eq!(r.read(INT_ST), Some(0b1000));
        assert!(r.irq());
        r.write(INT_CLR, 0b1000, 0);
        assert!(!r.irq());
        assert_eq!(r.read(INT_RAW), Some(0b0100));
    }

    #[test]
    fn store_registers_survive_a_digital_reset_and_nothing_else_does() {
        let mut before = RtcCntl::default();
        before.write(STORE0, 0xAAAA, 0);
        before.write(STORE7, 0xBBBB, 0);
        before.write(0x070, 0, 0);
        let mut after = RtcCntl::default();
        after.retain_from(&before);
        assert_eq!(after.read(STORE0), Some(0xAAAA));
        assert_eq!(after.read(STORE7), Some(0xBBBB));
        assert_eq!(after.read(0x070), Some(0x1158_3218));
    }
}

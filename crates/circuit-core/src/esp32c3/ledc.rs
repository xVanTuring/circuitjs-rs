// SPDX-License-Identifier: GPL-2.0-or-later
//! The LED PWM controller (LEDC): four low-speed timers and six channels.
//!
//! Register layout and reset values are from
//! `soc/esp32c3/register/soc/ledc_reg.h`; how ESP-IDF programs them from
//! `hal/esp32c3/include/hal/ledc_ll.h`.
//!
//! A timer counts `0..2^DUTY_RES` from the clock `LEDC_CONF.APB_CLK_SEL`
//! picks (1: APB, 80 MHz; 2: RC_FAST, 17.5 MHz nominal; 3: XTAL, 40 MHz),
//! divided by `CLK_DIV`, which has 8 fractional bits. A channel's output
//! (signal 45 + n in the GPIO matrix) is high while `HPOINT <= count <
//! HPOINT + DUTY`, wrapping past the end of the period, and sits at
//! `IDLE_LV` while `SIG_OUT_EN` is clear.
//!
//! Model choices:
//! * Edges land on the tick the counter reaches the compare value, computed
//!   exactly from the divider; the run loop is woken for each one.
//! * `PARA_UP` on a channel applies `TIMER_SEL`, `SIG_OUT_EN` and `IDLE_LV`
//!   at once, and `HPOINT`, `DUTY` and the fade fields at the start of the
//!   timer's next period (at once if the timer is stopped).
//! * A fade (`DUTY_START`) steps the duty by `DUTY_SCALE` every
//!   `DUTY_CYCLE` periods, `DUTY_NUM` times, then raises `DUTY_CHNG_END`.
//! * The duty's 4 fractional bits (dithering) are ignored, and so is the
//!   overflow counter (`OVF_CNT_*`).
//! * The RC_FAST clock is exactly 17.5 MHz; nothing calibrates it.

use super::TICKS_PER_SECOND;

pub const BASE: u32 = 0x6001_9000;
pub const CHANNELS: usize = 6;
pub const TIMERS: usize = 4;
/// `LEDC_LS_SIG_OUT0_IDX`.
pub const SIG_OUT0: u32 = 45;

const CH_CONF0: u32 = 0x00;
const CH_HPOINT: u32 = 0x04;
const CH_DUTY: u32 = 0x08;
const CH_CONF1: u32 = 0x0C;
const CH_DUTY_R: u32 = 0x10;
const TIMER0_CONF: u32 = 0xA0;
const TIMER0_VALUE: u32 = 0xA4;
const INT_RAW: u32 = 0xC0;
const INT_ST: u32 = 0xC4;
const INT_ENA: u32 = 0xC8;
const INT_CLR: u32 = 0xCC;
const CONF: u32 = 0xD0;
const DATE: u32 = 0xFC;

const SIG_OUT_EN: u32 = 1 << 2;
const IDLE_LV: u32 = 1 << 3;
const CH_PARA_UP: u32 = 1 << 4;
const OVF_CNT_RESET: u32 = 1 << 16;
const DUTY_START: u32 = 1 << 31;
const DUTY_INC: u32 = 1 << 30;
const TIMER_PAUSE: u32 = 1 << 22;
const TIMER_RST: u32 = 1 << 23;
const TIMER_PARA_UP: u32 = 1 << 25;
const CLK_EN: u32 = 1 << 31;

/// The tick-exact state of one timer's counter: `base` counts at `origin`,
/// advancing while `running`.
#[derive(Clone, Copy)]
struct Timer {
    conf: u32,
    res: u32,
    div: u32,
    origin: u64,
    base: u64,
    running: bool,
    /// Periods completed, as of the last update, for the overflow interrupt.
    periods: u64,
}

/// Channel settings that wait for the start of a period.
#[derive(Clone, Copy)]
struct Staged {
    hpoint: u32,
    duty: u32,
    conf1: u32,
}

#[derive(Clone, Copy)]
struct Fade {
    up: bool,
    num: u32,
    cycle: u32,
    scale: u32,
    periods: u32,
}

#[derive(Clone, Copy)]
struct Channel {
    conf0: u32,
    hpoint_reg: u32,
    duty_reg: u32,
    conf1: u32,
    // In effect:
    timer: usize,
    out_en: bool,
    idle: bool,
    hpoint: u32,
    /// Duty in 1/16 counts, as `DUTY_R` reports it.
    duty: u32,
    staged: Option<Staged>,
    fade: Option<Fade>,
    /// The tick through which edges have been worked out.
    cursor: u64,
    level: bool,
}

pub struct Ledc {
    timers: [Timer; TIMERS],
    channels: [Channel; CHANNELS],
    int_raw: u32,
    int_ena: u32,
    conf: u32,
    date: u32,
    /// Output changes since the last collection: (tick, signal, level).
    edges: Vec<(u64, u32, bool)>,
}

impl Default for Ledc {
    fn default() -> Self {
        let timer = Timer {
            conf: TIMER_RST,
            res: 0,
            div: 0,
            origin: 0,
            base: 0,
            running: false,
            periods: 0,
        };
        let channel = Channel {
            conf0: 0,
            hpoint_reg: 0,
            duty_reg: 0,
            conf1: DUTY_INC,
            timer: 0,
            out_en: false,
            idle: false,
            hpoint: 0,
            duty: 0,
            staged: None,
            fade: None,
            cursor: 0,
            level: false,
        };
        Ledc {
            timers: [timer; TIMERS],
            channels: [channel; CHANNELS],
            int_raw: 0,
            int_ena: 0,
            conf: 0,
            date: 0x1906_1700,
            edges: Vec::new(),
        }
    }
}

impl Timer {
    fn period(&self) -> u64 {
        1 << self.res.min(20)
    }
}

impl Ledc {
    /// The PWM clock. `CLK_EN` is stored but gates nothing: ESP-IDF never
    /// sets it on this chip (`ledc_ll_enable_clock` is empty) and gates the
    /// block from the system registers instead, which are not modelled.
    fn clock_hz(&self) -> Option<u64> {
        match self.conf & 3 {
            1 => Some(80_000_000),
            2 => Some(17_500_000),
            3 => Some(40_000_000),
            _ => None,
        }
    }

    /// Whether timer `t` can count: out of reset, not paused, clocked, and
    /// with a divider of at least 1.
    fn can_run(&self, t: usize) -> bool {
        let tm = &self.timers[t];
        tm.conf & (TIMER_RST | TIMER_PAUSE) == 0 && self.clock_hz().is_some() && tm.div >= 256
    }

    /// The count timer `t` has reached at `tick` (not wrapped).
    fn count_at(&self, t: usize, tick: u64) -> u64 {
        let tm = &self.timers[t];
        match self.clock_hz() {
            Some(hz) if tm.running && tick >= tm.origin => {
                let elapsed = (tick - tm.origin) as u128;
                let counts =
                    elapsed * hz as u128 * 256 / (TICKS_PER_SECOND as u128 * tm.div as u128);
                tm.base + counts as u64
            }
            _ => tm.base,
        }
    }

    /// The first tick at which timer `t` shows `count` (`count` >= base).
    fn tick_of(&self, t: usize, count: u64) -> u64 {
        let tm = &self.timers[t];
        let hz = self.clock_hz().unwrap_or(1) as u128;
        let num = (count - tm.base) as u128 * tm.div as u128 * TICKS_PER_SECOND as u128;
        let den = hz * 256;
        tm.origin + num.div_ceil(den) as u64
    }

    /// Restart timer `t`'s bookkeeping at `now`, keeping its position in the
    /// period, after anything that changes how it counts.
    fn reanchor(&mut self, t: usize, now: u64, position: u64) {
        let running = self.can_run(t);
        let tm = &mut self.timers[t];
        tm.base = if tm.conf & TIMER_RST != 0 {
            0
        } else {
            position % tm.period()
        };
        tm.origin = now;
        tm.running = running;
        tm.periods = 0;
    }

    fn level(&self, c: usize, count: u64) -> bool {
        let ch = &self.channels[c];
        if !ch.out_en {
            return ch.idle;
        }
        let p = self.timers[ch.timer].period();
        let pos = count % p;
        let (h, d) = (ch.hpoint as u64, (ch.duty >> 4) as u64);
        if d == 0 {
            return false;
        }
        (pos >= h && pos < h + d) || (h + d > p && pos < h + d - p)
    }

    /// The next count after `count` where channel `c`'s output may change
    /// or a period boundary needs handling.
    fn next_point(&self, c: usize, count: u64) -> u64 {
        let ch = &self.channels[c];
        let p = self.timers[ch.timer].period();
        let start = count - count % p;
        let (h, d) = (ch.hpoint as u64 % p, (ch.duty >> 4) as u64);
        let mut best = start + p;
        if ch.out_en && d > 0 && d < p {
            for at in [h, (h + d) % p] {
                for base in [start, start + p] {
                    if base + at > count && base + at < best {
                        best = base + at;
                    }
                }
            }
        }
        best
    }

    /// At the start of a period: apply staged settings, step a fade.
    fn period_start(&mut self, c: usize) {
        let ch = &mut self.channels[c];
        if let Some(s) = ch.staged.take() {
            ch.hpoint = s.hpoint & 0x3FFF;
            ch.duty = s.duty & 0x7FFFF;
            ch.fade = (s.conf1 & DUTY_START != 0).then_some(Fade {
                up: s.conf1 & DUTY_INC != 0,
                num: (s.conf1 >> 20) & 0x3FF,
                cycle: ((s.conf1 >> 10) & 0x3FF).max(1),
                scale: s.conf1 & 0x3FF,
                periods: 0,
            });
            return;
        }
        let mut done = false;
        if let Some(f) = &mut ch.fade {
            f.periods += 1;
            if f.periods >= f.cycle {
                f.periods = 0;
                if f.num > 0 {
                    let step = f.scale << 4;
                    ch.duty = if f.up {
                        (ch.duty + step).min(0x7FFFF)
                    } else {
                        ch.duty.saturating_sub(step)
                    };
                    f.num -= 1;
                }
                done = f.num == 0;
            }
        }
        if done {
            ch.fade = None;
            ch.conf1 &= !DUTY_START;
            self.int_raw |= 1 << (4 + c);
        }
    }

    fn set_level(&mut self, c: usize, level: bool, tick: u64) {
        if self.channels[c].level != level {
            self.channels[c].level = level;
            self.edges.push((tick, SIG_OUT0 + c as u32, level));
        }
    }

    /// Work out every edge and period boundary up to `now`.
    pub fn update(&mut self, now: u64) {
        for c in 0..CHANNELS {
            let t = self.channels[c].timer;
            if !self.timers[t].running || now < self.channels[c].cursor {
                self.channels[c].cursor = self.channels[c].cursor.max(now);
                continue;
            }
            loop {
                let from = self.count_at(t, self.channels[c].cursor);
                let point = self.next_point(c, from);
                let at = self.tick_of(t, point);
                if at > now {
                    break;
                }
                self.channels[c].cursor = at;
                if point % self.timers[t].period() == 0 {
                    self.period_start(c);
                }
                let level = self.level(c, point);
                self.set_level(c, level, at);
            }
            self.channels[c].cursor = now;
        }
        for t in 0..TIMERS {
            if !self.timers[t].running {
                continue;
            }
            let periods = self.count_at(t, now) / self.timers[t].period();
            if periods > self.timers[t].periods {
                self.timers[t].periods = periods;
                self.int_raw |= 1 << t;
            }
        }
    }

    /// The tick of the next edge or boundary, if any.
    pub fn next_event(&self, now: u64) -> u64 {
        let mut next = u64::MAX;
        for c in 0..CHANNELS {
            let t = self.channels[c].timer;
            if !self.timers[t].running {
                continue;
            }
            let ch = &self.channels[c];
            let d = (ch.duty >> 4) as u64;
            let toggles = ch.out_en && d > 0 && d < self.timers[t].period();
            if !toggles && ch.staged.is_none() && ch.fade.is_none() {
                continue;
            }
            let point = self.next_point(c, self.count_at(t, now));
            next = next.min(self.tick_of(t, point));
        }
        for t in 0..TIMERS {
            let tm = &self.timers[t];
            if tm.running && self.int_ena >> t & 1 != 0 {
                next = next.min(self.tick_of(t, (tm.periods + 1) * tm.period()));
            }
        }
        next
    }

    /// Output changes since the last call: (tick, signal, level).
    pub fn take_edges(&mut self) -> Vec<(u64, u32, bool)> {
        std::mem::take(&mut self.edges)
    }

    /// The current level of each channel's output signal.
    pub fn signal(&self, c: usize) -> bool {
        self.channels[c].level
    }

    pub fn irq(&self) -> bool {
        self.int_raw & self.int_ena != 0
    }

    /// Re-evaluate channel `c`'s output at `now`, after a change that is not
    /// a timer event.
    fn refresh(&mut self, c: usize, now: u64) {
        let t = self.channels[c].timer;
        let level = self.level(c, self.count_at(t, now));
        self.set_level(c, level, now);
        self.channels[c].cursor = now;
    }

    pub fn read(&self, off: u32, now: u64) -> Option<u32> {
        if off % 4 != 0 {
            return None;
        }
        let ch_block = CH_DUTY_R + 4;
        Some(match off {
            o if o < ch_block * CHANNELS as u32 => {
                let ch = &self.channels[(o / ch_block) as usize];
                match o % ch_block {
                    CH_CONF0 => ch.conf0,
                    CH_HPOINT => ch.hpoint_reg,
                    CH_DUTY => ch.duty_reg,
                    CH_CONF1 => ch.conf1,
                    _ => ch.duty,
                }
            }
            o if (TIMER0_CONF..TIMER0_CONF + 8 * TIMERS as u32).contains(&o) => {
                let t = ((o - TIMER0_CONF) / 8) as usize;
                if (o - TIMER0_CONF) % 8 == TIMER0_VALUE - TIMER0_CONF {
                    let tm = &self.timers[t];
                    (self.count_at(t, now) % tm.period()) as u32
                } else {
                    self.timers[t].conf
                }
            }
            INT_RAW => self.int_raw,
            INT_ST => self.int_raw & self.int_ena,
            INT_ENA => self.int_ena,
            INT_CLR => 0,
            CONF => self.conf,
            DATE => self.date,
            _ => return None,
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        if off % 4 != 0 {
            return false;
        }
        self.update(now);
        let ch_block = CH_DUTY_R + 4;
        match off {
            o if o < ch_block * CHANNELS as u32 => {
                let c = (o / ch_block) as usize;
                match o % ch_block {
                    CH_CONF0 => self.write_conf0(c, v, now),
                    CH_HPOINT => self.channels[c].hpoint_reg = v & 0x3FFF,
                    CH_DUTY => self.channels[c].duty_reg = v & 0x7FFFF,
                    CH_CONF1 => self.channels[c].conf1 = v,
                    _ => {}
                }
            }
            o if (TIMER0_CONF..TIMER0_CONF + 8 * TIMERS as u32).contains(&o) => {
                if (o - TIMER0_CONF) % 8 == 0 {
                    self.write_timer_conf(((o - TIMER0_CONF) / 8) as usize, v, now);
                }
            }
            INT_RAW | INT_ST => {}
            INT_ENA => self.int_ena = v & 0xFFFF,
            INT_CLR => self.int_raw &= !v,
            CONF => {
                let positions: Vec<u64> = (0..TIMERS).map(|t| self.count_at(t, now)).collect();
                self.conf = v & (CLK_EN | 3);
                for (t, p) in positions.into_iter().enumerate() {
                    self.reanchor(t, now, p);
                }
                for c in 0..CHANNELS {
                    self.refresh(c, now);
                }
            }
            DATE => self.date = v,
            _ => return false,
        }
        true
    }

    fn write_conf0(&mut self, c: usize, v: u32, now: u64) {
        self.channels[c].conf0 = v & !(CH_PARA_UP | OVF_CNT_RESET);
        if v & CH_PARA_UP == 0 {
            return;
        }
        let ch = &mut self.channels[c];
        ch.timer = (v & 3) as usize;
        ch.out_en = v & SIG_OUT_EN != 0;
        ch.idle = v & IDLE_LV != 0;
        ch.staged = Some(Staged {
            hpoint: ch.hpoint_reg,
            duty: ch.duty_reg,
            conf1: ch.conf1,
        });
        if !self.timers[ch.timer].running {
            self.period_start(c);
        }
        self.refresh(c, now);
    }

    fn write_timer_conf(&mut self, t: usize, v: u32, now: u64) {
        let position = self.count_at(t, now);
        let tm = &mut self.timers[t];
        tm.conf = v & !TIMER_PARA_UP;
        if v & TIMER_PARA_UP != 0 {
            tm.res = v & 0xF;
            tm.div = (v >> 4) & 0x3_FFFF;
        }
        self.reanchor(t, now, position);
        for c in 0..CHANNELS {
            if self.channels[c].timer == t {
                self.refresh(c, now);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XTAL: u32 = CLK_EN | 3;

    /// Timer 0 at 1 kHz with 8 bits on the 40 MHz crystal, as `analogWrite`
    /// sets it up: 40 MHz / 1000 Hz / 256 = 156.25.
    fn khz_timer(l: &mut Ledc) {
        l.write(CONF, XTAL, 0);
        l.write(TIMER0_CONF, 8 | 40_000 << 4 | TIMER_PARA_UP, 0);
    }

    fn channel0(l: &mut Ledc, duty: u32, now: u64) {
        l.write(CH_HPOINT, 0, now);
        l.write(CH_DUTY, duty << 4, now);
        l.write(CH_CONF1, DUTY_START | DUTY_INC | 1 << 20 | 1 << 10, now);
        l.write(CH_CONF0, SIG_OUT_EN | CH_PARA_UP, now);
    }

    /// Advance from `from` to `to` the way the run loop does, waking at each
    /// event.
    fn run(l: &mut Ledc, from: u64, to: u64) -> Vec<(u64, bool)> {
        let mut now = from;
        while now < to {
            now = l.next_event(now).clamp(now + 1, to);
            l.update(now);
        }
        l.take_edges().into_iter().map(|(t, _, v)| (t, v)).collect()
    }

    #[test]
    fn a_quarter_duty_1khz_wave_has_exact_edges() {
        let mut l = Ledc::default();
        khz_timer(&mut l);
        channel0(&mut l, 64, 0);
        // One period is 160_000 ticks; 64 counts of 256 are 40_000.
        let edges = run(&mut l, 0, 480_001);
        assert_eq!(
            edges,
            vec![
                (160_000, true),
                (200_000, false),
                (320_000, true),
                (360_000, false),
                (480_000, true),
            ],
            "the new duty starts with the next period"
        );
        assert_eq!(l.read(CH_DUTY_R, 480_001), Some(64 << 4));
        assert_eq!(l.read(TIMER0_VALUE, 480_001), Some(0));
        assert_eq!(l.read(TIMER0_VALUE, 480_000 + 80_000), Some(128));
    }

    #[test]
    fn zero_and_full_duty_hold_the_output() {
        let mut l = Ledc::default();
        khz_timer(&mut l);
        channel0(&mut l, 256, 0);
        assert_eq!(run(&mut l, 0, 1_000_000), vec![(160_000, true)]);
        let mut l = Ledc::default();
        khz_timer(&mut l);
        channel0(&mut l, 0, 0);
        assert!(run(&mut l, 0, 1_000_000).is_empty());
    }

    #[test]
    fn a_disabled_output_sits_at_its_idle_level() {
        let mut l = Ledc::default();
        khz_timer(&mut l);
        l.write(CH_CONF0, IDLE_LV | CH_PARA_UP, 5);
        assert_eq!(l.take_edges(), vec![(5, SIG_OUT0, true)]);
        // The staged duty waits for the period boundary; after that there
        // is nothing to do.
        assert_eq!(l.next_event(5), 160_000);
        assert!(run(&mut l, 5, 1_000_000).is_empty());
        assert_eq!(l.next_event(1_000_000), u64::MAX);
    }

    #[test]
    fn a_fade_steps_the_duty_and_raises_its_interrupt() {
        let mut l = Ledc::default();
        khz_timer(&mut l);
        l.write(INT_ENA, 1 << 4, 0);
        l.write(CH_DUTY, 10 << 4, 0);
        // Up by 5 every 2 periods, 3 times.
        l.write(CH_CONF1, DUTY_START | DUTY_INC | 3 << 20 | 2 << 10 | 5, 0);
        l.write(CH_CONF0, SIG_OUT_EN | CH_PARA_UP, 0);
        run(&mut l, 0, 160_000 * 3 + 1);
        assert_eq!(l.read(CH_DUTY_R, 0), Some(15 << 4));
        assert!(!l.irq());
        run(&mut l, 160_000 * 3 + 1, 160_000 * 7 + 1);
        assert_eq!(l.read(CH_DUTY_R, 0), Some(25 << 4));
        assert!(l.irq());
        assert_eq!(l.read(CH_CONF1, 0).unwrap() & DUTY_START, 0);
    }

    #[test]
    fn the_timer_overflow_interrupt_comes_once_a_period() {
        let mut l = Ledc::default();
        khz_timer(&mut l);
        l.write(INT_ENA, 1, 0);
        assert_eq!(l.next_event(0), 160_000);
        l.update(159_999);
        assert!(!l.irq());
        l.update(160_000);
        assert!(l.irq());
        l.write(INT_CLR, 1, 170_000);
        assert!(!l.irq());
        assert_eq!(l.next_event(170_000), 320_000);
    }

    #[test]
    fn a_timer_held_in_reset_does_not_count() {
        let mut l = Ledc::default();
        l.write(CONF, XTAL, 0);
        l.write(TIMER0_CONF, 8 | 40_000 << 4 | TIMER_RST | TIMER_PARA_UP, 0);
        channel0(&mut l, 64, 0);
        assert_eq!(l.next_event(0), u64::MAX);
        assert_eq!(l.read(TIMER0_VALUE, 1_000_000), Some(0));
        assert_eq!(
            l.take_edges(),
            vec![(0, SIG_OUT0, true)],
            "count 0 is inside the duty"
        );
    }
}

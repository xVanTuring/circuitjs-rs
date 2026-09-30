// SPDX-License-Identifier: GPL-2.0-or-later
//! The RP2040's PWM block (datasheet §4.5; pico-sdk `hardware/regs/pwm.h`):
//! eight slices, each a 16-bit counter with a fractional clock divider and
//! two compare channels, A on the even GPIO and B on the odd one (GPIOn is
//! slice `n / 2 mod 8`).
//!
//! The counter is evaluated from time rather than stepped: slice time is
//! counted in ticks of the divided clock, tick k falling on `clk_sys` cycle
//! `base + ⌊k × div16 / 16⌋` (`div16` is `DIV.INT × 16 + DIV.FRAC`), and the
//! run loop is only asked to look again at the next output edge or, when
//! something depends on it, the next wrap. Every edge reaches its pins with
//! the exact cycle, so a circuit or a part reading the pin trace sees true
//! duty cycles.
//!
//! Model choices:
//!
//! * `CC` and `TOP` are double-buffered as on the chip: while the slice runs,
//!   writes take effect at the next wrap.
//! * Channel B as an input (`DIVMODE` gated or edge-counting) is not
//!   modelled: the counter stops in those modes. `PH_ADV`/`PH_RET` are
//!   ignored.
//! * A write to `CSR`, `DIV` or `CTR` restarts the tick grid at that cycle.

pub const BASE: u32 = 0x4005_0000;
pub const SLICES: usize = 8;

/// What a slice's counter does with each tick.
#[derive(Clone, Copy, Debug, Default)]
struct Slice {
    csr: u32,
    div: u32,
    /// Live and pending (double-buffered) compare values and wrap.
    cc: u32,
    top: u32,
    cc_next: u32,
    top_next: u32,
    /// Position in the counting pattern at `base` (for phase-correct mode,
    /// 0..2·TOP counts up then down).
    pos0: u64,
    base: u64,
    /// Ticks already accounted for, from `base`.
    done: u64,
    /// Output levels (after inversion) as last reported, A then B.
    out: [bool; 2],
}

impl Slice {
    fn running(&self) -> bool {
        self.csr & 1 != 0 && self.csr >> 4 & 3 == 0
    }

    fn phase_correct(&self) -> bool {
        self.csr & 2 != 0
    }

    fn div16(&self) -> u64 {
        let int = u64::from(self.div >> 4 & 0xFF);
        let int = if int == 0 { 256 } else { int };
        int * 16 + u64::from(self.div & 0xF)
    }

    /// Length of one counting pattern in ticks.
    fn period(&self) -> u64 {
        let top = u64::from(self.top);
        if self.phase_correct() {
            (2 * top).max(1)
        } else {
            top + 1
        }
    }

    fn pos(&self, k: u64) -> u64 {
        (self.pos0 + k) % self.period()
    }

    fn counter_at_pos(&self, p: u64) -> u32 {
        let top = u64::from(self.top);
        if self.phase_correct() && p > top {
            (2 * top - p) as u32
        } else {
            p as u32
        }
    }

    /// Ticks elapsed from `base` by cycle `now`.
    fn ticks_at(&self, now: u64) -> u64 {
        if !self.running() || now < self.base {
            return 0;
        }
        let d = now - self.base;
        ((d + 1) * 16 - 1) / self.div16()
    }

    fn cycle_of_tick(&self, k: u64) -> u64 {
        self.base + k * self.div16() / 16
    }

    fn cc_of(&self, ch: usize) -> u32 {
        (self.cc >> (16 * ch)) & 0xFFFF
    }

    /// Channel `ch`'s output at counter value `ctr`, after inversion.
    fn level(&self, ch: usize, ctr: u32) -> bool {
        let high = ctr < self.cc_of(ch);
        high ^ (self.csr >> (2 + ch) & 1 != 0)
    }

    /// The positions within a pattern where channel `ch` changes.
    fn edge_positions(&self, ch: usize) -> Vec<u64> {
        let cc = u64::from(self.cc_of(ch));
        let top = u64::from(self.top);
        if cc == 0 || cc > top {
            return Vec::new();
        }
        if self.phase_correct() {
            // Falls counting up through cc, rises counting down to cc - 1.
            vec![cc, 2 * top - (cc - 1)]
        } else {
            vec![0, cc]
        }
    }

    /// The first tick after `k` whose position is `target`.
    fn next_at(&self, k: u64, target: u64) -> u64 {
        let l = self.period();
        let p = self.pos(k);
        k + ((target + l - p - 1) % l) + 1
    }

    fn wants_wraps(&self, inte: bool) -> bool {
        inte || self.cc_next != self.cc || self.top_next != self.top
    }

    /// The next tick after `k` at which anything happens.
    fn next_tick(&self, k: u64, inte: bool) -> Option<u64> {
        if !self.running() {
            return None;
        }
        let mut best: Option<u64> = None;
        let mut consider = |t: u64| best = Some(best.map_or(t, |b: u64| b.min(t)));
        for ch in 0..2 {
            for e in self.edge_positions(ch) {
                consider(self.next_at(k, e));
            }
        }
        if self.wants_wraps(inte) {
            consider(self.next_at(k, 0));
        }
        best
    }

    /// Restart the tick grid at `now`, keeping the counter where it is.
    fn rebase(&mut self, now: u64) {
        let k = self.ticks_at(now);
        self.pos0 = self.pos(k);
        self.base = now;
        self.done = 0;
    }
}

#[derive(Clone, Debug, Default)]
pub struct Pwm {
    slices: [Slice; SLICES],
    intr: u32,
    inte: u32,
    intf: u32,
    /// Output changes waiting for the pins: (cycle, gpio, level).
    edges: Vec<(u64, usize, bool)>,
}

/// The GPIOs a slice's channel appears on.
pub fn pins_of(slice: usize, ch: usize) -> impl Iterator<Item = usize> {
    [2 * slice + ch, 2 * slice + ch + 16]
        .into_iter()
        .filter(|&g| g < 30)
}

impl Pwm {
    /// Report both channels' levels of slice `s` as they stand, at `now`.
    fn refresh_outputs(&mut self, s: usize, now: u64) {
        let sl = &self.slices[s];
        let ctr = sl.counter_at_pos(sl.pos(sl.done));
        let levels = [sl.level(0, ctr), sl.level(1, ctr)];
        for (ch, &lv) in levels.iter().enumerate() {
            self.slices[s].out[ch] = lv;
            for g in pins_of(s, ch) {
                self.edges.push((now, g, lv));
            }
        }
    }

    /// Advance every slice to `now`, collecting output edges and wraps.
    pub fn update(&mut self, now: u64) {
        for s in 0..SLICES {
            let inte = self.inte >> s & 1 != 0;
            loop {
                let sl = &self.slices[s];
                let Some(k) = sl.next_tick(sl.done, inte) else {
                    break;
                };
                let t = sl.cycle_of_tick(k);
                if t > now {
                    break;
                }
                let sl = &mut self.slices[s];
                sl.done = k;
                if sl.pos(k) == 0 {
                    // A wrap: latch the buffered values and the interrupt.
                    self.intr |= 1 << s;
                    if sl.cc != sl.cc_next || sl.top != sl.top_next {
                        sl.cc = sl.cc_next;
                        sl.top = sl.top_next;
                        sl.pos0 = 0;
                        sl.base = t;
                        sl.done = 0;
                    }
                }
                let sl = &self.slices[s];
                let ctr = sl.counter_at_pos(sl.pos(sl.done));
                for ch in 0..2 {
                    let lv = sl.level(ch, ctr);
                    if lv != sl.out[ch] {
                        for g in pins_of(s, ch) {
                            self.edges.push((t, g, lv));
                        }
                    }
                }
                let sl = &mut self.slices[s];
                for ch in 0..2 {
                    let ctr = sl.counter_at_pos(sl.pos(sl.done));
                    sl.out[ch] = sl.level(ch, ctr);
                }
            }
            // Wraps no one waits for are still latched in INTR.
            let sl = &self.slices[s];
            if sl.running() {
                let k = sl.ticks_at(now);
                if k > sl.done && sl.next_at(sl.done, 0) <= k {
                    self.intr |= 1 << s;
                }
            }
        }
    }

    /// The cycle of the next edge or needed wrap.
    pub fn next_event(&self) -> Option<u64> {
        (0..SLICES)
            .filter_map(|s| {
                let sl = &self.slices[s];
                sl.next_tick(sl.done, self.inte >> s & 1 != 0)
                    .map(|k| sl.cycle_of_tick(k))
            })
            .min()
    }

    /// Output changes since the last call, oldest first.
    pub fn take_edges(&mut self) -> Vec<(u64, usize, bool)> {
        std::mem::take(&mut self.edges)
    }

    /// PWM_IRQ_WRAP.
    pub fn irq(&self) -> bool {
        (self.intr & self.inte) | self.intf != 0
    }

    pub fn read(&mut self, off: u32, now: u64) -> Option<u32> {
        if off < 0xA0 {
            let s = (off / 0x14) as usize;
            let sl = &self.slices[s];
            return Some(match off % 0x14 {
                0x00 => sl.csr,
                0x04 => sl.div,
                0x08 => sl.counter_at_pos(sl.pos(sl.ticks_at(now))),
                0x0C => sl.cc_next,
                _ => sl.top_next,
            });
        }
        Some(match off {
            0xA0 => (0..SLICES).fold(0, |m, s| m | (self.slices[s].csr & 1) << s),
            0xA4 => self.intr,
            0xA8 => self.inte,
            0xAC => self.intf,
            0xB0 => (self.intr & self.inte) | self.intf,
            _ => return None,
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        self.update(now);
        if off < 0xA0 {
            let s = (off / 0x14) as usize;
            let sl = &mut self.slices[s];
            sl.rebase(now);
            match off % 0x14 {
                0x00 => sl.csr = v & 0xFF,
                0x04 => sl.div = v & 0xFFF,
                0x08 => {
                    sl.pos0 = u64::from(v & 0xFFFF).min(sl.period() - 1);
                }
                0x0C => {
                    sl.cc_next = v;
                    if !sl.running() {
                        sl.cc = v;
                    }
                }
                _ => {
                    sl.top_next = v & 0xFFFF;
                    if !sl.running() {
                        sl.top = v & 0xFFFF;
                        sl.pos0 %= sl.period();
                    }
                }
            }
            self.refresh_outputs(s, now);
            return true;
        }
        match off {
            0xA0 => {
                for s in 0..SLICES {
                    self.slices[s].rebase(now);
                    self.slices[s].csr = self.slices[s].csr & !1 | (v >> s & 1);
                }
            }
            0xA4 => self.intr &= !v,
            0xA8 => self.inte = v & 0xFF,
            0xAC => self.intf = v & 0xFF,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slice's registers: CSR, DIV, CTR, CC, TOP.
    fn reg(s: u32, r: u32) -> u32 {
        s * 0x14 + r
    }

    /// Run to `until`, returning the level changes on `gpio` (register
    /// writes also report the levels as they stand; repeats are dropped, as
    /// the pad bank drops them).
    fn edges(p: &mut Pwm, gpio: usize, until: u64) -> Vec<(u64, bool)> {
        let mut out: Vec<(u64, bool)> = Vec::new();
        while let Some(t) = p.next_event().filter(|&t| t <= until) {
            p.update(t);
        }
        for (t, g, lv) in p.take_edges() {
            if g == gpio && out.last().map_or(lv, |e| e.1 != lv) {
                out.push((t, lv));
            }
        }
        out
    }

    #[test]
    fn a_free_running_slice_has_the_programmed_period_and_duty() {
        let mut p = Pwm::default();
        // Slice 7 (GP14/GP15): divide by 2, TOP 9 (period 10 ticks = 20
        // cycles), channel B (GP15) high for 3 ticks.
        p.write(reg(7, 0x04), 2 << 4, 0);
        p.write(reg(7, 0x10), 9, 0);
        p.write(reg(7, 0x0C), 3 << 16, 0);
        p.write(reg(7, 0x00), 1, 100);
        let e = edges(&mut p, 15, 100 + 60);
        // The stopped counter sits at 0 < 3, so the output is high from the
        // CC write on; low at count 3 (tick 3, 6 cycles after enabling);
        // high again at the wrap (tick 10).
        assert_eq!(
            e,
            [
                (0, true),
                (106, false),
                (120, true),
                (126, false),
                (140, true),
                (146, false),
                (160, true)
            ]
        );
        assert_eq!(p.read(0xA4, 160).unwrap() & 1 << 7, 1 << 7, "wrapped");
    }

    #[test]
    fn a_fractional_divider_spreads_the_ticks() {
        let mut p = Pwm::default();
        // Divide by 2.5 (INT 2, FRAC 8): ticks at 0, 2, 5, 7, 10 cycles.
        p.write(reg(0, 0x04), 2 << 4 | 8, 0);
        p.write(reg(0, 0x10), 3, 0);
        p.write(reg(0, 0x0C), 2, 0);
        p.write(reg(0, 0x00), 1, 0);
        let e = edges(&mut p, 0, 20);
        assert_eq!(
            e,
            [(0, true), (5, false), (10, true), (15, false), (20, true)]
        );
    }

    #[test]
    fn phase_correct_counts_up_and_down() {
        let mut p = Pwm::default();
        // TOP 4, CC 2, divide by 1: pattern 0 1 2 3 4 3 2 1 (8 ticks).
        p.write(reg(1, 0x04), 1 << 4, 0);
        p.write(reg(1, 0x10), 4, 0);
        p.write(reg(1, 0x0C), 2, 0);
        p.write(reg(1, 0x00), 1 | 2, 0);
        let e = edges(&mut p, 2, 16);
        // High while the count is below 2: counts 0, 1 and back at 1.
        assert_eq!(
            e,
            [(0, true), (2, false), (7, true), (10, false), (15, true)]
        );
    }

    #[test]
    fn compare_writes_wait_for_the_wrap() {
        let mut p = Pwm::default();
        p.write(reg(0, 0x04), 1 << 4, 0);
        p.write(reg(0, 0x10), 9, 0);
        p.write(reg(0, 0x0C), 5, 0);
        p.write(reg(0, 0x00), 1, 0);
        edges(&mut p, 0, 2);
        p.write(reg(0, 0x0C), 8, 2);
        let e = edges(&mut p, 0, 30);
        // This period still falls at 5; the next ones at 8.
        assert_eq!(
            e[1..],
            [
                (5, false),
                (10, true),
                (18, false),
                (20, true),
                (28, false),
                (30, true)
            ]
        );
        // A level of 0 gives a steady low from the next period on: the fall
        // at 38 is the last edge.
        p.write(reg(0, 0x0C), 0, 30);
        let e = edges(&mut p, 0, 60);
        assert_eq!(e.last(), Some(&(38, false)));
    }

    #[test]
    fn the_counter_reads_back_and_a_disabled_slice_holds() {
        let mut p = Pwm::default();
        p.write(reg(3, 0x04), 4 << 4, 0);
        p.write(reg(3, 0x10), 99, 0);
        p.write(reg(3, 0x00), 1, 0);
        assert_eq!(p.read(reg(3, 0x08), 41), Some(10));
        p.write(reg(3, 0x00), 0, 41);
        assert_eq!(p.read(reg(3, 0x08), 1000), Some(10), "stopped");
        assert_eq!(p.next_event(), None);
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! The interrupt matrix and the CPU interrupt controller (`INTERRUPT_CORE0`).
//!
//! Register offsets, field widths and reset values are from
//! `soc/esp32c3/register/soc/interrupt_core0_reg.h`; source numbers from
//! `soc/esp32c3/include/soc/interrupts.h`. How software drives it is from
//! `riscv/include/esp_private/interrupt_intc.h` and the application's own
//! interrupt entry (`vectors.S`), which raises the threshold to the taken
//! line's priority + 1 before re-enabling `mstatus.MIE`.
//!
//! Each of the 62 peripheral sources has a map register naming the CPU
//! interrupt line (1..31) it drives; 0 leaves the source unconnected, since
//! line 0 cannot be used. A line is *pending* while any source mapped to it
//! is asserted (level type) or from a rising edge until software clears it
//! (edge type). The CPU takes the pending, enabled line with the highest
//! priority at or above the threshold; priority 0 never interrupts.
//!
//! "At or above" is what software relies on: FreeRTOS runs with the
//! threshold at `RVHAL_INTR_ENABLE_THRESH` (1) and allocates its interrupts
//! at priority 1, and the interrupt entry masks the taken level by raising
//! the threshold to priority + 1 — neither works with "strictly above".
//!
//! Two choices the documentation leaves open: equal priorities go to the
//! lower line number, and a set bit in `CPU_INT_CLEAR` keeps that line's
//! edge latch clear until software clears the bit again (the register is
//! read/write, and `rv_utils_intr_edge_ack` only ever sets bits).

pub const BASE: u32 = 0x600C_2000;
/// `ETS_MAX_INTR_SOURCE`.
pub const SOURCES: usize = 62;

pub const INTR_STATUS_0: u32 = 0x0F8;
pub const INTR_STATUS_1: u32 = 0x0FC;
pub const CLOCK_GATE: u32 = 0x100;
pub const CPU_INT_ENABLE: u32 = 0x104;
pub const CPU_INT_TYPE: u32 = 0x108;
pub const CPU_INT_CLEAR: u32 = 0x10C;
pub const CPU_INT_EIP_STATUS: u32 = 0x110;
pub const CPU_INT_PRI_0: u32 = 0x114;
pub const CPU_INT_THRESH: u32 = 0x194;
pub const INTERRUPT_DATE: u32 = 0x7FC;

// Sources the models raise.
pub const SRC_GPIO: usize = 16;
pub const SRC_UART0: usize = 21;
pub const SRC_UART1: usize = 22;
pub const SRC_LEDC: usize = 23;
pub const SRC_RMT: usize = 28;
pub const SRC_I2C_EXT0: usize = 29;
pub const SRC_USB_SERIAL_JTAG: usize = 26;
pub const SRC_RTC_CORE: usize = 27;
pub const SRC_TG0_T0: usize = 32;
pub const SRC_TG0_WDT: usize = 33;
pub const SRC_TG1_T0: usize = 34;
pub const SRC_TG1_WDT: usize = 35;
pub const SRC_SPI1: usize = 18;
pub const SRC_SYSTIMER_TARGET0: usize = 37;
pub const SRC_SYSTIMER_TARGET1: usize = 38;
pub const SRC_SYSTIMER_TARGET2: usize = 39;
pub const SRC_APB_ADC: usize = 43;
pub const SRC_FROM_CPU_0: usize = 50;

pub struct Intc {
    map: [u8; SOURCES],
    /// One bit per source: asserted now.
    sources: u64,
    enable: u32,
    edge: u32,
    clear: u32,
    priority: [u8; 32],
    threshold: u8,
    clock_gate: u32,
    date: u32,
    /// Line levels at the last update, for edge detection.
    lines: u32,
    /// Edge-type lines that saw a rising edge and have not been cleared.
    latched: u32,
    /// The line the CPU should take, recomputed on every change.
    best: Option<u32>,
}

impl Default for Intc {
    fn default() -> Self {
        Intc {
            map: [0; SOURCES],
            sources: 0,
            enable: 0,
            edge: 0,
            clear: 0,
            priority: [0; 32],
            threshold: 0,
            clock_gate: 1,
            date: 0x0200_7210,
            lines: 0,
            latched: 0,
            best: None,
        }
    }
}

impl Intc {
    /// Assert or release a peripheral source.
    pub fn set_source(&mut self, source: usize, level: bool) {
        let bit = 1u64 << source;
        let was = self.sources & bit != 0;
        if was != level {
            self.sources ^= bit;
            self.update();
        }
    }

    pub fn source(&self, source: usize) -> bool {
        self.sources >> source & 1 != 0
    }

    /// The CPU interrupt line due, if any.
    pub fn due(&self) -> Option<u32> {
        self.best
    }

    /// `CPU_INT_EIP_STATUS`: lines pending, enabled or not.
    pub fn pending(&self) -> u32 {
        (self.lines & !self.edge) | (self.latched & self.edge)
    }

    fn update(&mut self) {
        let mut lines = 0u32;
        let mut s = self.sources;
        while s != 0 {
            let i = s.trailing_zeros() as usize;
            s &= s - 1;
            lines |= 1 << self.map[i];
        }
        // Line 0 is not a usable interrupt.
        lines &= !1;
        let rising = lines & !self.lines;
        self.latched = (self.latched | (rising & self.edge)) & !self.clear;
        self.lines = lines;
        let candidates = self.pending() & self.enable;
        let mut best: Option<(u8, u32)> = None;
        let mut c = candidates;
        while c != 0 {
            let n = c.trailing_zeros();
            c &= c - 1;
            let p = self.priority[n as usize];
            let beats = match best {
                Some((bp, _)) => p > bp,
                None => true,
            };
            if p > 0 && p >= self.threshold && beats {
                best = Some((p, n));
            }
        }
        self.best = best.map(|(_, n)| n);
    }

    /// A register read, or `None` for an offset this block does not have.
    pub fn read(&self, off: u32) -> Option<u32> {
        Some(match off {
            o if o < 4 * SOURCES as u32 && o % 4 == 0 => self.map[(o / 4) as usize] as u32,
            INTR_STATUS_0 => self.sources as u32,
            INTR_STATUS_1 => (self.sources >> 32) as u32,
            CLOCK_GATE => self.clock_gate,
            CPU_INT_ENABLE => self.enable,
            CPU_INT_TYPE => self.edge,
            CPU_INT_CLEAR => self.clear,
            CPU_INT_EIP_STATUS => self.pending(),
            o if (CPU_INT_PRI_0..CPU_INT_THRESH).contains(&o) && o % 4 == 0 => {
                self.priority[((o - CPU_INT_PRI_0) / 4) as usize] as u32
            }
            CPU_INT_THRESH => self.threshold as u32,
            INTERRUPT_DATE => self.date,
            _ => return None,
        })
    }

    /// A register write; returns `false` for an offset this block does not
    /// have.
    pub fn write(&mut self, off: u32, v: u32) -> bool {
        match off {
            o if o < 4 * SOURCES as u32 && o % 4 == 0 => {
                self.map[(o / 4) as usize] = (v & 0x1F) as u8
            }
            INTR_STATUS_0 | INTR_STATUS_1 | CPU_INT_EIP_STATUS => {}
            CLOCK_GATE => self.clock_gate = v & 1,
            CPU_INT_ENABLE => self.enable = v,
            CPU_INT_TYPE => self.edge = v,
            CPU_INT_CLEAR => self.clear = v,
            o if (CPU_INT_PRI_0..CPU_INT_THRESH).contains(&o) && o % 4 == 0 => {
                self.priority[((o - CPU_INT_PRI_0) / 4) as usize] = (v & 0xF) as u8
            }
            CPU_INT_THRESH => self.threshold = (v & 0xF) as u8,
            INTERRUPT_DATE => self.date = v & 0x0FFF_FFFF,
            _ => return false,
        }
        self.update();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Route `source` to `line` with `priority`, enabled.
    fn route(intc: &mut Intc, source: usize, line: u32, priority: u32) {
        intc.write(4 * source as u32, line);
        intc.write(CPU_INT_PRI_0 + 4 * line, priority);
        let en = intc.read(CPU_INT_ENABLE).unwrap();
        intc.write(CPU_INT_ENABLE, en | 1 << line);
    }

    #[test]
    fn reset_values() {
        let intc = Intc::default();
        assert_eq!(intc.read(CLOCK_GATE), Some(1));
        assert_eq!(intc.read(INTERRUPT_DATE), Some(0x0200_7210));
        assert_eq!(intc.read(CPU_INT_ENABLE), Some(0));
        assert_eq!(intc.read(0x7F8), None);
        assert_eq!(intc.due(), None);
    }

    #[test]
    fn a_routed_level_source_is_due_while_asserted_and_at_or_above_threshold() {
        let mut intc = Intc::default();
        // FreeRTOS's running threshold, and a level-1 interrupt.
        intc.write(CPU_INT_THRESH, 1);
        route(&mut intc, SRC_SYSTIMER_TARGET0, 7, 1);
        intc.set_source(SRC_SYSTIMER_TARGET0, true);
        assert_eq!(intc.read(INTR_STATUS_1), Some(1 << (37 - 32)));
        assert_eq!(intc.read(CPU_INT_EIP_STATUS), Some(1 << 7));
        assert_eq!(intc.due(), Some(7), "priority 1 at threshold 1");
        // The handler raises the threshold to priority + 1.
        intc.write(CPU_INT_THRESH, 2);
        assert_eq!(intc.due(), None);
        intc.write(CPU_INT_THRESH, 1);
        intc.set_source(SRC_SYSTIMER_TARGET0, false);
        assert_eq!(intc.due(), None);
        assert_eq!(intc.read(CPU_INT_EIP_STATUS), Some(0));
    }

    #[test]
    fn priority_zero_never_interrupts() {
        let mut intc = Intc::default();
        route(&mut intc, SRC_UART0, 5, 0);
        intc.set_source(SRC_UART0, true);
        assert_eq!(intc.read(CPU_INT_THRESH), Some(0));
        assert_eq!(intc.due(), None);
    }

    #[test]
    fn a_disabled_or_unmapped_source_is_never_due() {
        let mut intc = Intc::default();
        route(&mut intc, SRC_UART0, 5, 3);
        intc.write(CPU_INT_ENABLE, 0);
        intc.set_source(SRC_UART0, true);
        assert_eq!(
            intc.read(CPU_INT_EIP_STATUS),
            Some(1 << 5),
            "pending all the same"
        );
        assert_eq!(intc.due(), None);
        let mut intc = Intc::default();
        route(&mut intc, SRC_UART0, 0, 3);
        intc.write(CPU_INT_ENABLE, u32::MAX);
        intc.set_source(SRC_UART0, true);
        assert_eq!(intc.read(CPU_INT_EIP_STATUS), Some(0), "line 0 is no line");
        assert_eq!(intc.due(), None);
    }

    #[test]
    fn the_highest_priority_wins_and_ties_go_to_the_lower_line() {
        let mut intc = Intc::default();
        route(&mut intc, SRC_UART0, 9, 2);
        route(&mut intc, SRC_GPIO, 4, 2);
        route(&mut intc, SRC_FROM_CPU_0, 12, 5);
        intc.set_source(SRC_UART0, true);
        intc.set_source(SRC_GPIO, true);
        assert_eq!(intc.due(), Some(4));
        intc.set_source(SRC_FROM_CPU_0, true);
        assert_eq!(intc.due(), Some(12));
    }

    #[test]
    fn sources_sharing_a_line_hold_it_until_both_release() {
        let mut intc = Intc::default();
        route(&mut intc, SRC_UART0, 3, 1);
        route(&mut intc, SRC_UART1, 3, 1);
        intc.set_source(SRC_UART0, true);
        intc.set_source(SRC_UART1, true);
        intc.set_source(SRC_UART0, false);
        assert_eq!(intc.due(), Some(3));
        intc.set_source(SRC_UART1, false);
        assert_eq!(intc.due(), None);
    }

    #[test]
    fn an_edge_line_stays_pending_after_the_source_drops_until_cleared() {
        let mut intc = Intc::default();
        route(&mut intc, SRC_GPIO, 6, 1);
        intc.write(CPU_INT_TYPE, 1 << 6);
        intc.set_source(SRC_GPIO, true);
        intc.set_source(SRC_GPIO, false);
        assert_eq!(intc.due(), Some(6));
        intc.write(CPU_INT_CLEAR, 1 << 6);
        assert_eq!(intc.due(), None);
        // While the clear bit is held, new edges do not latch.
        intc.set_source(SRC_GPIO, true);
        assert_eq!(intc.due(), None);
        intc.set_source(SRC_GPIO, false);
        intc.write(CPU_INT_CLEAR, 0);
        intc.set_source(SRC_GPIO, true);
        assert_eq!(intc.due(), Some(6));
    }

    #[test]
    fn fields_keep_their_width() {
        let mut intc = Intc::default();
        intc.write(4 * SRC_UART0 as u32, 0xFFFF_FFFF);
        assert_eq!(intc.read(4 * SRC_UART0 as u32), Some(0x1F));
        intc.write(CPU_INT_PRI_0 + 4 * 31, 0xFF);
        assert_eq!(intc.read(CPU_INT_PRI_0 + 4 * 31), Some(0xF));
        intc.write(CPU_INT_THRESH, 0x13);
        assert_eq!(intc.read(CPU_INT_THRESH), Some(3));
        intc.write(INTR_STATUS_0, 5);
        assert_eq!(intc.read(INTR_STATUS_0), Some(0), "status is read-only");
    }
}

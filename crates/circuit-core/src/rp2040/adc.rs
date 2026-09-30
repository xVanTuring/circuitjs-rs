// SPDX-License-Identifier: GPL-2.0-or-later
//! The RP2040's 12-bit ADC (datasheet §4.9; pico-sdk `hardware/regs/adc.h`):
//! five inputs — GP26..GP29 and the on-chip temperature sensor — one
//! conversion every 96 `clk_adc` cycles, a four-entry FIFO.
//!
//! Model choices:
//!
//! * The converter is ideal: `round(V / 3.3 V × 4096)`, clamped to 0..4095,
//!   against the Pico's 3.3 V ADC_VREF. No noise, offset or the RP2040-E11
//!   differential non-linearity.
//! * The temperature sensor reads a fixed 27 °C: 0.706 V (datasheet §4.9.5),
//!   876 counts.
//! * A conversion takes 96 `clk_adc` periods (2 µs at 48 MHz); `START_MANY`
//!   converts back to back at the `DIV` rate, round-robin as `RROBIN` asks.
//! * The FIFO's DMA request is not modelled.

use std::collections::VecDeque;

pub const BASE: u32 = 0x4004_C000;
pub const VREF: f64 = 3.3;
/// The temperature sensor's output at 27 °C.
pub const TEMP_SENSOR_VOLTS: f64 = 0.706;
const FIFO_DEPTH: usize = 4;

/// Counts for `volts` on a 3.3 V reference.
pub fn counts(volts: f64) -> u16 {
    let raw = (volts / VREF * 4096.0).round();
    raw.clamp(0.0, 4095.0) as u16
}

#[derive(Clone, Debug, Default)]
pub struct Adc {
    cs: u32,
    result: u16,
    fcs: u32,
    fifo: VecDeque<u16>,
    div: u32,
    inte: u32,
    intf: u32,
    /// The cycle the conversion in progress finishes, if one is.
    busy_until: Option<u64>,
    /// Cycles per conversion (96 `clk_adc` periods) and between free-running
    /// conversions (`DIV`), in `clk_sys` cycles.
    sys_per_adc: (u64, u64),
    /// Counts on each input: GP26..GP29, then the temperature sensor.
    inputs: [u16; 5],
}

impl Adc {
    pub fn new() -> Self {
        let mut a = Adc {
            sys_per_adc: (125, 48),
            ..Default::default()
        };
        a.inputs[4] = counts(TEMP_SENSOR_VOLTS);
        a
    }

    /// `clk_sys` and `clk_adc`, for conversion timing.
    pub fn set_clocks(&mut self, sys_hz: u64, adc_hz: u64) {
        self.sys_per_adc = (sys_hz.max(1), adc_hz.max(1));
    }

    fn cycles(&self, adc_cycles: u64) -> u64 {
        (adc_cycles * self.sys_per_adc.0).div_ceil(self.sys_per_adc.1)
    }

    /// Keep what the circuit presents and the clocks across a reset of the
    /// block.
    pub fn take_inputs_from(&mut self, old: &Adc) {
        self.inputs = old.inputs;
        self.sys_per_adc = old.sys_per_adc;
    }

    /// Present the voltages on GP26..GP29.
    pub fn set_volts(&mut self, volts: [f64; 4]) {
        for (k, v) in volts.iter().enumerate() {
            self.inputs[k] = counts(*v);
        }
    }

    fn ainsel(&self) -> usize {
        (self.cs >> 12 & 7) as usize
    }

    fn start(&mut self, now: u64) {
        self.cs &= !(1 << 8);
        self.busy_until = Some(now + self.cycles(96));
    }

    /// Finish conversions due by `now`.
    pub fn update(&mut self, now: u64) {
        while let Some(t) = self.busy_until.filter(|&t| t <= now) {
            let ch = self.ainsel();
            let v = if ch == 4 && self.cs & 2 == 0 {
                // The sensor reads zero until TS_EN powers it.
                0
            } else {
                self.inputs.get(ch).copied().unwrap_or(0)
            };
            self.result = v;
            self.cs |= 1 << 8;
            if self.fcs & 1 != 0 {
                let entry = if self.fcs & 2 != 0 { v >> 4 } else { v };
                if self.fifo.len() < FIFO_DEPTH {
                    self.fifo.push_back(entry);
                } else {
                    self.fcs |= 1 << 11; // OVER
                }
            }
            // Round robin: next enabled input after this one.
            let rr = self.cs >> 16 & 0x1F;
            if rr != 0 {
                let next = (1..=5)
                    .map(|k| (ch + k) % 5)
                    .find(|&n| rr >> n & 1 != 0)
                    .unwrap_or(ch);
                self.cs = self.cs & !(7 << 12) | (next as u32) << 12;
            }
            self.busy_until = if self.cs & 1 << 3 != 0 {
                // START_MANY: DIV sets the pace (INT + FRAC/256 + 1 cycles
                // of clk_adc), but never faster than a conversion.
                let div = u64::from(self.div >> 8 & 0xFFFF) + 1;
                Some(t + self.cycles(div.max(96)))
            } else {
                None
            };
        }
    }

    pub fn next_event(&self) -> Option<u64> {
        self.busy_until
    }

    fn fifo_level_irq(&self) -> bool {
        self.fifo.len() as u32 >= (self.fcs >> 24 & 0xF).max(1)
    }

    pub fn irq(&self) -> bool {
        (self.fifo_level_irq() as u32 & self.inte) | self.intf != 0
    }

    pub fn read(&mut self, off: u32) -> Option<u32> {
        Some(match off {
            // READY: enabled and not converting (adc_init waits for it
            // before any conversion has been started).
            0x00 => {
                let ready = self.cs & 1 != 0 && self.busy_until.is_none();
                self.cs & !(1 << 8) | (ready as u32) << 8
            }
            0x04 => u32::from(self.result),
            0x08 => {
                self.fcs & 0x0F00_0C0F
                    | (self.fifo.is_empty() as u32) << 8
                    | ((self.fifo.len() >= FIFO_DEPTH) as u32) << 9
                    | (self.fifo.len() as u32) << 16
            }
            0x0C => match self.fifo.pop_front() {
                Some(v) => u32::from(v),
                None => {
                    self.fcs |= 1 << 10; // UNDER
                    0
                }
            },
            0x10 => self.div,
            0x14 => self.fifo_level_irq() as u32,
            0x18 => self.inte,
            0x1C => self.intf,
            0x20 => (self.fifo_level_irq() as u32 & self.inte) | self.intf,
            _ => return None,
        })
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) -> bool {
        match off {
            0x00 => {
                let was_many = self.cs & 1 << 3 != 0;
                // READY and the error bits are read-only; START_ONCE is a
                // strobe; ERR_STICKY is write-one-to-clear.
                self.cs = (self.cs & (1 << 8 | 1 << 9)) | (v & 0x001F_700B);
                if v & 1 == 0 {
                    self.busy_until = None;
                    return true;
                }
                if v & 1 << 2 != 0 || (v & 1 << 3 != 0 && !was_many) {
                    self.start(now);
                }
            }
            0x08 => {
                // UNDER and OVER are write-one-to-clear.
                let sticky = self.fcs & !(v & 0xC00) & 0xC00;
                self.fcs = v & 0x0F00_000F | sticky;
            }
            0x10 => self.div = v & 0x00FF_FFFF,
            0x18 => self.inte = v & 1,
            0x1C => self.intf = v & 1,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_ideal_against_3v3() {
        assert_eq!(counts(0.0), 0);
        assert_eq!(counts(1.65), 2048);
        assert_eq!(counts(3.3), 4095, "clamped");
        assert_eq!(counts(-1.0), 0);
        assert_eq!(counts(TEMP_SENSOR_VOLTS), 876);
    }

    #[test]
    fn a_single_conversion_takes_96_adc_clocks() {
        let mut a = Adc::new();
        a.set_clocks(200_000_000, 48_000_000);
        a.set_volts([1.0, 0.0, 0.0, 0.0]);
        // adc_init: CS.EN; adc_select_input(0); adc_read: START_ONCE.
        a.write(0x00, 1, 0);
        a.write(0x00, 1 | 1 << 2, 100);
        assert_eq!(a.read(0x00).unwrap() & 1 << 8, 0, "not ready yet");
        // 96 cycles at 48 MHz is 2 µs: 400 cycles at 200 MHz.
        assert_eq!(a.next_event(), Some(500));
        a.update(500);
        assert_ne!(a.read(0x00).unwrap() & 1 << 8, 0);
        assert_eq!(a.read(0x04), Some(1241), "round(1.0 / 3.3 × 4096)");
    }

    #[test]
    fn the_temperature_sensor_needs_ts_en() {
        let mut a = Adc::new();
        a.write(0x00, 1 | 4 << 12 | 1 << 2, 0);
        a.update(1_000);
        assert_eq!(a.read(0x04), Some(0));
        a.write(0x00, 1 | 2 | 4 << 12 | 1 << 2, 1_000);
        a.update(2_000);
        assert_eq!(a.read(0x04), Some(876));
    }

    #[test]
    fn free_running_fills_the_fifo_round_robin() {
        let mut a = Adc::new();
        a.set_volts([0.0, 3.3, 0.0, 0.0]);
        a.write(0x08, 1, 0); // FIFO on
                             // RROBIN inputs 0 and 1, START_MANY.
        a.write(0x00, 1 | 0b11 << 16 | 1 << 3, 0);
        while let Some(t) = a.next_event().filter(|&t| t < 10_000) {
            a.update(t);
        }
        assert_eq!(a.read(0x08).unwrap() >> 16 & 0xF, 4, "FIFO full");
        let got: Vec<u32> = (0..4).map(|_| a.read(0x0C).unwrap()).collect();
        assert_eq!(got, [0, 4095, 0, 4095]);
        assert_ne!(
            a.read(0x08).unwrap() & 1 << 11,
            0,
            "later results overflowed"
        );
    }
}

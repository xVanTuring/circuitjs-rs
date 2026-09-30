// SPDX-License-Identifier: GPL-2.0-or-later
//! The successive-approximation ADC, as software drives it one sample at a
//! time (`APB_SARADC`).
//!
//! Register layout and reset values are from
//! `soc/esp32c3/register/soc/apb_saradc_reg.h`; the one-shot sequence from
//! `hal/esp32c3/include/hal/adc_ll.h`: select the unit, channel and
//! attenuation in `ONETIME_SAMPLE` (`channel` is `unit << 3 | channel`), set
//! `ONETIME_START`, wait for `ADC1_DONE`/`ADC2_DONE` in `INT_RAW`, read the
//! low 12 bits of `1_DATA_STATUS`/`2_DATA_STATUS`, clear the event through
//! `INT_CLR`. Channels come from `soc/adc_channel.h`: ADC1 channels 0–4 are
//! GPIO0–GPIO4, ADC2 channel 0 is GPIO5.
//!
//! Model choices:
//! * The conversion finishes the moment it starts.
//! * A reading is a straight line from zero to a full scale per attenuation —
//!   750, 1050, 1300 and 2500 mV for 0, 2.5, 6 and 12 dB, the measurable
//!   ranges ESP-IDF documents for this chip — bent by the non-linearity
//!   ESP-IDF's curve-fitting calibration corrects for, as 12 bits, rounded
//!   and clamped. `analogReadMilliVolts` therefore returns the pad voltage to
//!   within ESP-IDF's rounding, and `analogRead` bends as ESP-IDF expects of
//!   this chip. No noise, no offset.
//! * While the analog calibration switch that grounds a unit's input is on
//!   (`ADC_SAR1_ENCAL_GND`/`ADC_SAR2_ENCAL_GND`, `regi2c_saradc.h`), that
//!   unit reads 0, which is what the start-up self-calibration expects.
//! * The continuous (DMA) mode, the monitors, the filters and the
//!   temperature sensor are stored and do nothing.

pub const BASE: u32 = 0x6004_0000;

pub const ONETIME_SAMPLE: u32 = 0x020;
pub const DATA1: u32 = 0x02C;
pub const DATA2: u32 = 0x030;
pub const INT_ENA: u32 = 0x040;
pub const INT_RAW: u32 = 0x044;
pub const INT_ST: u32 = 0x048;
pub const INT_CLR: u32 = 0x04C;
pub const DATE: u32 = 0x3FC;

pub const ADC1_ONETIME_SAMPLE: u32 = 1 << 31;
pub const ADC2_ONETIME_SAMPLE: u32 = 1 << 30;
pub const ONETIME_START: u32 = 1 << 29;
pub const INT_ADC1_DONE: u32 = 1 << 31;
pub const INT_ADC2_DONE: u32 = 1 << 30;

/// Full scale in millivolts for attenuation 0..3.
pub const FULL_SCALE_MV: [i64; 4] = [750, 1050, 1300, 2500];

const RESETS: &[(u32, u32)] = &[
    (0x000, 0x40038240), // CTRL
    (0x004, 0x0000a1fe), // CTRL2
    (0x008, 0x00000000), // FILTER_CTRL1
    (0x00c, 0x00ff0808), // FSM_WAIT
    (0x010, 0x00000000), // SAR1_STATUS
    (0x014, 0x00000000), // SAR2_STATUS
    (0x018, 0x00000000), // SAR_PATT_TAB1
    (0x01c, 0x00000000), // SAR_PATT_TAB2
    (0x020, 0x1a000000), // ONETIME_SAMPLE
    (0x024, 0x00000900), // APB_ADC_ARB_CTRL
    (0x028, 0x03740000), // FILTER_CTRL0
    (0x02c, 0x00000000), // 1_DATA_STATUS
    (0x030, 0x00000000), // 2_DATA_STATUS
    (0x034, 0x0003ffed), // THRES0_CTRL
    (0x038, 0x0003ffed), // THRES1_CTRL
    (0x03c, 0x00000000), // THRES_CTRL
    (0x040, 0x00000000), // INT_ENA
    (0x044, 0x00000000), // INT_RAW
    (0x048, 0x00000000), // INT_ST
    (0x04c, 0x00000000), // INT_CLR
    (0x050, 0x000000ff), // DMA_CONF
    (0x054, 0x00000004), // APB_ADC_CLKM_CONF
    (0x058, 0x00018000), // APB_TSENS_CTRL
    (0x05c, 0x00004002), // APB_TSENS_CTRL2
    (0x060, 0x00008000), // CALI
    (0x3fc, 0x02007171), // APB_CTRL_DATE
];

const SLOTS: usize = (DATE / 4) as usize + 1;

pub struct SarAdc {
    regs: Vec<u32>,
    present: Vec<bool>,
}

impl Default for SarAdc {
    fn default() -> Self {
        let mut s = SarAdc {
            regs: vec![0; SLOTS],
            present: vec![false; SLOTS],
        };
        for &(off, v) in RESETS {
            s.regs[(off / 4) as usize] = v;
            s.present[(off / 4) as usize] = true;
        }
        s
    }
}

/// How this chip's readings bend away from the straight line, per
/// attenuation: polynomial coefficients, constant term first, of the error in
/// millivolts at a straight-line reading of `u` millivolts. They are
/// ESP-IDF's characterisation of the ESP32-C3, which it subtracts when it
/// turns a reading into millivolts (`adc1_error_coef_atten`, fractions with a
/// separate sign in `adc1_error_sign`, `curve_fitting_coefficients.c`; read
/// out of a firmware built with Arduino-ESP32 3.3.11). Both units use them.
const BEND: [&[f64]; 4] = [
    &[-0.225966470500043, -7.265418501948e-4, 1.09410402681e-5],
    &[0.4229623392600516, -7.31527490903e-5, 8.8166562521e-6],
    &[-1.017859239236435, -9.7159265299153e-3, 1.49794028038e-5],
    &[
        -1.4912262772850453,
        -2.28549975564099e-2,
        3.56391935717e-5,
        -1.79964582e-8,
        4.2046e-12,
    ],
];

/// The bend at a straight-line reading of `u` millivolts, within the range.
fn bend(atten: usize, u: f64) -> f64 {
    let u = u.clamp(0.0, FULL_SCALE_MV[atten] as f64);
    BEND[atten].iter().rev().fold(0.0, |acc, c| acc * u + c)
}

/// The 12-bit reading for `microvolts` at attenuation `atten`.
///
/// It is the straight line from zero to full scale, read at the voltage `u`
/// whose bend takes it back to the input (`u - bend(u) = V`), so ESP-IDF's
/// correction returns the pad voltage. The bend's slope stays under 0.1 in
/// range, so each round of `u = V + bend(u)` gains a decimal digit.
pub fn raw_reading(microvolts: i32, atten: u32) -> u32 {
    let atten = (atten & 3) as usize;
    let fs = FULL_SCALE_MV[atten] as f64;
    let v = f64::from(microvolts) / 1000.0;
    let mut u = v;
    for _ in 0..4 {
        u = v + bend(atten, u);
    }
    (u / fs * 4095.0).round().clamp(0.0, 4095.0) as u32
}

impl SarAdc {
    fn reg(&self, off: u32) -> u32 {
        self.regs[(off / 4) as usize]
    }

    fn set(&mut self, off: u32, v: u32) {
        self.regs[(off / 4) as usize] = v;
    }

    pub fn irq(&self) -> bool {
        self.reg(INT_RAW) & self.reg(INT_ENA) != 0
    }

    pub fn read(&self, off: u32) -> Option<u32> {
        if off % 4 != 0 || off > DATE || !self.present[(off / 4) as usize] {
            return None;
        }
        Some(match off {
            INT_ST => self.reg(INT_RAW) & self.reg(INT_ENA),
            INT_CLR => 0,
            _ => self.reg(off),
        })
    }

    /// A register write. `pads` are the microvolts on GPIO0..GPIO5, and
    /// `grounded` says whether each unit's calibration switch grounds its
    /// input.
    pub fn write(&mut self, off: u32, v: u32, pads: &[i32; 6], grounded: [bool; 2]) -> bool {
        if off % 4 != 0 || off > DATE || !self.present[(off / 4) as usize] {
            return false;
        }
        match off {
            ONETIME_SAMPLE => {
                let starting = self.reg(off) & ONETIME_START == 0 && v & ONETIME_START != 0;
                self.set(off, v);
                if starting {
                    self.convert(v, pads, grounded);
                }
            }
            DATA1 | DATA2 | INT_RAW | INT_ST => {}
            INT_CLR => {
                let raw = self.reg(INT_RAW) & !v;
                self.set(INT_RAW, raw);
            }
            _ => self.set(off, v),
        }
        true
    }

    /// The enable bits pick the unit. The channel field only names a pad
    /// when its unit bit agrees: the HAL parks it on `0xF` (ADC1) or `0x9`
    /// (ADC2) to disconnect every pad, and a sample then reads 0.
    fn convert(&mut self, cfg: u32, pads: &[i32; 6], grounded: [bool; 2]) {
        let field = (cfg >> 25) & 0xF;
        let atten = (cfg >> 23) & 3;
        let unit2 = if cfg & ADC1_ONETIME_SAMPLE != 0 {
            false
        } else if cfg & ADC2_ONETIME_SAMPLE != 0 {
            true
        } else {
            return;
        };
        let (pad, done, data) = match (unit2, field) {
            (false, 0..=4) => (Some(field as usize), INT_ADC1_DONE, DATA1),
            (false, _) => (None, INT_ADC1_DONE, DATA1),
            (true, 8) => (Some(5), INT_ADC2_DONE, DATA2),
            (true, _) => (None, INT_ADC2_DONE, DATA2),
        };
        let microvolts = match pad {
            _ if grounded[unit2 as usize] => 0,
            Some(p) => pads[p],
            None => 0,
        };
        self.set(data, raw_reading(microvolts, atten));
        let raw = self.reg(INT_RAW) | done;
        self.set(INT_RAW, raw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(adc: &mut SarAdc, cfg: u32, pads: &[i32; 6], grounded: [bool; 2]) {
        adc.write(ONETIME_SAMPLE, cfg & !ONETIME_START, pads, grounded);
        adc.write(ONETIME_SAMPLE, cfg | ONETIME_START, pads, grounded);
    }

    #[test]
    fn readings_follow_the_line_bent_the_way_esp_idf_corrects() {
        // 12 dB, 2.5 V full scale. For 1.8 V the line is read at 1812.38 mV,
        // where the bend is 12.38 mV (1812.38 - 12.38 = 1800), and
        // 1812.38 / 2500 * 4095 = 2968.7.
        assert_eq!(raw_reading(1_800_000, 3), 2969);
        // Low in the range the bend is negative: -6.00 mV at 494.00 mV,
        // 809.2.
        assert_eq!(raw_reading(500_000, 3), 809);
        // 0 dB, 750 mV full scale: +1.05 mV at 376.05 mV, 2053.2.
        assert_eq!(raw_reading(375_000, 0), 2053);
        // The bend at full scale is 47.16 mV, so from 2452.84 mV on the
        // reading is at the top.
        assert_eq!(raw_reading(2_452_000, 3), 4094);
        assert_eq!(raw_reading(2_460_000, 3), 4095);
        assert_eq!(raw_reading(3_300_000, 3), 4095, "clamped");
        // At 0 V the bend is -1.49 mV: the line would read below zero.
        assert_eq!(raw_reading(0, 3), 0);
        assert_eq!(raw_reading(-200_000, 3), 0, "clamped");
    }

    #[test]
    fn a_one_shot_on_adc1_channel_2_reads_gpio2_and_raises_done() {
        let mut adc = SarAdc::default();
        let pads = [0, 0, 1_000_000, 0, 0, 2_000_000];
        // ADC1, channel 2, 12 dB.
        let cfg = ADC1_ONETIME_SAMPLE | 2 << 25 | 3 << 23;
        start(&mut adc, cfg, &pads, [false; 2]);
        assert_ne!(adc.read(INT_RAW).unwrap() & INT_ADC1_DONE, 0);
        // 1 V is read at 997.47 mV on the line (bend -2.53 mV):
        // 997.47 / 2500 * 4095 = 1633.9.
        assert_eq!(adc.read(DATA1).unwrap() & 0xFFF, 1634);
        adc.write(INT_CLR, INT_ADC1_DONE, &pads, [false; 2]);
        assert_eq!(adc.read(INT_RAW), Some(0));
        // ADC2 channel 0 is GPIO5.
        let cfg = ADC2_ONETIME_SAMPLE | 8 << 25 | 3 << 23;
        start(&mut adc, cfg, &pads, [false; 2]);
        // 2 V: 2019.41 mV on the line (bend +19.41 mV), 3307.8.
        assert_eq!(adc.read(DATA2).unwrap() & 0xFFF, 3308);
        assert_ne!(adc.read(INT_RAW).unwrap() & INT_ADC2_DONE, 0);
    }

    #[test]
    fn a_disconnected_channel_still_completes_and_reads_zero() {
        let mut adc = SarAdc::default();
        let pads = [2_000_000; 6];
        // What calibration does: ADC1 enabled, channel field 0xF.
        let cfg = ADC1_ONETIME_SAMPLE | 0xF << 25 | 3 << 23;
        start(&mut adc, cfg, &pads, [false; 2]);
        assert_ne!(adc.read(INT_RAW).unwrap() & INT_ADC1_DONE, 0);
        assert_eq!(adc.read(DATA1), Some(0));
    }

    #[test]
    fn the_calibration_ground_switch_reads_zero() {
        let mut adc = SarAdc::default();
        let pads = [2_000_000; 6];
        let cfg = ADC1_ONETIME_SAMPLE | 3 << 23;
        start(&mut adc, cfg, &pads, [true, false]);
        assert_eq!(adc.read(DATA1), Some(0));
    }

    #[test]
    fn nothing_happens_unless_the_unit_is_enabled_and_start_rises() {
        let mut adc = SarAdc::default();
        let pads = [1_000_000; 6];
        start(&mut adc, 3 << 23, &pads, [false; 2]);
        assert_eq!(adc.read(INT_RAW), Some(0));
        let cfg = ADC1_ONETIME_SAMPLE | 3 << 23 | ONETIME_START;
        adc.write(ONETIME_SAMPLE, cfg, &pads, [false; 2]);
        adc.write(INT_CLR, INT_ADC1_DONE, &pads, [false; 2]);
        adc.write(ONETIME_SAMPLE, cfg, &pads, [false; 2]);
        assert_eq!(
            adc.read(INT_RAW),
            Some(0),
            "START held high starts nothing new"
        );
    }
}

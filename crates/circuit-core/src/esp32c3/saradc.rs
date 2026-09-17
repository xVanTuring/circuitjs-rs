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
//! * A reading is the pad voltage against a full scale per attenuation —
//!   750, 1050, 1300 and 2500 mV for 0, 2.5, 6 and 12 dB, the measurable
//!   ranges ESP-IDF documents for this chip — as 12 bits, rounded and
//!   clamped. No noise, no offset, no non-linearity.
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

/// The 12-bit reading for `microvolts` at attenuation `atten`, rounded half
/// up.
pub fn raw_reading(microvolts: i32, atten: u32) -> u32 {
    let fs = FULL_SCALE_MV[(atten & 3) as usize] * 1000;
    let uv = (microvolts as i64).clamp(0, fs);
    ((uv * 4095 * 2 + fs) / (2 * fs)) as u32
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
    fn readings_scale_with_attenuation() {
        assert_eq!(raw_reading(0, 3), 0);
        assert_eq!(raw_reading(2_500_000, 3), 4095);
        assert_eq!(raw_reading(1_250_000, 3), 2048, "2047.5 rounds up");
        assert_eq!(raw_reading(375_000, 0), 2048);
        assert_eq!(raw_reading(3_300_000, 3), 4095, "clamped");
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
        // 1000 / 2500 * 4095 = 1638.
        assert_eq!(adc.read(DATA1).unwrap() & 0xFFF, 1638);
        adc.write(INT_CLR, INT_ADC1_DONE, &pads, [false; 2]);
        assert_eq!(adc.read(INT_RAW), Some(0));
        // ADC2 channel 0 is GPIO5.
        let cfg = ADC2_ONETIME_SAMPLE | 8 << 25 | 3 << 23;
        start(&mut adc, cfg, &pads, [false; 2]);
        assert_eq!(adc.read(DATA2).unwrap() & 0xFFF, 3276);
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

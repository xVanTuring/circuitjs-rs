// SPDX-License-Identifier: GPL-2.0-or-later
//! The analog-to-digital converter.
//!
//! A conversion is a timed sequence, not an instant: writing `ADSC` starts
//! one, it takes thirteen ADC clocks (each `ADPS` prescaler steps of the CPU
//! clock, the datasheet's first-conversion figure), and `ADIF` then says the
//! result is latched in `ADCL`/`ADCH`. The host presents the voltages it wants
//! converted with `Avr::set_adc_inputs` once per timestep, exactly as it
//! presents pin levels with `Avr::sync_pins`.

use super::*;

/// ADC registers, data addresses (ATmega328P).
pub const ADCL: usize = 0x78;
pub const ADCH: usize = 0x79;
pub const ADCSRA: usize = 0x7A;
pub const ADMUX: usize = 0x7C;

/// `ADCSRA` bits.
pub(super) const ADEN: u8 = 1 << 7;
pub(super) const ADSC: u8 = 1 << 6;
pub(super) const ADATE: u8 = 1 << 5;
pub(super) const ADIF: u8 = 1 << 4;
pub(super) const ADIE: u8 = 1 << 3;
pub(super) const ADPS_MASK: u8 = 0x07;

/// `ADMUX` bits.
const REFS_MASK: u8 = 0xC0;
const ADLAR: u8 = 1 << 5;
const MUX_MASK: u8 = 0x0F;

/// One conversion takes thirteen ADC clocks; `ADPS` divides the CPU clock
/// down to the ADC clock. (The first conversion after ADEN takes 25, which
/// no sketch measures; the model always uses 13.)
const ADC_CLOCKS: u64 = 13;

/// Below this a reference is treated as unpowered: dividing by it would be
/// meaningless and a real converter would produce garbage.
const MIN_VREF: f64 = 0.05;

/// Default AVcc/AREF when no host has spoken: the board's logic level.
pub(super) const DEFAULT_AVCC: f64 = 5.0;

/// The internal reference and bandgap channel, 1.1 V on the 328P.
const BANDGAP_V: f64 = 1.1;

/// The on-chip temperature sensor: the datasheet's nominal 1 mV/°C slope
/// against the 25 °C offset. The core has no thermal state to read, so it
/// always sits at room temperature, and the offsets are chip-specific anyway
/// — a firmware built by `analogRead`ing it should treat this as a sign of
/// life, not a thermometer.
const TEMP_SENSOR_V: f64 = 0.314;

/// The conversion in flight and the state the hardware latched at its start.
#[derive(Clone, Copy, Default)]
pub(super) struct AdcState {
    /// CPU cycle the running conversion began, if one is in flight.
    pub(super) conv_start: Option<u64>,
    /// Voltage held by the sample-and-hold.
    sample: f64,
    /// Reference selected at the start.
    vref: f64,
    /// Whether the result is left adjusted (`ADLAR`).
    adlar: bool,
}

impl Avr {
    /// Record the voltages the outside world presents to the ADC: AVcc, the
    /// AREF pin, and channels 0..7 (A0..A5 on the Uno; 6 and 7 are not
    /// bonded). The element calls this once per timestep alongside
    /// [`Avr::sync_pins`].
    pub fn set_adc_inputs(&mut self, vcc: f64, aref: f64, pins: [f64; 8]) {
        self.adc_vcc = vcc;
        self.adc_aref = aref;
        self.adc_pins = pins;
    }

    /// The reference voltage `ADMUX` selects: the AREF pin, AVcc, or the
    /// internal 1.1 V bandgap.
    fn adc_reference(&self, admux: u8) -> f64 {
        match admux & REFS_MASK {
            0x00 => self.adc_aref,
            0x40 => self.adc_vcc,
            _ => BANDGAP_V, // 0b11 is the bandgap; 0b10 is reserved on this part
        }
    }

    /// The voltage on the channel `ADMUX` selects. The reserved channels read
    /// as ground.
    fn adc_channel_volts(&self, admux: u8) -> f64 {
        match admux & MUX_MASK {
            0..=7 => self.adc_pins[(admux & MUX_MASK) as usize],
            0x08 => TEMP_SENSOR_V, // the on-chip sensor, at its nominal reading
            0x0E => BANDGAP_V,     // the 1.1 V bandgap can measure itself
            _ => 0.0,              // GND, and the channels this model does not sample
        }
    }

    /// Latch everything a conversion needs when it starts: the cycle it
    /// began, the voltage the sample-and-hold takes, and the reference and
    /// result format the firmware had selected — the hardware fixes all of
    /// those at the start, not at the end.
    pub(super) fn latched_conversion(&self) -> AdcState {
        let admux = self.read_data(ADMUX);
        AdcState {
            conv_start: Some(self.cycles),
            sample: self.adc_channel_volts(admux),
            vref: self.adc_reference(admux),
            adlar: admux & ADLAR != 0,
        }
    }

    /// The ADC requests service when its conversion-complete flag is set and
    /// the firmware enabled the interrupt.
    pub(super) fn adc_irq(&self, v: u32) -> bool {
        v == VEC_ADC && {
            let sra = self.read_data(ADCSRA);
            sra & ADIF != 0 && sra & ADIE != 0
        }
    }

    /// A reset drops a conversion in flight.
    pub(super) fn reset_adc(&mut self) {
        self.adc = AdcState::default();
    }

    /// Finish an ADC conversion whose thirteen ADC clocks have elapsed.
    pub(super) fn tick_adc(&mut self) {
        let Some(start) = self.adc.conv_start else {
            return;
        };
        // ADPS selects the ADC clock: the datasheet's table is 2, 2, 4, 8,
        // 16, 32, 64, 128 for values 0..7. Thirteen clocks per conversion.
        let div = match self.read_data(ADCSRA) & ADPS_MASK {
            0 | 1 => 2,
            2 => 4,
            3 => 8,
            4 => 16,
            5 => 32,
            6 => 64,
            _ => 128,
        };
        if self.cycles.wrapping_sub(start) < ADC_CLOCKS * div {
            return;
        }
        // The datasheet's transfer function: Vin = (code + 0.5) / 1024 *
        // Vref, so code = floor(Vin / Vref * 1024), saturating at full
        // scale. An absent reference cannot convert anything.
        let code = if self.adc.vref < MIN_VREF {
            0
        } else {
            ((self.adc.sample / self.adc.vref) * 1024.0).clamp(0.0, 1023.0) as u16
        };
        if self.adc.adlar {
            self.data[ADCL] = (code << 6) as u8; // left adjusted: bits 9:2 in ADCH
            self.data[ADCH] = (code >> 2) as u8;
        } else {
            self.data[ADCL] = code as u8;
            self.data[ADCH] = (code >> 8) as u8;
        }
        self.data[ADCSRA] = (self.data[ADCSRA] & !ADSC) | ADIF;
        self.adc.conv_start = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avr::testutil::*;

    /// Set up a conversion on `admux` and start it; `nops()` burns the cycles.
    fn start_conversion(avr: &mut Avr, admux: u8, adps: u8) {
        avr.write_data(ADMUX, admux);
        avr.write_data(ADCSRA, ADEN | adps);
        avr.write_data(ADCSRA, ADEN | adps | ADSC);
    }

    #[test]
    fn adc_converts_a_quarter_scale_input_to_256() {
        // AVcc as the reference (REFS = 01), channel 0, prescaler /128: one
        // conversion is 13 ADC clocks of 128 CPU cycles = 1664 cycles.
        // 1.25 V / 5 V * 1024 = 256 = 0x0100.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [1.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        start_conversion(&mut avr, 0x40, 7);
        avr.run(1663);
        assert_eq!(
            avr.read_data(ADCSRA) & ADSC,
            ADSC,
            "still converting at 1663 cycles"
        );
        assert_eq!(avr.read_data(ADCSRA) & ADIF, 0, "no result yet");
        avr.run(1);
        assert_eq!(avr.read_data(ADCL), 0x00, "low byte of 256");
        assert_eq!(avr.read_data(ADCH), 0x01, "high byte of 256");
        assert_eq!(
            avr.read_data(ADCSRA) & ADSC,
            0,
            "ADSC clears when the result lands"
        );
        assert_eq!(
            avr.read_data(ADCSRA) & ADIF,
            ADIF,
            "completion raises the flag"
        );
    }

    #[test]
    fn adc_saturates_at_both_ends_of_the_range() {
        // The datasheet's transfer function, code = floor(Vin / Vref * 1024),
        // saturates at 1023; a floating channel sits at 0.
        for (volts, code) in [(0.0, 0x0000u16), (5.0, 0x03FF), (6.0, 0x03FF)] {
            let mut avr = nops();
            avr.set_adc_inputs(5.0, 5.0, [volts, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
            start_conversion(&mut avr, 0x40, 7);
            avr.run(1664);
            let got = u16::from(avr.read_data(ADCL)) | (u16::from(avr.read_data(ADCH)) << 8);
            assert_eq!(got, code, "{volts} V against a 5 V reference");
        }
    }

    #[test]
    fn adc_reference_and_channel_are_both_selectable() {
        // REFS = 11 is the internal 1.1 V bandgap: 0.55 V is half scale, and
        // channel 14 (the bandgap itself) measures full scale against it.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [0.55, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        start_conversion(&mut avr, 0xC0, 7);
        avr.run(1664);
        assert_eq!(
            u16::from(avr.read_data(ADCH)) << 8 | u16::from(avr.read_data(ADCL)),
            512
        );

        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [0.0; 8]);
        start_conversion(&mut avr, 0xCE, 7); // MUX 14 = the 1.1 V bandgap
        avr.run(1664);
        assert_eq!(
            u16::from(avr.read_data(ADCH)) << 8 | u16::from(avr.read_data(ADCL)),
            1023
        );

        // The AREF pin is the third reference source (REFS = 00); with
        // nothing wired to it there is no reference and no conversion.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 0.0, [5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        start_conversion(&mut avr, 0x00, 7);
        avr.run(1664);
        assert_eq!(avr.read_data(ADCH), 0, "an unpowered AREF cannot convert");
    }

    #[test]
    fn the_temperature_channel_reads_its_nominal_volts() {
        // Channel 8 is the on-chip sensor. Against the 1.1 V bandgap the
        // datasheet's nominal 0.314 V at 25 °C is 0.314/1.1 * 1024 = 292.3,
        // so the code lands near 292 — the point is that it is a plausible
        // 1.1 V-referred reading, not an exact specification.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [0.0; 8]);
        start_conversion(&mut avr, 0xC8, 7); // REFS = 11 (bandgap), MUX = 8
        avr.run(1664);
        let code = u16::from(avr.read_data(ADCH)) << 8 | u16::from(avr.read_data(ADCL));
        assert!(
            (285..=300).contains(&code),
            "the temperature sensor should read near 292, read {code}"
        );
        // It is a voltage, not a constant: a 5 V reference scales it the
        // same way it scales any other channel: 0.314/5 * 1024 = 64.3.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [0.0; 8]);
        start_conversion(&mut avr, 0x48, 7); // REFS = 01 (AVcc), MUX = 8
        avr.run(1664);
        let code = u16::from(avr.read_data(ADCH)) << 8 | u16::from(avr.read_data(ADCL));
        assert!(
            (60..=68).contains(&code),
            "against AVcc it reads 64ish, read {code}"
        );
    }

    #[test]
    fn adc_left_adjust_moves_the_high_bits_into_adch() {
        // ADLAR: ADCH holds result bits 9:2 and ADCL holds bits 1:0 in its
        // top two bits. 0.5 V / 5 V * 1024 = 102 = 0b0001100110, so ADCH =
        // 102 >> 2 = 25 and ADCL = (102 & 3) << 6 = 128.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        start_conversion(&mut avr, 0x40 | ADLAR, 7);
        avr.run(1664);
        assert_eq!(avr.read_data(ADCH), 25);
        assert_eq!(avr.read_data(ADCL), 128);
    }

    #[test]
    fn the_adc_prescaler_divides_the_conversion_time() {
        // ADPS = 3 is /8, so 13 clocks are 104 CPU cycles.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [2.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        start_conversion(&mut avr, 0x40, 3);
        avr.run(103);
        assert_eq!(avr.read_data(ADCSRA) & ADSC, ADSC, "busy at 103 cycles");
        avr.run(1);
        assert_eq!(avr.read_data(ADCH), 0x02, "512 at 104 cycles");
    }

    #[test]
    fn adc_completion_raises_its_interrupt() {
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [2.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        avr.write_data(ADMUX, 0x40);
        avr.write_data(ADCSRA, ADEN | ADIE | 7);
        avr.write_data(SREG, F_I);
        avr.write_data(ADCSRA, ADEN | ADIE | ADSC | 7);
        avr.run(1664);
        assert_eq!(
            avr.read_data(ADCSRA) & ADIF,
            ADIF,
            "the conversion finished"
        );
        avr.run(4);
        // _VECTOR(21) is the ADC: word 2 * 21 = 42.
        assert_eq!(avr.pc, 42, "the ADC vector was taken");
        assert!(!avr.flag(F_I), "taking the interrupt cleared I");
        assert_eq!(
            avr.read_data(ADCSRA) & ADIF,
            0,
            "entering the vector cleared the flag"
        );
    }

    #[test]
    fn a_start_request_during_a_conversion_is_ignored() {
        // The hardware does not restart a conversion that is already
        // running, so the result still lands 1664 cycles after the first
        // request even if the firmware writes ADSC again.
        let mut avr = nops();
        avr.set_adc_inputs(5.0, 5.0, [2.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        start_conversion(&mut avr, 0x40, 7);
        avr.run(100);
        avr.write_data(ADCSRA, ADEN | 7 | ADSC);
        avr.run(1564);
        assert_eq!(avr.read_data(ADCSRA) & ADSC, 0, "done at 1664, not at 1764");
        assert_eq!(avr.read_data(ADCH), 0x02);
    }
}

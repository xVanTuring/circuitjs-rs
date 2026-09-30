// SPDX-License-Identifier: GPL-2.0-or-later
//! Timer/counters 0, 1 and 2.
//!
//! Each timer is a small state machine advanced by [`Avr::tick_timers`] once
//! per instruction, from the cycles the instruction consumed: the prescaler
//! divides the CPU clock, the counter counts, and the compare units set their
//! flags, request interrupts (`TIFR`/`TIMSK`) and drive their output pins.
//! Waveform generation is modelled as the datasheet describes it — normal,
//! CTC, fast PWM and phase-correct PWM — including the double-buffered `OCR`
//! registers and the `TOV`/`OCF` flags firmware polls.
//!
//! Timer1 has the 16-bit counter with its staged `TEMP` register, and the
//! input-capture unit: an `ICP1` edge copies the counter into `ICR1`.

use super::*;

/// Addresses and vectors of an 8-bit timer.
#[derive(Clone, Copy)]
pub(super) struct TimerRegs8 {
    tccr_a: usize,
    pub(super) tccr_b: usize,
    tcnt: usize,
    ocr_a: usize,
    ocr_b: usize,
    timsk: usize,
    pub(super) tifr: usize,
    /// The divisor each `CSn[2:0]` value selects; 0 is stopped.
    prescalers: [u64; 8],
}

/// Timer0 and Timer1 (datasheet tables 15-9 and 16-5): 6 and 7 clock from
/// the T0/T1 pins, which the model does not sample, so they count as
/// stopped rather than inventing edges.
const PRESCALERS_0_1: [u64; 8] = [0, 1, 8, 64, 256, 1024, 0, 0];
/// Timer2 (table 18-9) has a prescaler of its own, with two more steps.
const PRESCALERS_2: [u64; 8] = [0, 1, 8, 32, 64, 128, 256, 1024];

pub(super) const TIMER0: TimerRegs8 = TimerRegs8 {
    tccr_a: 0x44,
    tccr_b: 0x45,
    tcnt: 0x46,
    ocr_a: 0x47,
    ocr_b: 0x48,
    timsk: 0x6E,
    tifr: 0x35,
    prescalers: PRESCALERS_0_1,
};

pub(super) const TIMER2: TimerRegs8 = TimerRegs8 {
    tccr_a: 0xB0,
    tccr_b: 0xB1,
    tcnt: 0xB2,
    ocr_a: 0xB3,
    ocr_b: 0xB4,
    timsk: 0x70,
    tifr: 0x37,
    prescalers: PRESCALERS_2,
};

/// Addresses and vectors of the 16-bit timer.
#[derive(Clone, Copy)]
pub(super) struct TimerRegs16 {
    tccr_a: usize,
    pub(super) tccr_b: usize,
    pub(super) tcnt_l: usize,
    pub(super) tcnt_h: usize,
    pub(super) ocr_a_l: usize,
    pub(super) ocr_a_h: usize,
    pub(super) ocr_b_l: usize,
    pub(super) ocr_b_h: usize,
    pub(super) icr_l: usize,
    pub(super) icr_h: usize,
    timsk: usize,
    pub(super) tifr: usize,
}

pub(super) const TIMER1: TimerRegs16 = TimerRegs16 {
    tccr_a: 0x80,
    tccr_b: 0x81,
    tcnt_l: 0x84,
    tcnt_h: 0x85,
    icr_l: 0x86,
    icr_h: 0x87,
    ocr_a_l: 0x88,
    ocr_a_h: 0x89,
    ocr_b_l: 0x8A,
    ocr_b_h: 0x8B,
    timsk: 0x6F,
    tifr: 0x36,
};

const TIFR_TOV: u8 = 1 << 0;
const TIFR_OCF_A: u8 = 1 << 1;
const TIFR_OCF_B: u8 = 1 << 2;
const TIFR_ICF: u8 = 1 << 5;

/// `TCCR1B`'s capture-edge select: zero captures on a falling edge, one on a
/// rising edge. (Bit 7, `ICNC1`, enables the noise canceller; the model has
/// none to enable, and sampling coarse enough that it would not matter.)
const ICES1: u8 = 1 << 6;

/// Per-timer state that is not a plain SFR byte.
#[derive(Clone, Copy, Default)]
pub(super) struct TimerState {
    /// Absolute CPU cycle of the last processed prescaler tick.
    pub(super) last_tick: u64,
    /// Compare-output pin levels: OCnA and OCnB.
    pin_a: bool,
    pin_b: bool,
    /// Phase-correct counting direction.
    up: bool,
    /// High byte staged by a 16-bit register write, committed by the low byte.
    pub(super) hi_temp: u8,
}

impl TimerState {
    /// Phase-correct PWM starts counting up.
    pub(super) fn initial() -> Self {
        TimerState {
            up: true,
            ..TimerState::default()
        }
    }
}

/// Which timer flag (address, mask) an interrupt vector watches.
pub(super) fn timer_irq_flag(v: u32) -> Option<(usize, usize, u8)> {
    Some(match v {
        VEC_TIMER2_COMPA => (TIMER2.tifr, TIMER2.timsk, TIFR_OCF_A),
        VEC_TIMER2_COMPB => (TIMER2.tifr, TIMER2.timsk, TIFR_OCF_B),
        VEC_TIMER2_OVF => (TIMER2.tifr, TIMER2.timsk, TIFR_TOV),
        VEC_TIMER1_COMPA => (TIMER1.tifr, TIMER1.timsk, TIFR_OCF_A),
        VEC_TIMER1_COMPB => (TIMER1.tifr, TIMER1.timsk, TIFR_OCF_B),
        VEC_TIMER1_OVF => (TIMER1.tifr, TIMER1.timsk, TIFR_TOV),
        VEC_TIMER1_CAPT => (TIMER1.tifr, TIMER1.timsk, TIFR_ICF),
        VEC_TIMER0_COMPA => (TIMER0.tifr, TIMER0.timsk, TIFR_OCF_A),
        VEC_TIMER0_COMPB => (TIMER0.tifr, TIMER0.timsk, TIFR_OCF_B),
        VEC_TIMER0_OVF => (TIMER0.tifr, TIMER0.timsk, TIFR_TOV),
        _ => return None,
    })
}

/// Timer1's `CS1[2:0]` to a prescaler divisor; 0 means the timer is stopped.
fn prescaler(cs: u8) -> u64 {
    PRESCALERS_0_1[(cs & 7) as usize]
}

fn rd16(data: &[u8; DATA_END], lo: usize) -> u16 {
    u16::from(data[lo]) | (u16::from(data[lo + 1]) << 8)
}

fn wr16(data: &mut [u8; DATA_END], lo: usize, v: u16) {
    data[lo] = v as u8;
    data[lo + 1] = (v >> 8) as u8;
}

/// The level a PWM compare unit puts on its pin at counter value `tcnt`,
/// with `up` the counting direction in phase-correct mode (`None` in fast
/// PWM). A compare match changes the pin on the timer clock after the one
/// the counter equals `OCR` on, so non-inverting (2) fast PWM is high for
/// `OCR + 1` of `TOP + 1` ticks — `OCR = 0` still gives the one-tick spike
/// the datasheet describes (ATmega328P 15.7.3) — and phase-correct PWM for
/// `2 × OCR` of `2 × TOP`, a duty of exactly `OCR / TOP` (15.7.4). Inverting
/// (3) is the complement; 0 disconnects the pin and 1 (toggle) has no
/// meaning in the PWM modes.
fn pwm_pin(com: u8, tcnt: u16, ocr: u16, up: Option<bool>) -> Option<bool> {
    let high = match up {
        None => tcnt <= ocr,
        // Up-counting states run 1..=TOP and down-counting ones TOP-1..=0.
        Some(true) => tcnt <= ocr,
        Some(false) => tcnt < ocr,
    };
    match com {
        2 => Some(high),
        3 => Some(!high),
        _ => None,
    }
}

/// One prescaled tick of an 8-bit timer: counter, flags and compare outputs.
fn tick8(data: &mut [u8; DATA_END], st: &mut TimerState, r: &TimerRegs8, now: u64) {
    let p = r.prescalers[(data[r.tccr_b] & 7) as usize];
    if p == 0 {
        st.last_tick = now;
        return;
    }
    let ticks = now / p - st.last_tick / p;
    st.last_tick += ticks * p;
    if ticks == 0 {
        return;
    }
    // A sketch that leaves a timer alone for a long stretch must not stall the
    // core; only the last period matters for the flags and the pin.
    let ticks = ticks.min(4096);

    let tccr_a = data[r.tccr_a];
    let com_a = (tccr_a >> 6) & 3;
    let com_b = (tccr_a >> 4) & 3;
    let wgm = (tccr_a & 3) | ((data[r.tccr_b] >> 1) & 4);
    let ocr_a = data[r.ocr_a];
    let ocr_b = data[r.ocr_b];
    let mut tcnt = data[r.tcnt];
    let mut tifr = data[r.tifr];

    for _ in 0..ticks {
        match wgm {
            // Normal: count to 0xFF and wrap; TOV at the wrap. (4 and 6 are
            // reserved on the 8-bit timers.)
            0 | 4 | 6 => {
                tcnt = tcnt.wrapping_add(1);
                if tcnt == 0 {
                    tifr |= TIFR_TOV;
                }
                if tcnt == ocr_a {
                    tifr |= TIFR_OCF_A;
                    match com_a {
                        1 => st.pin_a = !st.pin_a,
                        2 => st.pin_a = false,
                        3 => st.pin_a = true,
                        _ => {}
                    }
                }
                if tcnt == ocr_b {
                    tifr |= TIFR_OCF_B;
                    if com_b == 1 {
                        st.pin_b = !st.pin_b;
                    }
                }
            }
            // CTC: TOP = OCRnA; the match clears the counter, so the period is
            // OCRnA + 1 ticks (OCRnA = 0 gives one tick).
            2 => {
                if tcnt >= ocr_a {
                    tcnt = 0;
                    tifr |= TIFR_OCF_A;
                    if com_a == 1 {
                        st.pin_a = !st.pin_a;
                    }
                } else {
                    tcnt += 1;
                    if tcnt == ocr_b {
                        tifr |= TIFR_OCF_B;
                        if com_b == 1 {
                            st.pin_b = !st.pin_b;
                        }
                    }
                }
            }
            // Fast PWM: TOP = 0xFF (3) or OCRnA (7); TOV at BOTTOM. The pin
            // follows the counter rather than latching at events, so a TCNT
            // or OCR write mid-period cannot leave it inverted.
            3 | 7 => {
                let top = if wgm == 3 { 0xFF } else { ocr_a };
                if tcnt >= top {
                    tcnt = 0;
                    tifr |= TIFR_TOV;
                } else {
                    tcnt += 1;
                }
                if tcnt == ocr_a {
                    tifr |= TIFR_OCF_A;
                }
                if tcnt == ocr_b {
                    tifr |= TIFR_OCF_B;
                }
                if let Some(v) = pwm_pin(com_a, tcnt.into(), ocr_a.into(), None) {
                    st.pin_a = v;
                }
                if let Some(v) = pwm_pin(com_b, tcnt.into(), ocr_b.into(), None) {
                    st.pin_b = v;
                }
            }
            // Phase correct: up then down, TOP = 0xFF (1) or OCRnA (5); the
            // overflow flag is set at BOTTOM.
            _ => {
                let top = if wgm == 1 { 0xFF } else { ocr_a };
                if st.up {
                    if tcnt >= top {
                        st.up = false;
                        tcnt = tcnt.saturating_sub(1);
                    } else {
                        tcnt += 1;
                    }
                } else if tcnt == 0 {
                    st.up = true;
                    tcnt = 1;
                    tifr |= TIFR_TOV;
                } else {
                    tcnt -= 1;
                }
                if tcnt == ocr_a {
                    tifr |= TIFR_OCF_A;
                }
                if tcnt == ocr_b {
                    tifr |= TIFR_OCF_B;
                }
                let up = Some(st.up);
                if let Some(v) = pwm_pin(com_a, tcnt.into(), ocr_a.into(), up) {
                    st.pin_a = v;
                }
                if let Some(v) = pwm_pin(com_b, tcnt.into(), ocr_b.into(), up) {
                    st.pin_b = v;
                }
            }
        }
    }
    data[r.tcnt] = tcnt;
    data[r.tifr] = tifr;
}

/// One prescaled tick of the 16-bit timer.
fn tick16(data: &mut [u8; DATA_END], st: &mut TimerState, r: &TimerRegs16, now: u64) {
    let p = prescaler(data[r.tccr_b]);
    if p == 0 {
        st.last_tick = now;
        return;
    }
    let ticks = now / p - st.last_tick / p;
    st.last_tick += ticks * p;
    if ticks == 0 {
        return;
    }
    let ticks = ticks.min(4096);

    let tccr_a = data[r.tccr_a];
    let com_a = (tccr_a >> 6) & 3;
    let com_b = (tccr_a >> 4) & 3;
    // WGM13:12 live in TCCR1B bits 4 and 3.
    let wgm = (tccr_a & 3) | ((data[r.tccr_b] >> 1) & 0x0C);
    let ocr_a = rd16(data, r.ocr_a_l);
    let ocr_b = rd16(data, r.ocr_b_l);
    let icr = rd16(data, r.icr_l);
    let top: u16 = match wgm {
        1 | 5 => 0x00FF,
        2 | 6 => 0x01FF,
        3 | 7 => 0x03FF,
        4 | 9 | 11 | 15 => ocr_a,
        8 | 10 | 12 | 14 => icr,
        _ => 0xFFFF,
    };
    let phase = matches!(wgm, 1 | 2 | 3 | 8 | 9 | 10 | 11);
    let pwm = matches!(wgm, 1 | 2 | 3 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 14 | 15);
    let ctc = wgm == 4 || wgm == 12;
    let mut tcnt = rd16(data, r.tcnt_l);
    let mut tifr = data[r.tifr];

    for _ in 0..ticks {
        if phase {
            if st.up {
                if tcnt >= top {
                    st.up = false;
                    tcnt = tcnt.saturating_sub(1);
                } else {
                    tcnt += 1;
                }
            } else if tcnt == 0 {
                st.up = true;
                tcnt = 1;
                tifr |= TIFR_TOV;
            } else {
                tcnt -= 1;
            }
            if tcnt == ocr_a {
                tifr |= TIFR_OCF_A;
            }
            if tcnt == ocr_b {
                tifr |= TIFR_OCF_B;
            }
            if wgm == 12 && tcnt == icr {
                tifr |= TIFR_ICF;
            }
            let up = Some(st.up);
            if let Some(v) = pwm_pin(com_a, tcnt, ocr_a, up) {
                st.pin_a = v;
            }
            if let Some(v) = pwm_pin(com_b, tcnt, ocr_b, up) {
                st.pin_b = v;
            }
        } else if pwm {
            if tcnt >= top {
                tcnt = 0;
                tifr |= TIFR_TOV;
            } else {
                tcnt += 1;
            }
            if tcnt == ocr_a {
                tifr |= TIFR_OCF_A;
            }
            if tcnt == ocr_b {
                tifr |= TIFR_OCF_B;
            }
            if let Some(v) = pwm_pin(com_a, tcnt, ocr_a, None) {
                st.pin_a = v;
            }
            if let Some(v) = pwm_pin(com_b, tcnt, ocr_b, None) {
                st.pin_b = v;
            }
        } else if ctc {
            if tcnt >= top {
                tcnt = 0;
                if wgm == 12 {
                    tifr |= TIFR_ICF;
                }
            } else {
                tcnt += 1;
                if tcnt == ocr_a {
                    tifr |= TIFR_OCF_A;
                    if com_a == 1 {
                        st.pin_a = !st.pin_a;
                    }
                }
                if tcnt == ocr_b {
                    tifr |= TIFR_OCF_B;
                    if com_b == 1 {
                        st.pin_b = !st.pin_b;
                    }
                }
            }
        } else {
            tcnt = tcnt.wrapping_add(1);
            if tcnt == 0 {
                tifr |= TIFR_TOV;
            }
            if tcnt == ocr_a {
                tifr |= TIFR_OCF_A;
                match com_a {
                    1 => st.pin_a = !st.pin_a,
                    2 => st.pin_a = false,
                    3 => st.pin_a = true,
                    _ => {}
                }
            }
            if tcnt == ocr_b {
                tifr |= TIFR_OCF_B;
                if com_b == 1 {
                    st.pin_b = !st.pin_b;
                }
            }
        }
    }
    wr16(data, r.tcnt_l, tcnt);
    data[r.tifr] = tifr;
}

impl Avr {
    /// Advance the three counters over the cycles the last instruction
    /// consumed. Called once per instruction from the run loop.
    pub(super) fn tick_timers(&mut self, now: u64) {
        tick8(&mut self.data, &mut self.t0, &TIMER0, now);
        tick16(&mut self.data, &mut self.t1, &TIMER1, now);
        tick8(&mut self.data, &mut self.t2, &TIMER2, now);
    }

    /// Is `addr` one of the `TCCRnA` registers, whose `COMnx` bits connect a
    /// compare output to its pin or hand the pin back to `PORTx`?
    pub(super) fn is_compare_control(addr: usize) -> bool {
        addr == TIMER0.tccr_a || addr == TIMER1.tccr_a || addr == TIMER2.tccr_a
    }

    /// The six compare-output levels (OC0A, OC0B, OC1A, OC1B, OC2A, OC2B),
    /// so a tick that moved one of them can be noticed without recomputing
    /// every pin.
    pub(super) fn compare_outputs(&self) -> [bool; 6] {
        [
            self.t0.pin_a,
            self.t0.pin_b,
            self.t1.pin_a,
            self.t1.pin_b,
            self.t2.pin_a,
            self.t2.pin_b,
        ]
    }

    /// A reset stops all three counters and clears what the compare units
    /// were driving.
    pub(super) fn reset_timers(&mut self) {
        self.t0 = TimerState::initial();
        self.t1 = TimerState::initial();
        self.t2 = TimerState::initial();
    }

    /// Capture the counter into `ICR1` when ICP1 moves the way `ICES1`
    /// selects. The noise canceller (`ICNC1`) is not modelled: this core sees
    /// one pin sample per timestep, orders of magnitude coarser than the four
    /// samples it filters over, so there is nothing left for it to reject.
    pub(super) fn note_capture_edge(&mut self, changed: u8, bits: u8) {
        const ICP1: u8 = 1 << 0;
        if changed & ICP1 == 0 {
            return;
        }
        let rising = bits & ICP1 != 0;
        let wants_rising = self.read_data(TIMER1.tccr_b) & ICES1 != 0;
        if rising != wants_rising {
            return; // the edge went the other way
        }
        let tcnt = rd16(&self.data, TIMER1.tcnt_l);
        wr16(&mut self.data, TIMER1.icr_l, tcnt);
        self.data[TIMER1.tifr] |= TIFR_ICF;
    }

    /// Is the timer line watching vector `v` asserting (flag set and enabled)?
    pub(super) fn timer_irq(&self, v: u32) -> bool {
        let Some((tifr, timsk, mask)) = timer_irq_flag(v) else {
            return false;
        };
        self.read_data(tifr) & mask != 0 && self.read_data(timsk) & mask != 0
    }

    /// The compare unit's level for a pin, when it reaches that pin at all: a
    /// timer only drives a pin that is an output and whose channel has a
    /// non-zero `COMnx` setting.
    pub(super) fn timer_pin_level(&self, port: usize, bit: u8) -> Option<bool> {
        if self.read_data(DATA_DDR[port]) & (1 << bit) == 0 {
            return None;
        }
        let (com, level) = match (port, bit) {
            (2, 5) => (self.read_data(TIMER0.tccr_a) >> 4 & 3, self.t0.pin_b), // D5  OC0B
            (2, 6) => (self.read_data(TIMER0.tccr_a) >> 6 & 3, self.t0.pin_a), // D6  OC0A
            (0, 1) => (self.read_data(TIMER1.tccr_a) >> 6 & 3, self.t1.pin_a), // D9  OC1A
            (0, 2) => (self.read_data(TIMER1.tccr_a) >> 4 & 3, self.t1.pin_b), // D10 OC1B
            (0, 3) => (self.read_data(TIMER2.tccr_a) >> 6 & 3, self.t2.pin_a), // D11 OC2A
            (2, 3) => (self.read_data(TIMER2.tccr_a) >> 4 & 3, self.t2.pin_b), // D3  OC2B
            _ => return None,
        };
        if com == 0 {
            None
        } else {
            Some(level)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avr::testutil::*;

    #[test]
    fn timer0_counts_one_tick_per_cpu_cycle_when_unprescaled() {
        let mut avr = nops();
        avr.write_data(TIMER0.tccr_b, 1); // CS = 1: /1
        avr.run(10);
        assert_eq!(avr.read_data(TIMER0.tcnt), 10);
    }

    #[test]
    fn timer0_prescaler_divides_the_cpu_clock() {
        let mut avr = prog(&[0x0000; 300]);
        avr.write_data(TIMER0.tccr_b, 3); // CS = 3: /64
        avr.run(192);
        // 192 CPU cycles are 3 prescaler ticks; the counter only sees those.
        assert_eq!(avr.read_data(TIMER0.tcnt), 3);
    }

    #[test]
    fn timer2_has_its_own_prescaler_table() {
        // Datasheet table 18-9: Timer2's CS2 selects /1, /8, /32, /64, /128,
        // /256 and /1024 — not Timer0's /64 at 3 and /1024 at 5. The
        // Arduino core's tone() runs Timer2 at CS = 5, /128.
        for (cs, div) in [
            (1u8, 1u64),
            (2, 8),
            (3, 32),
            (4, 64),
            (5, 128),
            (6, 256),
            (7, 1024),
        ] {
            let mut avr = prog(&[0x0000; 2100]);
            avr.write_data(TIMER2.tccr_b, cs);
            avr.run(div * 5);
            assert_eq!(avr.read_data(TIMER2.tcnt), 5, "CS2 = {cs}");
        }
        // Timer0 keeps its own table: CS = 5 is /1024.
        let mut avr = prog(&[0x0000; 2100]);
        avr.write_data(TIMER0.tccr_b, 5);
        avr.run(1024 * 2);
        assert_eq!(avr.read_data(TIMER0.tcnt), 2);
    }

    #[test]
    fn timer0_overflow_fires_vector_16_after_a_whole_period() {
        // /64 and an 8-bit counter: one overflow every 256 * 64 = 16384
        // cycles, exactly the period the Arduino core relies on for millis().
        let mut avr = prog(&[0x0000; 8]);
        avr.write_data(TIMER0.tccr_b, 3);
        avr.write_data(TIMER0.timsk, TIFR_TOV);
        avr.write_data(SREG, F_I);
        avr.run(16_383);
        assert_eq!(
            avr.read_data(TIMER0.tcnt),
            255,
            "one tick short of the wrap"
        );
        assert_eq!(avr.read_data(TIMER0.tifr) & TIFR_TOV, 0, "no overflow yet");
        avr.run(1);
        assert_eq!(avr.read_data(TIMER0.tifr) & TIFR_TOV, TIFR_TOV, "TOV0 set");
        // The interrupt is taken before the next instruction fetch; entering
        // the vector at word (16-1)*2 = 30 clears the flag, as the chip does.
        avr.run(4);
        assert_eq!(avr.pc, 32, "TIMER0_OVF (_VECTOR(16)) -> word 2*16");
        assert!(!avr.flag(F_I), "the vector clears the global enable");
        assert_eq!(
            avr.read_data(TIMER0.tifr) & TIFR_TOV,
            0,
            "flag cleared on entry"
        );
    }

    #[test]
    fn timer0_compare_match_interrupt_fires_earlier_than_the_overflow() {
        // The counter passes OCR0A at tick 100 and the overflow only at tick
        // 256, so the compare match is the interrupt that comes first.
        let mut avr = prog(&[0x0000; 8]);
        avr.write_data(TIMER0.ocr_a, 100);
        avr.write_data(TIMER0.tccr_b, 1); // /1
        avr.write_data(TIMER0.timsk, TIFR_OCF_A);
        avr.write_data(SREG, F_I);
        avr.run(99);
        assert_eq!(
            avr.read_data(TIMER0.tifr) & TIFR_OCF_A,
            0,
            "not yet at 99 ticks"
        );
        avr.run(1);
        assert_eq!(
            avr.read_data(TIMER0.tifr) & TIFR_OCF_A,
            TIFR_OCF_A,
            "match at 100"
        );
        avr.run(4);
        // TIMER0_COMPA is _VECTOR(14), so word 2*14 = 28.
        assert_eq!(avr.pc, 28, "TIMER0_COMPA (_VECTOR(14)) -> word 28");
    }

    #[test]
    fn ctc_resets_the_counter_on_the_match_and_toggles_the_pin() {
        let mut avr = nops();
        // WGM = 2 (CTC, TOP = OCR0A), COM0A = 1 (toggle OC0A on match).
        avr.write_data(TIMER0.tccr_a, 0x02 | 0x40);
        avr.write_data(TIMER0.tccr_b, 1);
        avr.write_data(TIMER0.ocr_a, 9);
        avr.write_data(DATA_DDR[2], 1 << 6); // D6 = OC0A is an output
        avr.run(9);
        assert_eq!(avr.read_data(TIMER0.tcnt), 9);
        assert!(!avr.pin_level(2, 6), "no toggle before the match");
        avr.run(1); // the tenth tick reaches TOP
        assert_eq!(avr.read_data(TIMER0.tcnt), 0, "CTC clears the counter");
        assert_eq!(avr.read_data(TIMER0.tifr) & TIFR_OCF_A, TIFR_OCF_A);
        assert!(avr.pin_level(2, 6), "the toggle flipped the pin high");
        avr.run(10);
        assert!(!avr.pin_level(2, 6), "and back low on the next match");
    }

    #[test]
    fn fast_pwm_latches_the_pin_at_bottom_and_clears_it_on_the_match() {
        let mut avr = prog(&[0x0000; 300]);
        // WGM = 3 (fast PWM, TOP = 0xFF), COM0A = 2 (non-inverting).
        avr.write_data(TIMER0.tccr_a, 0x03 | 0x80);
        avr.write_data(TIMER0.tccr_b, 1);
        avr.write_data(TIMER0.ocr_a, 64);
        avr.write_data(DATA_DDR[2], 1 << 6);
        // Tick 1 is BOTTOM+1: the pin was set high at BOTTOM.
        avr.run(1);
        assert!(avr.pin_level(2, 6), "high below the match");
        avr.run(63); // counter 64: the match ...
        assert_eq!(avr.read_data(TIMER0.tcnt), 64);
        assert!(avr.pin_level(2, 6), "... clears the pin on the next clock");
        avr.run(1);
        assert!(!avr.pin_level(2, 6), "low from the match to the wrap");
        avr.run(191); // 256 ticks: the counter wrapped back to BOTTOM
        assert_eq!(avr.read_data(TIMER0.tcnt), 0);
        assert!(avr.pin_level(2, 6), "high again at BOTTOM");
    }

    /// Ticks the pin is high over one whole period of `period` ticks, with
    /// timer 0 running at /1 on nothing but NOPs.
    fn high_ticks(avr: &mut Avr, port: usize, bit: u8, period: u32) -> u32 {
        let mut high = 0;
        for _ in 0..period {
            avr.run(1);
            high += u32::from(avr.pin_level(port, bit));
        }
        high
    }

    fn timer0_pwm(wgm_a: u8, ocr: u8) -> Avr {
        let mut avr = prog(&[0x0000; 2000]);
        avr.write_data(TIMER0.tccr_a, wgm_a | 0x80); // COM0A = 2
        avr.write_data(TIMER0.tccr_b, 1);
        avr.write_data(TIMER0.ocr_a, ocr);
        avr.write_data(DATA_DDR[2], 1 << 6);
        avr
    }

    #[test]
    fn fast_pwm_is_high_for_ocr_plus_one_ticks() {
        // Datasheet 15.7.3: OCR0A = BOTTOM is a one-tick spike each period,
        // OCR0A = MAX is steadily high.
        for (ocr, high) in [(0, 1), (64, 65), (191, 192), (255, 256)] {
            let mut avr = timer0_pwm(0x03, ocr);
            avr.run(7); // anywhere in the period
            assert_eq!(high_ticks(&mut avr, 2, 6, 256), high, "OCR0A = {ocr}");
        }
    }

    #[test]
    fn phase_correct_pwm_is_high_for_twice_ocr_ticks() {
        // Datasheet 15.7.4: a period is 510 ticks and the duty OCR0A / 255,
        // so 0 is steadily low and 255 steadily high. This is the mode the
        // Arduino core's analogWrite() uses on D3, D9, D10 and D11.
        for (ocr, high) in [(0, 0), (1, 2), (64, 128), (191, 382), (255, 510)] {
            let mut avr = timer0_pwm(0x01, ocr);
            avr.run(300); // anywhere in the period, on the way down
            assert_eq!(high_ticks(&mut avr, 2, 6, 510), high, "OCR0A = {ocr}");
        }
    }

    #[test]
    fn timer1_stages_sixteen_bit_register_writes() {
        let mut avr = Avr::new();
        avr.reset_cpu();
        avr.write_data(TIMER1.tcnt_h, 0x12);
        assert_eq!(avr.read_data(TIMER1.tcnt_h), 0, "the high byte waits");
        avr.write_data(TIMER1.tcnt_l, 0x34);
        assert_eq!(avr.read_data(TIMER1.tcnt_l), 0x34);
        assert_eq!(
            avr.read_data(TIMER1.tcnt_h),
            0x12,
            "committed with the low byte"
        );
        avr.write_data(TIMER1.ocr_a_h, 0x0F);
        avr.write_data(TIMER1.ocr_a_l, 0xFF);
        assert_eq!(rd16(&avr.data, TIMER1.ocr_a_l), 0x0FFF);
    }

    #[test]
    fn timer1_mode_14_is_fast_pwm_with_icr1_as_top() {
        // This is the mode the Arduino core selects for analogWrite() on D9
        // and D10: WGM = 14, TOP = ICR1.
        let mut avr = prog(&[0x0000; 300]);
        avr.write_data(TIMER1.tccr_a, 0x02 | 0x80); // WGM11 | COM1A1
        avr.write_data(TIMER1.tccr_b, 0x18 | 1); // WGM13 | WGM12 | CS=1
        avr.write_data(TIMER1.icr_l, 0xFF);
        avr.write_data(TIMER1.icr_h, 0x00);
        avr.write_data(TIMER1.ocr_a_l, 0x40); // duty 64 of 255
        avr.write_data(TIMER1.ocr_a_h, 0x00);
        avr.write_data(DATA_DDR[0], 1 << 1); // D9 = OC1A is an output
        avr.run(1);
        assert!(avr.pin_level(0, 1), "high below the match");
        avr.run(64);
        assert!(!avr.pin_level(0, 1), "low after the match");
        avr.run(191);
        assert!(avr.pin_level(0, 1), "high again at BOTTOM");
    }

    #[test]
    fn a_timer_pin_is_left_alone_without_a_com_setting() {
        let mut avr = nops();
        avr.write_data(DATA_DDR[2], 1 << 5);
        avr.write_data(DATA_PORT[2], 1 << 5);
        avr.write_data(TIMER0.tccr_a, 0x03); // fast PWM but COM0B = 0
        avr.write_data(TIMER0.tccr_b, 1);
        avr.write_data(TIMER0.ocr_b, 0);
        avr.run(10);
        assert!(avr.pin_level(2, 5), "the port latch still drives the pin");
    }

    /// `ICR1` as the sixteen bits the hardware captures in one go.
    fn icr1(avr: &Avr) -> u16 {
        u16::from(avr.read_data(TIMER1.icr_l)) | (u16::from(avr.read_data(TIMER1.icr_h)) << 8)
    }

    #[test]
    fn a_capture_edge_copies_the_counter_into_icr1() {
        // Timer1 free-running at /1 — a tick per CPU cycle — with the rising
        // edge selected. ICP1 is PB0, the Uno's D8.
        let mut avr = nops();
        avr.write_data(TIMER1.tccr_b, ICES1 | 1); // ICES1 (rising), CS = 1
        avr.run(1000);
        avr.sync_pins(0, 0b1); // PB0 goes high: the selected edge
        assert_eq!(
            avr.read_data(TIMER1.tifr) & TIFR_ICF,
            TIFR_ICF,
            "ICF1 is raised"
        );
        assert_eq!(icr1(&avr), 1000, "ICR1 holds the counter at that moment");
    }

    #[test]
    fn the_capture_edge_follows_ices1() {
        let mut avr = nops();
        avr.write_data(TIMER1.tccr_b, 1); // ICES1 clear: falling edge
        avr.sync_pins(0, 0b1); // a rising edge is not the one selected
        assert_eq!(
            avr.read_data(TIMER1.tifr) & TIFR_ICF,
            0,
            "nothing captured yet"
        );
        avr.run(250);
        avr.sync_pins(0, 0b0); // falling, at cycle 250
        assert_eq!(avr.read_data(TIMER1.tifr) & TIFR_ICF, TIFR_ICF);
        assert_eq!(icr1(&avr), 250);
    }

    #[test]
    fn a_pin_that_does_not_move_captures_nothing() {
        // The element calls `sync_pins` for every pin on every timestep, so a
        // level that stays put must not overwrite a capture.
        let mut avr = nops();
        avr.write_data(TIMER1.tccr_b, ICES1 | 1);
        avr.sync_pins(0, 0b1);
        let first = icr1(&avr);
        avr.run(500);
        avr.sync_pins(0, 0b1); // still high: no edge
        assert_eq!(icr1(&avr), first, "ICR1 kept its captured value");
    }

    #[test]
    fn the_capture_interrupt_is_taken_at_its_vector() {
        let mut avr = nops();
        avr.write_data(TIMER1.tccr_b, ICES1 | 1);
        avr.write_data(TIMER1.timsk, TIFR_ICF); // ICIE1
        avr.write_data(SREG, F_I);
        avr.run(100);
        avr.sync_pins(0, 0b1);
        assert!(avr.peripheral_irq(VEC_TIMER1_CAPT));
        avr.run(4);
        // _VECTOR(10) is TIMER1_CAPT: word 2 * 10 = 20.
        assert_eq!(avr.pc, 20, "the capture vector was taken");
        assert_eq!(
            avr.read_data(TIMER1.tifr) & TIFR_ICF,
            0,
            "entering it cleared ICF1"
        );
        assert_eq!(icr1(&avr), 100, "the capture itself survives");
    }
}

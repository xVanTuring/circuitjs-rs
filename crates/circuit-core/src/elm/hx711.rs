// SPDX-License-Identifier: GPL-2.0-or-later
//! The HX711 24-bit load-cell amplifier, with its load cell as one element.
//!
//! CircuitJS1 has nothing like it; this is an addition for the
//! microcontroller boards, modelled on Avia Semiconductor's HX711 datasheet,
//! not a port. The chip talks on two wires: DOUT goes low when a conversion
//! is ready, and each rising edge on PD_SCK then shifts out the next of 24
//! bits, most significant first. The 25th pulse sets DOUT high again; one,
//! two or three pulses past the 24th choose the input and gain of the next
//! conversion (channel A at 128, channel B at 32, channel A at 64). PD_SCK
//! held high longer than 60 µs powers the chip down, and taking it low again
//! resets it to channel A at gain 128.
//!
//! A sketch shifts the bits in a few microseconds after each clock edge, far
//! inside a timestep, so the chip is a [`PinDevice`] a board runs its core
//! against ([`crate::pin_device`]), timed on the board's clock. Without a
//! board nothing clocks it and DOUT rests high.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, NodeRef, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_device::PinDevice;
use crate::pin_trace::PinDrive;
use crate::sim::State;

/// The first of the codes given to the second batch of parts (248–252).
pub const HX711_DUMP_TYPE: i32 = 248;

/// Output data rate with RATE low: 10 samples a second.
pub const SAMPLE_PERIOD: f64 = 0.1;
/// Settling time after power-up or reset at 10 samples a second: the first
/// conversion is ready this long after the chip starts.
pub const SETTLING: f64 = 0.4;
/// PD_SCK high for longer than this powers the chip down.
pub const POWER_DOWN_AFTER: f64 = 60e-6;
/// The largest and smallest 24-bit two's-complement outputs.
pub const MAX_CODE: i32 = 0x7F_FFFF;
pub const MIN_CODE: i32 = -0x80_0000;

/// What the next conversion measures, chosen by the pulses after a read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Channel A, gain 128: 25 pulses.
    A128,
    /// Channel B, gain 32: 26 pulses.
    B32,
    /// Channel A, gain 64: 27 pulses.
    A64,
}

impl Input {
    /// The input a read of `pulses` pulses asks for, if it was a whole read.
    fn chosen_by(pulses: u32) -> Option<Input> {
        match pulses {
            0..=24 => None,
            25 => Some(Input::A128),
            26 => Some(Input::B32),
            _ => Some(Input::A64),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Input::A128 => "A, gain 128",
            Input::B32 => "B, gain 32",
            Input::A64 => "A, gain 64",
        }
    }
}

/// The chip as a board's firmware meets it on DOUT and PD_SCK, on the
/// board's clock.
#[derive(Clone, Debug, PartialEq)]
pub struct Hx711 {
    /// The load on the cell in grams, the counts a gram adds on channel A at
    /// gain 128, and the counts it reads there with nothing on it.
    pub weight: f64,
    pub scale: f64,
    pub offset: f64,
    /// The supply is up.
    pub powered: bool,
    /// The chip has a clock to run on: set by the first board run after the
    /// supply came up.
    clocked: bool,
    hz: u64,
    /// Powered down by PD_SCK held high.
    down: bool,
    /// PD_SCK's level, and the cycle it last rose.
    sck: bool,
    sck_rose: u64,
    /// The cycle the next conversion is ready.
    next_ready: u64,
    /// What the next conversion measures.
    input: Input,
    /// The last conversion's result, and what it measured.
    pub data: i32,
    pub data_input: Input,
    /// A conversion is ready and not yet read out.
    fresh: bool,
    /// Rising edges on PD_SCK since the last conversion was ready.
    pulses: u32,
    /// Conversions read out whole.
    pub reads: u64,
}

impl Hx711 {
    pub fn new(weight: f64, scale: f64, offset: f64) -> Self {
        Hx711 {
            weight,
            scale,
            offset,
            powered: false,
            clocked: false,
            hz: 1,
            down: false,
            sck: false,
            sck_rose: 0,
            next_ready: 0,
            input: Input::A128,
            data: 0,
            data_input: Input::A128,
            fresh: false,
            pulses: 0,
            reads: 0,
        }
    }

    fn cycles(&self, seconds: f64) -> u64 {
        (seconds * self.hz as f64).round() as u64
    }

    /// What `input` reads now, as a 24-bit code. Channel A carries the load
    /// cell, scaled by its gain against 128; channel B has nothing on it.
    pub fn code(&self, input: Input) -> i32 {
        let counts = match input {
            Input::A128 => self.offset + self.weight * self.scale,
            Input::A64 => (self.offset + self.weight * self.scale) / 2.0,
            Input::B32 => 0.0,
        };
        counts.round().clamp(MIN_CODE as f64, MAX_CODE as f64) as i32
    }

    /// Reset as the datasheet's power-on or PD_SCK reset does: channel A at
    /// gain 128, the first conversion a settling time away.
    fn restart(&mut self, cycle: u64) {
        self.down = false;
        self.input = Input::A128;
        self.fresh = false;
        self.pulses = 0;
        self.next_ready = cycle + self.cycles(SETTLING);
    }

    /// Let everything due by `cycle` happen: a power-down once PD_SCK has
    /// been high long enough, and conversions coming ready.
    pub fn advance(&mut self, cycle: u64) {
        if !self.clocked {
            return;
        }
        if self.sck && !self.down && cycle >= self.sck_rose + self.cycles(POWER_DOWN_AFTER) {
            self.down = true;
            self.fresh = false;
        }
        if self.down {
            return;
        }
        let period = self.cycles(SAMPLE_PERIOD).max(1);
        while self.next_ready <= cycle {
            // A read under way keeps its data; the conversion is lost.
            let reading = self.fresh && self.pulses > 0;
            if !reading {
                if let Some(input) = Input::chosen_by(self.pulses) {
                    self.input = input;
                }
                self.data = self.code(self.input);
                self.data_input = self.input;
                self.fresh = true;
                self.pulses = 0;
            }
            self.next_ready += period;
        }
    }

    /// PD_SCK is driven to `high` at `cycle`, on a clock of `hz`.
    pub fn clock(&mut self, high: bool, cycle: u64, hz: u64) {
        if !self.powered {
            return;
        }
        if !self.clocked {
            self.clocked = true;
            self.hz = hz.max(1);
            self.sck = high;
            self.sck_rose = cycle;
            self.restart(cycle);
        }
        self.advance(cycle);
        match (self.sck, high) {
            (false, true) => {
                self.sck_rose = cycle;
                if !self.down {
                    self.pulses += 1;
                    if self.fresh && self.pulses == 25 {
                        self.fresh = false;
                        self.reads += 1;
                    }
                }
            }
            (true, false) if self.down => self.restart(cycle),
            _ => {}
        }
        self.sck = high;
    }

    /// The cycle of the next thing the chip does by itself.
    pub fn next_change(&self) -> Option<u64> {
        if !self.clocked || !self.powered {
            return None;
        }
        if self.down {
            return None;
        }
        let ready = self.next_ready;
        if self.sck {
            Some(ready.min(self.sck_rose + self.cycles(POWER_DOWN_AFTER)))
        } else {
            Some(ready)
        }
    }

    /// DOUT: low when a conversion is ready, then its bits after each rising
    /// edge, high once the 25th has come or while nothing is ready.
    pub fn dout(&self) -> bool {
        if !self.clocked || self.down || !self.fresh {
            return true;
        }
        match self.pulses {
            0 => false,
            n @ 1..=24 => (self.data >> (24 - n)) & 1 != 0,
            _ => true,
        }
    }

    /// Lose power: everything but the settings goes.
    pub fn power_off(&mut self) {
        *self = Hx711::new(self.weight, self.scale, self.offset);
    }
}

const PITCH: i32 = 16;
const POSTS: usize = 4;
const VCC: usize = 0;
const DT: usize = 1;
const SCK: usize = 2;
const GND: usize = 3;
const LABELS: [&str; POSTS] = ["VCC", "DT", "SCK", "GND"];
const BODY_X: i32 = 16;
const BOARD_W: i32 = 72;
const CELL_W: i32 = 136;
const TOP: i32 = -16;
const H: i32 = 80;

/// About 1.5 mA from 5 V, and the least supply it works on (DVDD 2.6 V).
const R_SUPPLY: f64 = 3300.0;
const MIN_SUPPLY: f64 = 2.6;
const R_IN: f64 = 1e8;
const R_OUT: f64 = 25.0;
const R_OFF: f64 = 1e8;

/// An HX711 module on VCC, DT, SCK and GND, with a load cell on its
/// channel A. The weight, scale and offset are set in the edit dialog.
pub struct Hx711Elm {
    base: Base,
    hx: Hx711,
    /// The source driving DT.
    vs: i32,
    out_current: f64,
    /// GND and VCC as last sampled; DT drives between them.
    rail: (f64, f64),
}

impl Hx711Elm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with(x, y, 500.0, 420.0, 8000.0)
    }

    fn with(x: i32, y: i32, weight: f64, scale: f64, offset: f64) -> Self {
        let mut e = Hx711Elm {
            base: Base::at(x, y),
            hx: Hx711::new(weight, scale, offset),
            vs: -1,
            out_current: 0.0,
            rail: (0.0, 0.0),
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let weight = toks.next_f64().unwrap_or(500.0);
        let scale = toks.next_f64().unwrap_or(420.0);
        let offset = toks.next_f64().unwrap_or(8000.0);
        let mut e = Hx711Elm::with(x1, y1, weight, scale, offset);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn chip(&self) -> &Hx711 {
        &self.hx
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }
}

impl PinDevice for Hx711Elm {
    fn device_nodes(&self) -> Vec<NodeRef> {
        vec![self.base.nodes[DT], self.base.nodes[SCK]]
    }

    fn pin_driven(&mut self, pin: usize, drive: PinDrive, cycle: u64, hz: u64) {
        if pin == 1 {
            let high = matches!(drive, PinDrive::High | PinDrive::PullUp);
            self.hx.clock(high, cycle, hz);
        }
    }

    fn next_change(&self) -> Option<u64> {
        self.hx.next_change()
    }

    fn advance_to(&mut self, cycle: u64) {
        self.hx.advance(cycle);
    }

    fn pin_output(&self, pin: usize) -> PinDrive {
        match pin {
            0 if self.hx.powered => {
                if self.hx.dout() {
                    PinDrive::High
                } else {
                    PinDrive::Low
                }
            }
            _ => PinDrive::Released,
        }
    }
}

impl Elm for Hx711Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Hx711
    }
    fn dump_type(&self) -> i32 {
        HX711_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!(
            "{} {} {} {}",
            self.dump_base(),
            self.hx.weight,
            self.hx.scale,
            self.hx.offset
        )
    }
    fn post_count(&self) -> usize {
        POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }
    fn internal_node_count(&self) -> usize {
        1
    }
    fn voltage_source_count(&self) -> usize {
        1
    }
    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(POSTS - 1);
        self.base.x2 = x + BODY_X + BOARD_W + CELL_W;
        self.base.y2 = y + (POSTS as i32 - 1) * PITCH;
        self.set_bbox(x, y + TOP, x + BODY_X + BOARD_W + CELL_W, y + TOP + H);
    }

    fn set_voltage_source(&mut self, _j: usize, vs: i32) {
        self.vs = vs;
    }

    fn set_current(&mut self, vn: i32, c: f64) {
        if vn == self.vs {
            self.out_current = c;
        }
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n: usize) -> bool {
        n == DT
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == DT {
            self.out_current
        } else {
            0.0
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_resistor(n[VCC], n[GND], R_SUPPLY);
        st.stamp_resistor(n[SCK], n[GND], R_IN);
        if self.vs >= 0 {
            let internal = n[POSTS];
            st.stamp_voltage_source_dynamic(0, internal, self.vs as usize);
            st.stamp_non_linear(internal);
            st.stamp_non_linear(n[DT]);
        }
    }

    /// DOUT is a push-pull output between the chip's supply rails.
    fn do_step(&mut self, st: &mut State) {
        if self.vs < 0 {
            return;
        }
        let (gnd, vcc) = self.rail;
        let (v, r) = match self.pin_output(0) {
            PinDrive::High => (vcc, R_OUT),
            PinDrive::Low => (gnd, R_OUT),
            _ => (gnd, R_OFF),
        };
        let internal = self.base.nodes[POSTS];
        st.update_voltage_source(0, internal, self.vs as usize, v);
        st.stamp_resistor(internal, self.base.nodes[DT], r);
    }

    fn step_finished(&mut self, _st: &mut State) {
        let gnd = self.base.volts[GND];
        let vcc = self.base.volts[VCC];
        self.rail = (gnd, vcc);
        let powered = vcc - gnd > MIN_SUPPLY;
        if !powered && self.hx.powered {
            self.hx.power_off();
        }
        self.hx.powered = powered;
    }

    fn reset(&mut self) {
        self.hx.power_off();
        self.out_current = 0.0;
        self.base.volts.fill(0.0);
    }

    fn pin_device(&mut self) -> Option<&mut dyn PinDevice> {
        Some(self)
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        let hx = &self.hx;
        arr[0] = "HX711 load cell amplifier".to_string();
        arr[1] = format!("weight = {} g", hx.weight);
        arr[2] = format!("channel {}", hx.input.name());
        arr[3] = if !hx.powered {
            "unpowered".to_string()
        } else if hx.down {
            "powered down".to_string()
        } else {
            format!("last data = {} ({})", hx.data, hx.data_input.name())
        };
        arr[4] = format!("reads = {}", hx.reads);
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        let hx = &self.hx;
        match n {
            0 => Some(EditInfo::text("Weight (g)", hx.weight)),
            1 => Some(EditInfo::text("Scale (counts per g)", hx.scale)),
            2 => Some(EditInfo::text("Offset (counts)", hx.offset)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if !ei.value.is_finite() {
            return;
        }
        match n {
            0 => self.hx.weight = ei.value,
            1 => self.hx.scale = ei.value,
            2 => self.hx.offset = ei.value,
            _ => {}
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let body_x = x + BODY_X;
        let body_y = y + TOP;

        for n in 0..POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(d, p, Point { x: body_x, y: p.y });
        }

        // The amplifier board.
        d.set_color(&Color::rgb(30, 110, 60));
        d.fill_rect(body_x, body_y, BOARD_W, H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(body_x, body_y, BOARD_W, H);
        d.set_color(&Color::rgb(30, 30, 30));
        d.fill_rect(body_x + 36, body_y + 20, 28, 36);

        // The load cell: an aluminium bar with its two holes, the four
        // bridge wires running to the board, and the load on its free end.
        let cell_x = body_x + BOARD_W + 16;
        let cell_y = body_y + 44;
        for (i, colour) in [
            Color::rgb(200, 40, 40),
            Color::rgb(30, 30, 30),
            Color::rgb(230, 230, 230),
            Color::rgb(40, 150, 60),
        ]
        .iter()
        .enumerate()
        {
            d.set_color(colour);
            let wy = cell_y + 4 + 4 * i as i32;
            d.draw_line(body_x + BOARD_W, wy, cell_x, wy);
        }
        d.set_color(&Color::rgb(190, 195, 200));
        d.fill_rect(cell_x, cell_y, CELL_W - 20, 20);
        d.set_color(&Color::rgb(120, 120, 125));
        d.fill_oval(cell_x + 34, cell_y + 4, 12, 12);
        d.fill_oval(cell_x + 54, cell_y + 4, 12, 12);
        d.set_color(&Color::rgb(90, 90, 100));
        d.fill_rect(cell_x + CELL_W - 64, cell_y - 26, 40, 26);

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, body_x + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
        d.set_font(9.0, false);
        d.draw_string("HX711", body_x + 34, body_y + 14);
        let text = format!("{} g", self.hx.weight);
        let w = ctx.measure(&text, 9.0, false) as i32;
        d.set_color(&white);
        d.draw_string(&text, cell_x + CELL_W - 44 - w / 2, cell_y - 30);
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

pub const OWNED_TYPES: &[i32] = &[HX711_DUMP_TYPE];
pub const OWNED_CLASSES: &[&str] = &["Hx711Elm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        HX711_DUMP_TYPE => Some(ElmKind::Hx711),
        _ => None,
    }
}

pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    _models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    match name {
        "Hx711Elm" => Some(Box::new(Hx711Elm::new(x1, y1))),
        _ => None,
    }
}

/// Family entry point for [`crate::elm::registry`]. Tokens are only taken
/// once the type code is known to be this family's.
#[allow(clippy::too_many_arguments)] // mirrors the original's argument list
pub fn create_ce(
    tint: i32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    f: i32,
    toks: &mut Tokens,
    _models: &mut ModelStore,
    _grid_size: i32,
) -> Option<Box<dyn Elm>> {
    match tint {
        HX711_DUMP_TYPE => Some(Box::new(Hx711Elm::undump(x1, y1, x2, y2, f, toks)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    /// A 1 MHz clock: a cycle is a microsecond.
    const HZ: u64 = 1_000_000;

    /// A powered chip whose clock started at cycle 0 with SCK low.
    fn chip(weight: f64) -> Hx711 {
        let mut hx = Hx711::new(weight, 420.0, 8000.0);
        hx.powered = true;
        hx.clock(false, 0, HZ);
        hx
    }

    /// Clock out a whole read from `at`, 2 µs a pulse: 24 bits and then
    /// `extra` pulses. Returns the bits read after each rising edge, as the
    /// Arduino core's `shiftIn` reads them, and the cycle after the last.
    fn read(hx: &mut Hx711, at: u64, extra: u32) -> (i32, u64) {
        let mut t = at;
        let mut v = 0i32;
        for i in 0..24 + extra {
            hx.clock(true, t, HZ);
            if i < 24 {
                v = (v << 1) | hx.dout() as i32;
            }
            hx.clock(false, t + 1, HZ);
            t += 2;
        }
        // Sign-extend 24 bits.
        ((v << 8) >> 8, t)
    }

    #[test]
    fn the_first_conversion_is_ready_after_the_settling_time() {
        let mut hx = chip(1000.0);
        assert!(hx.dout(), "not ready yet");
        assert_eq!(hx.next_change(), Some(400_000));
        hx.advance(399_999);
        assert!(hx.dout());
        hx.advance(400_000);
        assert!(!hx.dout(), "DOUT low: data ready");
    }

    #[test]
    fn a_read_shifts_24_bits_msb_first_and_the_25th_pulse_sets_dout_high() {
        // 8000 + 1000 × 420 = 428 000 = 0x0687E0.
        let mut hx = chip(1000.0);
        hx.advance(400_000);
        let (v, end) = read(&mut hx, 400_010, 1);
        assert_eq!(v, 428_000);
        assert!(hx.dout(), "high after the 25th pulse");
        assert_eq!(hx.reads, 1);
        // Stays high until the next conversion, 100 ms after the first.
        hx.advance(end + 1000);
        assert!(hx.dout());
        hx.advance(500_000);
        assert!(!hx.dout());
    }

    #[test]
    fn extra_pulses_choose_the_next_input_and_gain() {
        // 26 pulses: channel B (nothing on it); 27: channel A at gain 64,
        // half the counts; 25: back to gain 128.
        let mut hx = chip(1000.0);
        let mut t = 400_000;
        let mut got = Vec::new();
        for extra in [2, 3, 1, 1] {
            hx.advance(t);
            let (v, _) = read(&mut hx, t + 10, extra);
            got.push(v);
            t += 100_000;
        }
        assert_eq!(got, [428_000, 0, 214_000, 428_000]);
    }

    #[test]
    fn a_negative_reading_comes_out_in_twos_complement() {
        // −25 g: 8000 − 10 500 = −2500 = 0xFFF63C in 24 bits.
        let mut hx = chip(-25.0);
        hx.advance(400_000);
        assert_eq!(hx.data, -2500);
        assert_eq!(read(&mut hx, 400_010, 1).0, -2500);
        // And the code saturates at the 24-bit limits.
        hx.weight = 1e9;
        assert_eq!(hx.code(Input::A128), MAX_CODE);
        hx.weight = -1e9;
        assert_eq!(hx.code(Input::A128), MIN_CODE);
    }

    #[test]
    fn sck_high_over_60_us_powers_down_and_low_again_resets() {
        let mut hx = chip(1000.0);
        let mut t = 400_000;
        hx.advance(t);
        // Ask for channel B, then power down.
        read(&mut hx, t + 10, 2);
        t += 1000;
        hx.clock(true, t, HZ);
        assert_eq!(hx.next_change(), Some(t + 60), "power-down due");
        hx.advance(t + 59);
        assert!(!hx.down);
        hx.advance(t + 60);
        assert!(hx.down && hx.dout());
        // Nothing comes ready while down.
        hx.advance(t + 300_000);
        assert!(hx.dout());
        // Low again: channel A at 128, ready a settling time later.
        let up = t + 300_000;
        hx.clock(false, up, HZ);
        assert!(!hx.down);
        assert_eq!(hx.next_change(), Some(up + 400_000));
        hx.advance(up + 400_000);
        assert_eq!(read(&mut hx, up + 400_010, 1).0, 428_000);
    }

    #[test]
    fn a_short_high_pulse_is_a_clock_not_a_power_down() {
        let mut hx = chip(1000.0);
        hx.advance(400_000);
        hx.clock(true, 400_010, HZ);
        hx.clock(false, 400_069, HZ);
        assert!(!hx.down);
        assert_eq!(hx.pulses, 1);
    }

    #[test]
    fn a_conversion_that_lands_in_a_read_is_lost() {
        // A read that has clocked out a few bits keeps its data when the
        // next conversion comes due; that one is dropped.
        let mut hx = chip(1000.0);
        hx.advance(400_000);
        for t in [400_010, 400_020, 400_030] {
            hx.clock(true, t, HZ);
            hx.clock(false, t + 1, HZ);
        }
        hx.weight = 0.0;
        hx.advance(500_000);
        assert_eq!(hx.data, 428_000);
        assert_eq!(hx.pulses, 3);
    }

    #[test]
    fn unpowered_it_ignores_the_clock() {
        let mut hx = Hx711::new(1000.0, 420.0, 8000.0);
        hx.clock(true, 10, HZ);
        assert_eq!(hx.next_change(), None);
        let e = Hx711Elm::new(0, 0);
        assert_eq!(e.pin_output(0), PinDrive::Released);
    }

    #[test]
    fn it_is_its_own_kind_reached_by_menu_and_file() {
        let e = registry::construct_element("Hx711Elm", 0, 0).expect("constructible");
        assert_eq!(e.kind(), ElmKind::Hx711);
        assert!(registry::is_ported(HX711_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(HX711_DUMP_TYPE),
            Some(ElmKind::Hx711)
        );
        assert!(ALL_KINDS.contains(&ElmKind::Hx711));
        assert!(is_a(ElmKind::Hx711, ElmKind::CircuitElm));
        let line = e.dump();
        let tail = line.splitn(7, ' ').nth(6).unwrap_or("");
        let mut toks = Tokens::new(tail);
        let (x2, y2) = (e.base().x2, e.base().y2);
        let again = create_ce(
            HX711_DUMP_TYPE,
            0,
            0,
            x2,
            y2,
            0,
            &mut toks,
            &mut ModelStore::default(),
            16,
        )
        .expect("reads back");
        assert_eq!(again.dump(), line);
    }
}

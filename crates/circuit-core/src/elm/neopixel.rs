// SPDX-License-Identifier: GPL-2.0-or-later
//! A strip of WS2812 ("NeoPixel") LEDs on one data line.
//!
//! CircuitJS1 has no addressable LEDs; this is an addition for the
//! microcontroller boards, modelled on the Worldsemi WS2812B datasheet, not a
//! port. The data line carries one bit per pulse: a high of about 0.4 µs is a
//! zero, about 0.8 µs a one, each followed by a low that makes the period up
//! to 1.25 µs. Every LED keeps the first 24 bits it sees (green, red, blue,
//! most significant bit first) and passes the rest on, so the n-th 24 bits of
//! a frame are the n-th LED's colour. A low of 50 µs or more ends the frame
//! and every LED shows the colour it kept.
//!
//! Those pulses are far shorter than a timestep, so the strip decodes the
//! cycle-stamped trace a board publishes for its pin ([`crate::pin_trace`]).
//! A data line driven by anything other than a board's pin is not decoded.
//!
//! A bit is taken as a one when its high lasts 0.6 µs or more: halfway
//! between the two nominal widths, and inside the datasheet's tolerance of
//! ±150 ns for both. The colours are drawn, not simulated as light: the strip
//! draws a fixed idle current from its supply and does nothing without one.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_trace::LogicInputs;
use crate::sim::State;

/// Next free after the ESP32-C3 board (231).
pub const WS2812_STRIP_DUMP_TYPE: i32 = 232;
pub const CLASS_NAME: &str = "Ws2812StripElm";

/// A high at least this long is a one: 0.6 µs, as a fraction of a second.
const ONE_HIGH: (u64, u64) = (6, 10_000_000);
/// A low at least this long ends a frame: 50 µs.
const RESET_LOW: (u64, u64) = (1, 20_000);

/// Whether `cycles` of a `hz` clock last at least `num / den` seconds,
/// without leaving integers.
fn at_least(cycles: u64, hz: u64, (num, den): (u64, u64)) -> bool {
    cycles as u128 * den as u128 >= num as u128 * hz as u128
}

/// What a chain of `count` WS2812s makes of the pulses on its data line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ws2812Chain {
    /// When the line last went high, while it is high.
    rose: Option<u64>,
    /// When it last went low.
    fell: u64,
    /// The bits of the frame under way, 24 to a word.
    words: Vec<u32>,
    bits: u32,
    nbits: u8,
    /// Each LED's colour as (red, green, blue), from the last whole frame
    /// that reached it; `None` until one does.
    pixels: Vec<Option<(u8, u8, u8)>>,
    /// Frames latched since power-up.
    pub frames: u64,
}

impl Ws2812Chain {
    pub fn new(count: usize) -> Self {
        Ws2812Chain {
            rose: None,
            fell: 0,
            words: Vec::new(),
            bits: 0,
            nbits: 0,
            pixels: vec![None; count],
            frames: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.pixels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pixels.is_empty()
    }

    /// LED `i`'s colour as (red, green, blue), once a frame has reached it.
    pub fn pixel(&self, i: usize) -> Option<(u8, u8, u8)> {
        self.pixels.get(i).copied().flatten()
    }

    /// The data line went `high` or low at `cycle` of a `hz` clock.
    pub fn edge(&mut self, cycle: u64, high: bool, hz: u64) {
        if high {
            if self.rose.is_none() {
                self.settle(cycle, hz);
                self.rose = Some(cycle);
            }
            return;
        }
        let Some(rose) = self.rose.take() else {
            return;
        };
        self.fell = cycle;
        let one = at_least(cycle.saturating_sub(rose), hz, ONE_HIGH);
        self.bits = self.bits << 1 | one as u32;
        self.nbits += 1;
        if self.nbits == 24 {
            // Bits past the last LED leave through its DOUT; nobody here
            // keeps them.
            if self.words.len() < self.pixels.len() {
                self.words.push(self.bits);
            }
            self.bits = 0;
            self.nbits = 0;
        }
    }

    /// The line has been where it is up to `now`: a low that has lasted a
    /// reset ends the frame, and each LED a whole word reached shows it.
    /// A part word at the end is dropped, as the LED that was taking it
    /// never finishes its 24 bits.
    pub fn settle(&mut self, now: u64, hz: u64) {
        if self.rose.is_some() || (self.words.is_empty() && self.nbits == 0) {
            return;
        }
        if !at_least(now.saturating_sub(self.fell), hz, RESET_LOW) {
            return;
        }
        for (i, &w) in self.words.iter().enumerate() {
            let [_, g, r, b] = w.to_be_bytes();
            self.pixels[i] = Some((r, g, b));
        }
        if !self.words.is_empty() {
            self.frames += 1;
        }
        self.words.clear();
        self.bits = 0;
        self.nbits = 0;
    }

    /// Lose everything: the LEDs are dark without a supply.
    pub fn power_off(&mut self) {
        *self = Ws2812Chain::new(self.pixels.len());
    }
}

/// How an LED looks on screen. The colour is lifted so that the dim values
/// sketches use (a brightness of 20 of 255 is common) still read as a colour;
/// an LED that is off, or has not been set, is dark grey.
pub fn shown_colour(rgb: Option<(u8, u8, u8)>) -> Color {
    match rgb {
        Some((r, g, b)) if (r, g, b) != (0, 0, 0) => {
            let lift = |c: u8| {
                if c == 0 {
                    0
                } else {
                    64 + c as i32 * 191 / 255
                }
            };
            Color::rgb(lift(r), lift(g), lift(b))
        }
        _ => Color::rgb(64, 64, 64),
    }
}

const POSTS: usize = 3;
const DIN: usize = 0;
const VDD: usize = 1;
const GND: usize = 2;
const LABELS: [&str; POSTS] = ["DIN", "5V", "GND"];

const PITCH: i32 = 16;
const BODY_X: i32 = 16;
const BODY_TOP: i32 = -8;
const BODY_H: i32 = 48;
/// Width taken by the pin labels, before the first LED.
const LABEL_W: i32 = 32;
const LED_PITCH: i32 = 20;
const LED_SIZE: i32 = 14;

pub const DEFAULT_COUNT: usize = 8;
/// How many LEDs' colours the info lines list.
const INFO_LEDS: usize = 8;
pub const MAX_COUNT: usize = 64;

/// The strip's idle draw (about 1 mA an LED at 5 V is typical) and the
/// supply below which it does nothing; the WS2812B wants 3.5 V to 5.3 V,
/// but runs from a 3.3 V board's rail in practice.
const R_IDLE_PER_LED: f64 = 5000.0;
const MIN_SUPPLY: f64 = 2.7;
const R_IN: f64 = 1e8;

/// A strip of WS2812 LEDs on DIN, 5V and GND.
pub struct Ws2812StripElm {
    base: Base,
    input: LogicInputs,
    chain: Ws2812Chain,
    powered: bool,
}

impl Ws2812StripElm {
    pub fn new(x: i32, y: i32) -> Self {
        Ws2812StripElm::with_count(x, y, DEFAULT_COUNT)
    }

    fn with_count(x: i32, y: i32, count: usize) -> Self {
        let mut e = Ws2812StripElm {
            base: Base::at(x, y),
            input: LogicInputs::new(1),
            chain: Ws2812Chain::new(count.clamp(1, MAX_COUNT)),
            powered: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let count = toks.next_i32().unwrap_or(DEFAULT_COUNT as i32).max(1) as usize;
        let mut e = Ws2812StripElm::with_count(x1, y1, count);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    /// LED `i`'s colour, once a frame has reached it.
    pub fn pixel(&self, i: usize) -> Option<(u8, u8, u8)> {
        self.chain.pixel(i)
    }

    fn body_w(&self) -> i32 {
        LABEL_W + self.chain.len() as i32 * LED_PITCH + 4
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }
}

impl Elm for Ws2812StripElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Ws2812Strip
    }
    fn dump_type(&self) -> i32 {
        WS2812_STRIP_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.chain.len())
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

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        let w = self.body_w();
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(POSTS - 1);
        self.base.x2 = x + BODY_X + w;
        self.base.y2 = y + (POSTS as i32 - 1) * PITCH;
        self.set_bbox(x, y + BODY_TOP, x + BODY_X + w, y + BODY_TOP + BODY_H);
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        let r = R_IDLE_PER_LED / self.chain.len() as f64;
        st.stamp_resistor(self.base.nodes[VDD], self.base.nodes[GND], r);
        st.stamp_resistor(self.base.nodes[DIN], self.base.nodes[GND], R_IN);
    }

    fn start_iteration(&mut self, st: &mut State) {
        LogicInputs::watch(&mut st.pin_traces, &[self.base.nodes[DIN]]);
    }

    fn step_finished(&mut self, st: &mut State) {
        let gnd = self.base.volts[GND];
        let powered = self.base.volts[VDD] - gnd > MIN_SUPPLY;
        if !powered && self.powered {
            self.chain.power_off();
        }
        self.powered = powered;
        let volts = [self.base.volts[DIN] - gnd];
        let edges = self
            .input
            .step(&mut st.pin_traces, &[self.base.nodes[DIN]], &volts, 1.5);
        let hz = self.input.hz();
        if !powered || hz == 0 {
            return;
        }
        for e in edges {
            if let Some(cycle) = e.cycle {
                self.chain.edge(cycle, e.high, hz);
            }
        }
        if let Some(reached) = self.input.reached() {
            self.chain.settle(reached, hz);
        }
    }

    fn reset(&mut self) {
        self.input = LogicInputs::new(1);
        self.chain.power_off();
        self.powered = false;
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "WS2812 strip".to_string();
        arr[1] = format!("LEDs = {}", self.chain.len());
        arr[2] = format!("frames = {}", self.chain.frames);
        // The first eight colours as RRGGBB, "-" for one no frame reached.
        let shown = self.chain.len().min(INFO_LEDS);
        let colours: Vec<String> = (0..shown)
            .map(|i| match self.chain.pixel(i) {
                Some((r, g, b)) => format!("{r:02x}{g:02x}{b:02x}"),
                None => "-".to_string(),
            })
            .collect();
        arr[3] = format!("LED 0-{}: {}", shown - 1, colours.join(" "));
        if !self.powered {
            arr[4] = "unpowered".to_string();
        }
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        (n == 0).then(|| EditInfo::text("Number of LEDs", self.chain.len() as f64))
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n != 0 || !ei.value.is_finite() {
            return;
        }
        let count = (ei.value.round() as usize).clamp(1, MAX_COUNT);
        if count != self.chain.len() {
            self.chain = Ws2812Chain::new(count);
            self.set_points();
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let w = self.body_w();

        for n in 0..POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(
                d,
                p,
                Point {
                    x: x + BODY_X,
                    y: p.y,
                },
            );
        }

        d.set_color(&Color::rgb(24, 24, 28));
        d.fill_rect(x + BODY_X, y + BODY_TOP, w, BODY_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + BODY_X, y + BODY_TOP, w, BODY_H);

        let top = y + BODY_TOP + (BODY_H - LED_SIZE) / 2;
        for i in 0..self.chain.len() {
            let lx = x + BODY_X + LABEL_W + i as i32 * LED_PITCH;
            let rgb = if self.powered {
                self.chain.pixel(i)
            } else {
                None
            };
            d.set_color(&shown_colour(rgb));
            d.fill_rect(lx, top, LED_SIZE, LED_SIZE);
            d.set_color(&Color::rgb(140, 140, 140));
            d.draw_rect(lx, top, LED_SIZE, LED_SIZE);
        }

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, x + BODY_X + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

pub const OWNED_TYPES: &[i32] = &[WS2812_STRIP_DUMP_TYPE];
pub const OWNED_CLASSES: &[&str] = &[CLASS_NAME];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    (tint == WS2812_STRIP_DUMP_TYPE).then_some(ElmKind::Ws2812Strip)
}

pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    _models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    (name == CLASS_NAME).then(|| Box::new(Ws2812StripElm::new(x1, y1)) as Box<dyn Elm>)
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
    if tint != WS2812_STRIP_DUMP_TYPE {
        return None;
    }
    Some(Box::new(Ws2812StripElm::undump(x1, y1, x2, y2, f, toks)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    /// A 16 MHz clock: 0.4 µs is 6.4 cycles, 0.8 µs 12.8, 1.25 µs 20.
    const HZ: u64 = 16_000_000;

    /// Send `bytes` as bits from `start`, 20 cycles a bit with a 6-cycle
    /// high for a zero and a 13-cycle high for a one (Adafruit's AVR timing
    /// at 16 MHz); returns the cycle after the last bit.
    fn send(chain: &mut Ws2812Chain, start: u64, bytes: &[u8]) -> u64 {
        let mut t = start;
        for &byte in bytes {
            for bit in (0..8).rev() {
                let high = if byte >> bit & 1 != 0 { 13 } else { 6 };
                chain.edge(t, true, HZ);
                chain.edge(t + high, false, HZ);
                t += 20;
            }
        }
        t
    }

    /// 50 µs at 16 MHz.
    const RESET: u64 = 800;

    #[test]
    fn a_frame_sets_each_led_from_its_own_24_bits_in_grb_order() {
        let mut c = Ws2812Chain::new(2);
        // LED 0: G=0x10 R=0x20 B=0x30; LED 1: G=0xFF R=0x00 B=0x81.
        let end = send(&mut c, 100, &[0x10, 0x20, 0x30, 0xFF, 0x00, 0x81]);
        // The last bit is a one: its high ended 7 cycles before its slot.
        let fell = end - 7;
        assert_eq!(c.pixel(0), None, "nothing shows before the reset");
        c.settle(fell + RESET - 1, HZ);
        assert_eq!(c.pixel(0), None, "a low one cycle short is not a reset");
        c.settle(fell + RESET, HZ);
        assert_eq!(c.pixel(0), Some((0x20, 0x10, 0x30)));
        assert_eq!(c.pixel(1), Some((0x00, 0xFF, 0x81)));
        assert_eq!(c.frames, 1);
    }

    #[test]
    fn the_next_rising_edge_after_a_reset_latches_the_frame_first() {
        let mut c = Ws2812Chain::new(1);
        let end = send(&mut c, 0, &[1, 2, 3]);
        // No settle call: the next frame's first edge comes after a reset.
        send(&mut c, end + RESET, &[4, 5, 6]);
        assert_eq!(c.pixel(0), Some((2, 1, 3)));
        assert_eq!(c.frames, 1);
    }

    #[test]
    fn bits_beyond_the_last_led_and_a_part_word_change_nothing() {
        let mut c = Ws2812Chain::new(1);
        let end = send(&mut c, 0, &[9, 8, 7, 1, 2, 3, 4]);
        c.settle(end + RESET, HZ);
        assert_eq!(c.pixel(0), Some((8, 9, 7)), "the rest went on down DOUT");
        // Sixteen bits and a reset: LED 0 never finished a word.
        let end = send(&mut c, end + RESET, &[0xAA]);
        let end = send(&mut c, end, &[0xF0][..]);
        c.settle(end + RESET, HZ);
        assert_eq!(c.pixel(0), Some((8, 9, 7)));
    }

    #[test]
    fn a_frame_shorter_than_the_strip_leaves_the_far_leds_as_they_were() {
        let mut c = Ws2812Chain::new(3);
        let end = send(&mut c, 0, &[1, 1, 1, 2, 2, 2, 3, 3, 3]);
        c.settle(end + RESET, HZ);
        let end = send(&mut c, end + RESET, &[5, 5, 5]);
        c.settle(end + RESET, HZ);
        assert_eq!(c.pixel(0), Some((5, 5, 5)));
        assert_eq!(c.pixel(2), Some((3, 3, 3)));
    }

    #[test]
    fn the_one_threshold_is_0_6_us_on_any_clock() {
        // 160 MHz: 0.6 µs is exactly 96 cycles.
        let mut c = Ws2812Chain::new(1);
        for i in 0..24 {
            let t = i * 200;
            c.edge(t, true, 160_000_000);
            let high = if i < 8 { 96 } else { 95 };
            c.edge(t + high, false, 160_000_000);
        }
        c.settle(24 * 200 + 8000, 160_000_000);
        assert_eq!(c.pixel(0), Some((0x00, 0xFF, 0x00)));
    }

    #[test]
    fn it_is_its_own_kind_reached_by_menu_and_file() {
        let e = registry::construct_element(CLASS_NAME, 0, 0).expect("constructible");
        assert_eq!(e.kind(), ElmKind::Ws2812Strip);
        assert!(registry::is_ported(WS2812_STRIP_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(WS2812_STRIP_DUMP_TYPE),
            Some(ElmKind::Ws2812Strip)
        );
        assert!(ALL_KINDS.contains(&ElmKind::Ws2812Strip));
        assert!(is_a(ElmKind::Ws2812Strip, ElmKind::CircuitElm));
        // 16 + 32 + 8 × 20 + 4 wide, posts 32 apart top to bottom.
        assert_eq!(e.dump(), "232 0 0 212 32 0 8");
        assert_eq!((e.post(2).x, e.post(2).y), (0, 32), "GND");
    }

    #[test]
    fn the_led_count_round_trips_and_is_bounded() {
        let mut toks = Tokens::new("12");
        let e = Ws2812StripElm::undump(0, 0, 0, 0, 0, &mut toks).unwrap();
        assert_eq!(e.chain.len(), 12);
        let mut toks = Tokens::new("1000");
        let e = Ws2812StripElm::undump(0, 0, 0, 0, 0, &mut toks).unwrap();
        assert_eq!(e.chain.len(), MAX_COUNT);
    }
}

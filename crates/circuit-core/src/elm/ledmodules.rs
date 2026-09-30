// SPDX-License-Identifier: GPL-2.0-or-later
//! LED display modules with a driver chip of their own: the TM1637 4-digit
//! seven-segment module.
//!
//! CircuitJS1 has no counterpart; these are original additions written from
//! the drivers' datasheets (Titan Micro TM1637 V2.4) and checked against the
//! libraries sketches use with them. The TM1637 acknowledges every byte by
//! pulling DIO low on the ninth clock, which the library reads a bit delay
//! later, so it is a [`PinDevice`] that answers inside the board's run.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, Elm, ElmKind, NodeRef, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_device::PinDevice;
use crate::pin_trace::PinDrive;
use crate::sim::State;

const PITCH: i32 = 16;
const R_OUT: f64 = 25.0;
const R_OFF: f64 = 1e8;
const R_IN: f64 = 1e8;

// ---------------------------------------------------------------------------
// Seven-segment glass, shared by the modules that have digits
// ---------------------------------------------------------------------------

/// Segment bits as TM1637 and MAX7219 (no-decode) both number them from the
/// least significant: a, b, c, d, e, f, g, then the dot. (The MAX7219 puts
/// the dot at the top; its element maps its bits before drawing.)
const SEG_A: u8 = 1 << 0;
const SEG_B: u8 = 1 << 1;
const SEG_C: u8 = 1 << 2;
const SEG_D: u8 = 1 << 3;
const SEG_E: u8 = 1 << 4;
const SEG_F: u8 = 1 << 5;
const SEG_G: u8 = 1 << 6;

/// The characters a seven-segment pattern commonly spells, for the info
/// panel: the digits and hex letters TM1637Display encodes, the minus sign
/// and a blank.
pub fn segment_char(segments: u8) -> char {
    const TABLE: [(u8, char); 18] = [
        (0x3F, '0'),
        (0x06, '1'),
        (0x5B, '2'),
        (0x4F, '3'),
        (0x66, '4'),
        (0x6D, '5'),
        (0x7D, '6'),
        (0x07, '7'),
        (0x7F, '8'),
        (0x6F, '9'),
        (0x77, 'A'),
        (0x7C, 'b'),
        (0x39, 'C'),
        (0x5E, 'd'),
        (0x79, 'E'),
        (0x71, 'F'),
        (0x40, '-'),
        (0x00, ' '),
    ];
    TABLE
        .iter()
        .find(|&&(s, _)| s == segments & 0x7F)
        .map_or('?', |&(_, c)| c)
}

/// One digit `w` wide and `h` high at (`x`, `y`): the seven segments (bits
/// a..g of `segments`) in `on` where lit and `off` where not.
#[allow(clippy::too_many_arguments)] // one drawing, its inputs spelled out
fn draw_digit(
    d: &mut DisplayList,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    segments: u8,
    on: &Color,
    off: &Color,
) {
    let t = 3; // segment thickness
    let half = h / 2;
    let rects = [
        (SEG_A, x + t, y, w - 2 * t, t),
        (SEG_B, x + w - t, y + t, t, half - t),
        (SEG_C, x + w - t, y + half + 1, t, half - t - 1),
        (SEG_D, x + t, y + h - t, w - 2 * t, t),
        (SEG_E, x, y + half + 1, t, half - t - 1),
        (SEG_F, x, y + t, t, half - t),
        (SEG_G, x + t, y + half - 1, w - 2 * t, t),
    ];
    for (bit, rx, ry, rw, rh) in rects {
        d.set_color(if segments & bit != 0 { on } else { off });
        d.fill_rect(rx, ry, rw, rh);
    }
}

/// The colour of a lit segment at `level` (0..=1) of full brightness.
fn lit_color(level: f64) -> Color {
    let k = 0.35 + 0.65 * level.clamp(0.0, 1.0);
    Color::rgb((255.0 * k) as i32, (40.0 * k) as i32, (30.0 * k) as i32)
}

const UNLIT: Color = Color::rgb(55, 20, 20);

// ---------------------------------------------------------------------------
// TM1637
// ---------------------------------------------------------------------------

/// The TM1637 module's type code.
pub const TM1637_DUMP_TYPE: i32 = 236;

/// The pulse widths display control can set, sixteenths of full on.
pub const TM1637_PULSE: [u8; 8] = [1, 2, 4, 10, 11, 12, 13, 14];

/// The TM1637 as a board's firmware meets it on CLK and DIO.
///
/// A frame starts with DIO falling while CLK is high and stops with DIO
/// rising while CLK is high. Bytes come least significant bit first, taken
/// on CLK's rising edge; on the eighth falling edge the chip pulls DIO low to
/// acknowledge, and lets go on the ninth. The first byte of a frame is a
/// command: data (auto-increment or fixed address), address (C0h..C5h, the
/// data bytes following it in the same frame), or display control (on/off
/// and one of eight pulse widths).
#[derive(Clone, Debug, PartialEq)]
pub struct Tm1637 {
    /// The six display registers; the module shows the first four.
    pub digits: [u8; 6],
    pub display_on: bool,
    /// Index into [`TM1637_PULSE`].
    pub brightness: u8,
    pub powered: bool,
    auto_increment: bool,
    address: u8,
    /// Whether the frame under way takes display data.
    taking_data: bool,
    /// CLK and DIO as the chip sees them: what the rest of the wire does,
    /// and for DIO its own acknowledge too.
    clk: bool,
    dio_heard: bool,
    in_frame: bool,
    first: bool,
    bits: u8,
    count: u8,
    acking: bool,
    /// Bytes acknowledged, for the info panel and tests.
    pub bytes: u32,
}

impl Default for Tm1637 {
    fn default() -> Self {
        Tm1637 {
            digits: [0; 6],
            display_on: false,
            brightness: 0,
            powered: false,
            auto_increment: true,
            address: 0,
            taking_data: false,
            clk: true,
            dio_heard: true,
            in_frame: false,
            first: false,
            bits: 0,
            count: 0,
            acking: false,
            bytes: 0,
        }
    }
}

impl Tm1637 {
    fn dio(&self) -> bool {
        self.dio_heard && !self.acking
    }

    /// The rest of the wire drives CLK (`pin` 0) or DIO (1) to `high`.
    pub fn heard(&mut self, pin: usize, high: bool) {
        if !self.powered {
            return;
        }
        if pin == 0 {
            if high == self.clk {
                return;
            }
            self.clk = high;
            if high {
                if self.in_frame && self.count < 8 {
                    self.bits |= u8::from(self.dio()) << self.count;
                    self.count += 1;
                }
            } else if self.in_frame && self.count == 8 {
                let b = self.bits;
                self.byte(b);
                self.acking = true;
                self.count = 9;
            } else if self.count == 9 {
                self.acking = false;
                self.count = 0;
                self.bits = 0;
            }
        } else {
            let before = self.dio();
            self.dio_heard = high;
            let after = self.dio();
            if before == after || !self.clk {
                return;
            }
            if !after {
                // START
                self.in_frame = true;
                self.first = true;
                self.taking_data = false;
                self.count = 0;
                self.bits = 0;
            } else {
                // STOP
                self.in_frame = false;
                self.acking = false;
                self.count = 0;
            }
        }
    }

    fn byte(&mut self, b: u8) {
        self.bytes += 1;
        if !std::mem::take(&mut self.first) {
            if self.taking_data {
                if let Some(d) = self.digits.get_mut(self.address as usize) {
                    *d = b;
                }
                if self.auto_increment {
                    self.address = (self.address + 1) & 7;
                }
            }
            return;
        }
        match b & 0xC0 {
            // Data command: bit 2 picks a fixed address. Reading the keys
            // (bits 1..0 = 10) is not modelled.
            0x40 => self.auto_increment = b & 0x04 == 0,
            0xC0 => {
                self.address = b & 0x07;
                self.taking_data = true;
            }
            0x80 => {
                self.display_on = b & 0x08 != 0;
                self.brightness = b & 0x07;
            }
            _ => {}
        }
    }

    /// Power came or went; without it the chip forgets everything.
    pub fn set_powered(&mut self, powered: bool) {
        if !powered && self.powered {
            *self = Tm1637::default();
        }
        self.powered = powered;
    }

    /// The four digits as the info panel spells them, with the colon (the
    /// second digit's dot) between the second and third.
    pub fn text(&self) -> String {
        let c = |i: usize| segment_char(self.digits[i]);
        let colon = if self.digits[1] & 0x80 != 0 { ':' } else { ' ' };
        format!("{}{}{colon}{}{}", c(0), c(1), c(2), c(3))
    }
}

const TM_POSTS: usize = 4;
const TM_CLK: usize = 0;
const TM_DIO: usize = 1;
const TM_VCC: usize = 2;
const TM_GND: usize = 3;
/// The pin order on the common module's header.
const TM_LABELS: [&str; TM_POSTS] = ["CLK", "DIO", "VCC", "GND"];
const TM_BODY_X: i32 = 16;
const TM_W: i32 = 160;
const TM_TOP: i32 = -8;
const TM_H: i32 = 64;
/// The module's 10 kΩ pull-ups on CLK and DIO, its load, and the least
/// supply it works on.
const TM_R_PULLUP: f64 = 10_000.0;
const TM_R_SUPPLY: f64 = 250.0;
const TM_MIN_SUPPLY: f64 = 3.0;

/// A TM1637 4-digit module (with the clock colon) on CLK, DIO, VCC and GND.
///
/// Like the DS18B20 module it carries its own pull-ups, and for the same
/// reason reports `PullUp` on a line it lets go: TM1637Display releases the
/// lines by making the pins inputs.
pub struct Tm1637Elm {
    base: Base,
    tm: Tm1637,
    vs: i32,
    out_current: f64,
    gnd: f64,
}

impl Tm1637Elm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = Tm1637Elm {
            base: Base::at(x, y),
            tm: Tm1637::default(),
            vs: -1,
            out_current: 0.0,
            gnd: 0.0,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Option<Self> {
        let mut e = Tm1637Elm::new(x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn chip(&self) -> &Tm1637 {
        &self.tm
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }
}

impl PinDevice for Tm1637Elm {
    fn device_nodes(&self) -> Vec<NodeRef> {
        vec![self.base.nodes[TM_CLK], self.base.nodes[TM_DIO]]
    }

    fn pin_driven(&mut self, pin: usize, drive: PinDrive, _cycle: u64, _hz: u64) {
        self.tm.heard(pin, drive != PinDrive::Low);
    }

    fn pin_output(&self, pin: usize) -> PinDrive {
        match (self.tm.powered, pin == 1 && self.tm.acking) {
            (false, _) => PinDrive::Released,
            (true, true) => PinDrive::Low,
            (true, false) => PinDrive::PullUp,
        }
    }
}

impl Elm for Tm1637Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Tm1637
    }
    fn dump_type(&self) -> i32 {
        TM1637_DUMP_TYPE
    }
    fn dump(&self) -> String {
        self.dump_base()
    }
    fn post_count(&self) -> usize {
        TM_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(TM_POSTS - 1))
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
        self.base.point2 = self.post_point(TM_POSTS - 1);
        self.base.x2 = x + TM_BODY_X + TM_W;
        self.base.y2 = y + (TM_POSTS as i32 - 1) * PITCH;
        self.set_bbox(x, y + TM_TOP, x + TM_BODY_X + TM_W, y + TM_TOP + TM_H);
    }

    fn set_voltage_source(&mut self, _j: usize, vs: i32) {
        self.vs = vs;
    }

    fn set_current(&mut self, vn: i32, c: f64) {
        if vn == self.vs {
            self.out_current = c;
        }
    }

    /// CLK and DIO reach VCC through the module's pull-ups.
    fn connection(&self, n1: usize, n2: usize) -> bool {
        matches!(
            (n1, n2),
            (TM_CLK, TM_VCC) | (TM_VCC, TM_CLK) | (TM_DIO, TM_VCC) | (TM_VCC, TM_DIO)
        )
    }

    fn has_ground_connection(&self, n: usize) -> bool {
        n == TM_DIO
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        let v = &self.base.volts;
        let clk = (v[TM_VCC] - v[TM_CLK]) / TM_R_PULLUP;
        let dio = (v[TM_VCC] - v[TM_DIO]) / TM_R_PULLUP;
        let supply = (v[TM_VCC] - v[TM_GND]) / TM_R_SUPPLY;
        match n {
            TM_CLK => clk,
            TM_DIO => dio + self.out_current,
            TM_VCC => -clk - dio - supply,
            TM_GND => supply,
            _ => 0.0,
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_resistor(n[TM_VCC], n[TM_GND], TM_R_SUPPLY);
        st.stamp_resistor(n[TM_CLK], n[TM_VCC], TM_R_PULLUP);
        st.stamp_resistor(n[TM_DIO], n[TM_VCC], TM_R_PULLUP);
        st.stamp_resistor(n[TM_CLK], n[TM_GND], R_IN);
        if self.vs >= 0 {
            let internal = n[TM_POSTS];
            st.stamp_voltage_source_dynamic(0, internal, self.vs as usize);
            st.stamp_non_linear(internal);
            st.stamp_non_linear(n[TM_DIO]);
        }
    }

    /// The acknowledge: DIO pulled to GND against the pull-up.
    fn do_step(&mut self, st: &mut State) {
        if self.vs < 0 {
            return;
        }
        let r = match self.pin_output(1) {
            PinDrive::Low => R_OUT,
            _ => R_OFF,
        };
        let internal = self.base.nodes[TM_POSTS];
        st.update_voltage_source(0, internal, self.vs as usize, self.gnd);
        st.stamp_resistor(internal, self.base.nodes[TM_DIO], r);
    }

    fn step_finished(&mut self, _st: &mut State) {
        self.gnd = self.base.volts[TM_GND];
        let powered = self.base.volts[TM_VCC] - self.gnd > TM_MIN_SUPPLY;
        self.tm.set_powered(powered);
    }

    fn reset(&mut self) {
        self.tm = Tm1637::default();
        self.out_current = 0.0;
        self.base.volts.fill(0.0);
    }

    fn pin_device(&mut self) -> Option<&mut dyn PinDevice> {
        Some(self)
    }

    /// The six display registers, then display on (1/0) and the pulse-width
    /// index.
    fn display_memory(&self) -> Option<Vec<u8>> {
        let mut m = self.tm.digits.to_vec();
        m.push(u8::from(self.tm.display_on));
        m.push(self.tm.brightness);
        Some(m)
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "TM1637 4-digit display".to_string();
        if !self.tm.powered {
            arr[1] = "unpowered".to_string();
            return;
        }
        arr[1] = format!("[{}]", self.tm.text());
        arr[2] = if self.tm.display_on {
            format!(
                "brightness = {}/16",
                TM1637_PULSE[self.tm.brightness as usize]
            )
        } else {
            "display off".to_string()
        };
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let body_x = x + TM_BODY_X;
        let body_y = y + TM_TOP;

        for n in 0..TM_POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(d, p, Point { x: body_x, y: p.y });
        }
        d.set_color(&Color::rgb(24, 84, 150));
        d.fill_rect(body_x, body_y, TM_W, TM_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(body_x, body_y, TM_W, TM_H);

        // The display: four digits, the colon between the second and third.
        let (gx, gy, gw, gh) = (body_x + 34, body_y + 6, 120, 52);
        d.set_color(&Color::rgb(20, 20, 22));
        d.fill_rect(gx, gy, gw, gh);
        let lit = self.tm.powered && self.tm.display_on;
        let on = lit_color(f64::from(TM1637_PULSE[self.tm.brightness as usize]) / 14.0);
        let off = UNLIT;
        for i in 0..4 {
            let dx = gx + 6 + i as i32 * 28 + if i >= 2 { 8 } else { 0 };
            let segments = if lit { self.tm.digits[i] } else { 0 };
            draw_digit(d, dx, gy + 8, 20, 36, segments, &on, &off);
        }
        let colon = lit && self.tm.digits[1] & 0x80 != 0;
        d.set_color(if colon { &on } else { &off });
        let cx = gx + 6 + 2 * 28 - 1;
        d.fill_rect(cx, gy + 18, 4, 4);
        d.fill_rect(cx, gy + 32, 4, 4);

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in TM_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, body_x + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[TM1637_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["Tm1637Elm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        TM1637_DUMP_TYPE => Some(ElmKind::Tm1637),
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
        "Tm1637Elm" => Some(Box::new(Tm1637Elm::new(x1, y1))),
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
        TM1637_DUMP_TYPE => Some(Box::new(Tm1637Elm::undump(x1, y1, x2, y2, f, toks)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};
    use crate::pin_device::Wiring;

    const HZ: u64 = 16_000_000;

    /// A board on CLK (pin 0, node 10) and DIO (pin 1, node 11) doing what
    /// TM1637Display 1.2.0 does: lines low by making the pin an output,
    /// released by making it an input, 100 µs between changes.
    struct Host<'a> {
        w: Wiring,
        parts: Vec<&'a mut dyn PinDevice>,
        now: u64,
        acks: Vec<bool>,
    }

    impl<'a> Host<'a> {
        fn new(parts: Vec<&'a mut dyn PinDevice>) -> Self {
            let w = Wiring::new(&[10, 11], &parts, |n| n).expect("on the bus");
            let mut h = Host {
                w,
                parts,
                now: 0,
                acks: Vec::new(),
            };
            h.set(0, false);
            h.set(1, false);
            h
        }

        /// Pin `p` pulled low (`low`) or released, then a bit delay.
        fn set(&mut self, p: usize, low: bool) {
            let drive = if low {
                PinDrive::Low
            } else {
                PinDrive::Released
            };
            self.w.board_drove(&mut self.parts, p, drive, self.now, HZ);
            self.w.settle(&mut self.parts, self.now, HZ);
            self.now += 1600;
        }

        fn dio(&self) -> bool {
            self.w.level(&self.parts, 1, false)
        }

        fn start(&mut self) {
            self.set(1, true);
        }

        fn stop(&mut self) {
            self.set(1, true);
            self.set(0, false);
            self.set(1, false);
        }

        fn write(&mut self, b: u8) {
            for i in 0..8 {
                self.set(0, true);
                self.set(1, b & (1 << i) == 0);
                self.set(0, false);
            }
            self.set(0, true);
            self.set(1, false);
            self.set(0, false);
            let ack = !self.dio();
            self.acks.push(ack);
            if ack {
                self.set(1, true);
            }
            self.set(0, true);
        }

        /// TM1637Display::setSegments.
        fn set_segments(&mut self, segments: &[u8], pos: u8, control: u8) {
            self.start();
            self.write(0x40);
            self.stop();
            self.start();
            self.write(0xC0 + pos);
            for &s in segments {
                self.write(s);
            }
            self.stop();
            self.start();
            self.write(0x80 + control);
            self.stop();
        }
    }

    fn module() -> Tm1637Elm {
        let mut e = Tm1637Elm::new(0, 0);
        e.base.nodes = vec![10, 11, 1, 2, 3];
        e.tm.set_powered(true);
        e
    }

    #[test]
    fn every_byte_is_acknowledged_and_lands_in_the_registers() {
        let mut e = module();
        let mut h = Host::new(vec![&mut e]);
        assert!(h.dio(), "the module's pull-up holds DIO high");
        // showNumberDec(1234) at brightness 7: 0x8F.
        h.set_segments(&[0x06, 0x5B, 0x4F, 0x66], 0, 0x0F);
        assert_eq!(h.acks, vec![true; 7]);
        drop(h);
        assert_eq!(e.tm.digits[..4], [0x06, 0x5B, 0x4F, 0x66]);
        assert!(e.tm.display_on);
        assert_eq!(e.tm.brightness, 7);
        assert_eq!(e.tm.text(), "12 34");
        assert_eq!(e.tm.bytes, 7);
    }

    #[test]
    fn fixed_addressing_writes_one_register_and_control_can_turn_it_off() {
        let mut e = module();
        let mut h = Host::new(vec![&mut e]);
        h.set_segments(&[0x3F, 0x3F, 0x3F, 0x3F], 0, 0x0A);
        // Data command 44h: fixed address. Two bytes to C2h land in the
        // same register.
        h.start();
        h.write(0x44);
        h.stop();
        h.start();
        h.write(0xC2);
        h.write(0x06);
        h.write(0x5B);
        h.stop();
        h.start();
        h.write(0x80);
        h.stop();
        drop(h);
        assert_eq!(e.tm.digits[..4], [0x3F, 0x3F, 0x5B, 0x3F]);
        assert!(!e.tm.display_on);
        assert_eq!(e.tm.brightness, 0);
    }

    #[test]
    fn an_unpowered_chip_does_not_acknowledge() {
        let mut e = Tm1637Elm::new(0, 0);
        e.base.nodes = vec![10, 11, 1, 2, 3];
        let mut h = Host::new(vec![&mut e]);
        h.set_segments(&[0x06], 0, 0x0F);
        // With nothing pulling DIO up, it reads low anyway: the library
        // cannot tell. What matters is that nothing was taken in.
        drop(h);
        assert_eq!(e.tm.bytes, 0);
        assert_eq!(e.tm.digits, [0; 6]);
    }

    #[test]
    fn segment_patterns_spell_what_tm1637display_encodes() {
        assert_eq!(segment_char(0x6D | 0x80), '5');
        assert_eq!(segment_char(0x40), '-');
        assert_eq!(segment_char(0x00), ' ');
        assert_eq!(segment_char(0x01), '?');
    }

    #[test]
    fn the_tm1637_is_its_own_kind_and_saves_nothing_but_its_place() {
        let e = registry::construct_element("Tm1637Elm", 0, 0).expect("constructible");
        assert_eq!(e.kind(), ElmKind::Tm1637);
        assert!(registry::is_ported(TM1637_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(TM1637_DUMP_TYPE),
            Some(ElmKind::Tm1637)
        );
        assert!(ALL_KINDS.contains(&ElmKind::Tm1637));
        assert!(is_a(ElmKind::Tm1637, ElmKind::CircuitElm));
        assert_eq!(e.dump(), "236 0 0 176 48 0");
    }
}

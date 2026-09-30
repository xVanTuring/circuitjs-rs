// SPDX-License-Identifier: GPL-2.0-or-later
//! LED display modules with a driver chip of their own: the TM1637 4-digit
//! seven-segment module and the MAX7219 8×8 LED matrix module.
//!
//! CircuitJS1 has no counterpart; these are original additions written from
//! the drivers' datasheets (Titan Micro TM1637 V2.4, Maxim MAX7219/MAX7221)
//! and checked against the libraries sketches use with them. The TM1637
//! acknowledges every byte by pulling DIO low on the ninth clock, which the
//! library reads a bit delay later, so it is a [`PinDevice`] that answers
//! inside the board's run. The MAX7219 only listens: it replays the board's
//! pin traces, as the 74HC595 does.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, Elm, ElmKind, NodeRef, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_device::PinDevice;
use crate::pin_trace::{LogicInputs, OutputTraces, PinDrive};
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
// MAX7219
// ---------------------------------------------------------------------------

/// The MAX7219 matrix module's type code.
pub const MAX7219_DUMP_TYPE: i32 = 237;

/// Code B font (datasheet Table 5) in the no-decode bit order: DP, A, B, C,
/// D, E, F, G from bit 7 down. Codes 0..9, then -, E, H, L, P and blank.
const CODE_B: [u8; 16] = [
    0x7E, 0x30, 0x6D, 0x79, 0x33, 0x5B, 0x5F, 0x70, 0x7F, 0x7B, 0x01, 0x4F, 0x37, 0x0E, 0x67, 0x00,
];

/// The MAX7219: a 16-bit shift register clocked on CLK's rising edge (the
/// first bit in ends up as D15), latched into the register D11..D8 address
/// on LOAD's rising edge, with the bit shifted out of D15 on DOUT from CLK's
/// falling edge — so a chain of them is one long shift register.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Max7219 {
    shift: u16,
    /// Digit registers 0..7: on a matrix module, rows 0..7.
    pub digits: [u8; 8],
    /// Decode mode: bit n puts digit n through the Code B font.
    pub decode: u8,
    /// 0..15: a duty of (2n + 1) / 32.
    pub intensity: u8,
    /// Digits 0..=scan_limit are shown.
    pub scan_limit: u8,
    pub shutdown: bool,
    pub display_test: bool,
    pub dout: bool,
}

impl Default for Max7219 {
    /// Power-up: every control register cleared, shut down.
    fn default() -> Self {
        Max7219 {
            shift: 0,
            digits: [0; 8],
            decode: 0,
            intensity: 0,
            scan_limit: 0,
            shutdown: true,
            display_test: false,
            dout: false,
        }
    }
}

impl Max7219 {
    fn clock_rise(&mut self, din: bool) {
        self.shift = (self.shift << 1) | u16::from(din);
    }

    fn clock_fall(&mut self) {
        self.dout = self.shift & 0x8000 != 0;
    }

    fn load(&mut self) {
        let data = self.shift as u8;
        match (self.shift >> 8) & 0x0F {
            a @ 1..=8 => self.digits[a as usize - 1] = data,
            0x9 => self.decode = data,
            0xA => self.intensity = data & 0x0F,
            0xB => self.scan_limit = data & 0x07,
            0xC => self.shutdown = data & 1 == 0,
            0xF => self.display_test = data & 1 != 0,
            // No-op (0) and the unused addresses.
            _ => {}
        }
    }

    /// What digit `i` shows, in the no-decode bit order.
    pub fn row(&self, i: usize) -> u8 {
        if self.display_test {
            0xFF
        } else if self.shutdown || i > self.scan_limit as usize {
            0
        } else if self.decode & (1 << i) != 0 {
            let d = self.digits[i];
            CODE_B[(d & 0x0F) as usize] | (d & 0x80)
        } else {
            self.digits[i]
        }
    }

    /// Whether the LED at `row`, `col` of a matrix module is lit: LedControl's
    /// setLed puts column 0 in bit 7.
    pub fn led(&self, row: usize, col: usize) -> bool {
        self.row(row) & (0x80 >> col) != 0
    }
}

const MX_POSTS: usize = 6;
const MX_VCC: usize = 0;
const MX_GND: usize = 1;
const MX_DIN: usize = 2;
const MX_CS: usize = 3;
const MX_CLK: usize = 4;
const MX_DOUT: usize = 5;
/// The input header's order on the common module; DOUT is on the output
/// header at the other end.
const MX_LABELS: [&str; MX_POSTS] = ["VCC", "GND", "DIN", "CS", "CLK", "DOUT"];
/// The inputs in replay order: data before the latch before the clock, so
/// data set on the cycle of an edge is in place for it.
const MX_INPUTS: [usize; 3] = [MX_DIN, MX_CS, MX_CLK];
const IN_DIN: usize = 0;
const IN_CS: usize = 1;
const IN_CLK: usize = 2;
const MX_W: i32 = 176;
const MX_TOP: i32 = -16;
const MX_H: i32 = 96;
const MX_R_SUPPLY: f64 = 250.0;
const MX_MIN_SUPPLY: f64 = 4.0;
const DOT: i32 = 10;

/// A MAX7219 8×8 LED matrix module on VCC, GND, DIN, CS and CLK, with DOUT
/// for the next module in a chain.
///
/// It only listens, so it replays the board's pin traces
/// ([`crate::pin_trace`]) like the 74HC595, falling back to voltages for
/// inputs no board drives; and it traces DOUT, one cycle after the falling
/// edge that sets it, so a module wired to it replays the chain in order.
pub struct Max7219Elm {
    base: Base,
    chip: Max7219,
    inputs: LogicInputs,
    levels: [bool; 3],
    outputs: OutputTraces,
    powered: bool,
    rail: (f64, f64),
    vs: i32,
    out_current: f64,
    span_from: u64,
}

impl Max7219Elm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = Max7219Elm {
            base: Base::at(x, y),
            chip: Max7219::default(),
            inputs: LogicInputs::new(MX_INPUTS.len()),
            levels: [false; 3],
            outputs: OutputTraces::new(1),
            powered: false,
            rail: (0.0, 0.0),
            vs: -1,
            out_current: 0.0,
            span_from: 0,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Option<Self> {
        let mut e = Max7219Elm::new(x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn chip(&self) -> &Max7219 {
        &self.chip
    }

    fn post_point(&self, n: usize) -> Point {
        if n == MX_DOUT {
            return Point {
                x: self.base.x + MX_W,
                y: self.base.y + MX_DIN as i32 * PITCH,
            };
        }
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }

    fn dout(&self) -> PinDrive {
        match (self.powered, self.chip.dout) {
            (false, _) => PinDrive::Released,
            (true, true) => PinDrive::High,
            (true, false) => PinDrive::Low,
        }
    }
}

impl Elm for Max7219Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Max7219
    }
    fn dump_type(&self) -> i32 {
        MAX7219_DUMP_TYPE
    }
    fn dump(&self) -> String {
        self.dump_base()
    }
    fn post_count(&self) -> usize {
        MX_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(MX_POSTS - 1))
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
        self.base.point2 = self.post_point(MX_DOUT);
        self.base.x2 = x + MX_W;
        self.base.y2 = y + MX_CLK as i32 * PITCH;
        self.set_bbox(x, y + MX_TOP, x + MX_W, y + MX_TOP + MX_H);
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
        n == MX_DOUT
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        let v = &self.base.volts;
        let supply = (v[MX_VCC] - v[MX_GND]) / MX_R_SUPPLY;
        match n {
            MX_DOUT => self.out_current,
            MX_VCC => -supply,
            MX_GND => supply,
            _ => 0.0,
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_resistor(n[MX_VCC], n[MX_GND], MX_R_SUPPLY);
        for p in MX_INPUTS {
            st.stamp_resistor(n[p], 0, R_IN);
        }
        if self.vs >= 0 {
            let internal = n[MX_POSTS];
            st.stamp_voltage_source_dynamic(0, internal, self.vs as usize);
            st.stamp_non_linear(internal);
            st.stamp_non_linear(n[MX_DOUT]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        if self.vs < 0 {
            return;
        }
        let (gnd, vcc) = self.rail;
        let (v, r) = match self.dout() {
            PinDrive::High => (vcc, R_OUT),
            PinDrive::Low => (gnd, R_OUT),
            _ => (gnd, R_OFF),
        };
        let internal = self.base.nodes[MX_POSTS];
        st.update_voltage_source(0, internal, self.vs as usize, v);
        st.stamp_resistor(internal, self.base.nodes[MX_DOUT], r);
    }

    fn start_iteration(&mut self, st: &mut State) {
        let nodes = MX_INPUTS.map(|p| self.base.nodes[p]);
        LogicInputs::watch(&mut st.pin_traces, &nodes);
        if nodes.iter().any(|&n| st.pin_traces.announced(n)) {
            st.pin_traces.announce(self.base.nodes[MX_DOUT]);
        }
    }

    fn step_finished(&mut self, st: &mut State) {
        let gnd = self.base.volts[MX_GND];
        let vcc = self.base.volts[MX_VCC];
        self.rail = (gnd, vcc);
        let powered = vcc - gnd > MX_MIN_SUPPLY;
        let threshold = if powered { (vcc - gnd) / 2.0 } else { 2.5 };

        let nodes = MX_INPUTS.map(|p| self.base.nodes[p]);
        let volts = MX_INPUTS.map(|p| self.base.volts[p] - gnd);
        let edges = self
            .inputs
            .step(&mut st.pin_traces, &nodes, &volts, threshold);

        if powered != self.powered {
            self.powered = powered;
            if !powered {
                self.chip = Max7219::default();
            }
            let d = self.dout();
            self.outputs.set(0, None, d);
        }
        for e in edges {
            let rising = e.high && !self.levels[e.input];
            let falling = !e.high && self.levels[e.input];
            self.levels[e.input] = e.high;
            if !self.powered {
                continue;
            }
            match e.input {
                IN_CLK if rising => self.chip.clock_rise(self.levels[IN_DIN]),
                IN_CLK if falling => {
                    self.chip.clock_fall();
                    let d = self.dout();
                    // One cycle of propagation delay, as for the 74HC595.
                    self.outputs.set(0, e.cycle.map(|c| c + 1), d);
                }
                IN_CS if rising => self.chip.load(),
                _ => {}
            }
        }

        match self.inputs.reached() {
            Some(to) => {
                let from = self.span_from.min(to);
                self.outputs.publish(
                    &mut st.pin_traces,
                    &[self.base.nodes[MX_DOUT]],
                    from,
                    to,
                    self.inputs.hz(),
                );
                self.span_from = to;
            }
            None => {
                self.outputs.discard();
                self.span_from = 0;
            }
        }
    }

    fn reset(&mut self) {
        self.chip = Max7219::default();
        self.inputs = LogicInputs::new(MX_INPUTS.len());
        self.levels = [false; 3];
        self.outputs = OutputTraces::new(1);
        self.powered = false;
        self.span_from = 0;
        self.out_current = 0.0;
        self.base.volts.fill(0.0);
    }

    /// The eight digit registers, then decode mode, intensity, scan limit,
    /// shut down (1/0) and display test (1/0).
    fn display_memory(&self) -> Option<Vec<u8>> {
        let c = &self.chip;
        let mut m = c.digits.to_vec();
        m.extend([
            c.decode,
            c.intensity,
            c.scan_limit,
            u8::from(c.shutdown),
            u8::from(c.display_test),
        ]);
        Some(m)
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "MAX7219 8x8 LED matrix".to_string();
        if !self.powered {
            arr[1] = "unpowered".to_string();
            return;
        }
        let c = &self.chip;
        arr[1] = if c.display_test {
            "display test".to_string()
        } else if c.shutdown {
            "shut down".to_string()
        } else {
            format!("intensity = {}/15", c.intensity)
        };
        arr[2] = format!("scan limit = {}", c.scan_limit);
        arr[3] = format!("decode = {:08b}", c.decode);
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let body_x = x + PITCH;
        let body_y = y + MX_TOP;
        let body_w = MX_W - 2 * PITCH;

        for n in 0..MX_POSTS {
            let p = self.post_point(n);
            let inner = if n == MX_DOUT {
                p.x - PITCH
            } else {
                p.x + PITCH
            };
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(d, p, Point { x: inner, y: p.y });
        }
        d.set_color(&Color::rgb(24, 84, 150));
        d.fill_rect(body_x, body_y, body_w, MX_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(body_x, body_y, body_w, MX_H);

        // The matrix: row r is digit register r, column 0 its bit 7.
        let (mx, my) = (body_x + 28, body_y + 8);
        d.set_color(&Color::rgb(20, 20, 22));
        d.fill_rect(mx - 2, my - 2, 8 * DOT + 4, 8 * DOT + 4);
        let on = lit_color((2.0 * f64::from(self.chip.intensity) + 1.0) / 31.0);
        let off = UNLIT;
        for row in 0..8 {
            for col in 0..8 {
                let lit = self.powered && self.chip.led(row, col);
                d.set_color(if lit { &on } else { &off });
                d.fill_oval(
                    mx + col as i32 * DOT + 1,
                    my + row as i32 * DOT + 1,
                    DOT - 2,
                    DOT - 2,
                );
            }
        }

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in MX_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            if n == MX_DOUT {
                let w = ctx.measure(label, 8.0, false) as i32;
                d.draw_string(label, p.x - PITCH - 3 - w, p.y + 3);
            } else {
                d.draw_string(label, body_x + 2, p.y + 3);
            }
            crate::elm::draw_post(d, p, &white);
        }
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[TM1637_DUMP_TYPE, MAX7219_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["Tm1637Elm", "Max7219Elm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        TM1637_DUMP_TYPE => Some(ElmKind::Tm1637),
        MAX7219_DUMP_TYPE => Some(ElmKind::Max7219),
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
        "Max7219Elm" => Some(Box::new(Max7219Elm::new(x1, y1))),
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
        MAX7219_DUMP_TYPE => Some(Box::new(Max7219Elm::undump(x1, y1, x2, y2, f, toks)?)),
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

    /// LedControl 1.0.6's spiTransfer, bit for bit, into a chain of chips
    /// sharing CLK and LOAD, the first one's DIN on the board: every chip's
    /// (data, opcode) pair, the far chip's first, each byte MSB first
    /// (shiftOut), then LOAD high. On a shared clock edge each chip takes
    /// the DOUT its neighbour set on the falling edge before.
    fn spi_transfer(chain: &mut [Max7219], addr: usize, opcode: u8, data: u8) {
        let mut bytes = vec![0u8; 2 * chain.len()];
        bytes[2 * addr + 1] = opcode;
        bytes[2 * addr] = data;
        for &b in bytes.iter().rev() {
            for bit in (0..8).rev() {
                let din = b & (1 << bit) != 0;
                // Rising edge: everyone samples what is on its DIN now.
                let ins: Vec<bool> = (0..chain.len())
                    .map(|i| if i == 0 { din } else { chain[i - 1].dout })
                    .collect();
                for (chip, d) in chain.iter_mut().zip(ins) {
                    chip.clock_rise(d);
                }
                for chip in chain.iter_mut() {
                    chip.clock_fall();
                }
            }
        }
        for chip in chain.iter_mut() {
            chip.load();
        }
    }

    #[test]
    fn a_max7219_latches_address_and_data_on_load() {
        let mut chain = [Max7219::default()];
        assert!(chain[0].shutdown, "power-up is shut down");
        spi_transfer(&mut chain, 0, 0x0C, 1); // wake
        spi_transfer(&mut chain, 0, 0x0B, 7); // scan all eight
        spi_transfer(&mut chain, 0, 0x0A, 0x1F); // intensity: four bits
        spi_transfer(&mut chain, 0, 0x01, 0b1010_0101); // digit 0
        spi_transfer(&mut chain, 0, 0x08, 0x01); // digit 7
        let c = &chain[0];
        assert!(!c.shutdown);
        assert_eq!((c.scan_limit, c.intensity), (7, 0x0F));
        assert_eq!(c.digits[0], 0xA5);
        // LedControl's column 0 is bit 7: 1010 0101 lights columns 0, 2, 5, 7.
        let row0: Vec<usize> = (0..8).filter(|&col| c.led(0, col)).collect();
        assert_eq!(row0, [0, 2, 5, 7]);
        assert!(c.led(7, 7) && !c.led(7, 6));
    }

    #[test]
    fn a_chain_of_two_is_one_32_bit_shift_register() {
        let mut chain = [Max7219::default(), Max7219::default()];
        spi_transfer(&mut chain, 1, 0x01, 0x80);
        spi_transfer(&mut chain, 0, 0x01, 0x3C);
        spi_transfer(&mut chain, 1, 0x0A, 3);
        // Each command reached its own chip; the other took a no-op.
        assert_eq!(chain[0].digits[0], 0x3C);
        assert_eq!(chain[1].digits[0], 0x80);
        assert_eq!((chain[0].intensity, chain[1].intensity), (0, 3));
    }

    #[test]
    fn decode_scan_limit_shutdown_and_test_decide_what_a_digit_shows() {
        let mut chain = [Max7219::default()];
        spi_transfer(&mut chain, 0, 0x0C, 1);
        spi_transfer(&mut chain, 0, 0x0B, 2);
        spi_transfer(&mut chain, 0, 0x09, 0x01); // Code B on digit 0 only
        spi_transfer(&mut chain, 0, 0x01, 0x80 | 7); // "7."
        spi_transfer(&mut chain, 0, 0x02, 7);
        spi_transfer(&mut chain, 0, 0x04, 0xFF);
        let c = &chain[0];
        // Code B 7 is segments A, B, C: 0111 0000, with DP from bit 7.
        assert_eq!(c.row(0), 0xF0);
        assert_eq!(c.row(1), 0x07, "no decode: the byte itself");
        assert_eq!(c.row(3), 0, "beyond the scan limit");
        spi_transfer(&mut chain, 0, 0x0F, 1);
        assert_eq!(chain[0].row(5), 0xFF, "display test lights everything");
        spi_transfer(&mut chain, 0, 0x0F, 0);
        spi_transfer(&mut chain, 0, 0x0C, 0);
        assert_eq!(chain[0].row(0), 0, "shut down");
        assert_eq!(chain[0].digits[0], 0x87, "but the registers keep");
    }

    #[test]
    fn the_max7219_is_its_own_kind_and_saves_nothing_but_its_place() {
        let e = registry::construct_element("Max7219Elm", 0, 0).expect("constructible");
        assert_eq!(e.kind(), ElmKind::Max7219);
        assert!(registry::is_ported(MAX7219_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(MAX7219_DUMP_TYPE),
            Some(ElmKind::Max7219)
        );
        assert!(ALL_KINDS.contains(&ElmKind::Max7219));
        assert!(is_a(ElmKind::Max7219, ElmKind::CircuitElm));
        assert_eq!(e.dump(), "237 0 0 176 64 0");
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! OLED display modules on a microcontroller's I²C bus: the SSD1306 in its
//! 128×64 and 128×32 modules.
//!
//! CircuitJS1 has no counterpart. This is an original addition written from
//! the Solomon Systech SSD1306 datasheet (rev 1.1) and checked against the
//! byte stream Adafruit_SSD1306 2.5.17 sends. It reaches the bus through
//! [`crate::i2c`] as the character LCDs in [`crate::elm::display`] do: the
//! module only ever receives, so the transaction-level bus loses nothing.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, Point};
use crate::i2c::I2cEvent;
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::sim::State;

/// The module's type code.
pub const SSD1306_DUMP_TYPE: i32 = 235;

/// GDDRAM: 128 columns by 8 pages of 8 rows, one byte per column and page,
/// the least significant bit the top row of the page.
pub const COLS: usize = 128;
pub const PAGES: usize = 8;
pub const ROWS: usize = PAGES * 8;

/// The two addresses the module's SA0 jumper selects.
pub const ADDR_3C: u8 = 0x3C;
pub const ADDR_3D: u8 = 0x3D;

/// How data writes move the RAM pointer (command 20h).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Addressing {
    Horizontal,
    Vertical,
    Page,
}

/// Where the I²C interface is in a transaction: after the address comes a
/// control byte. Its Co bit clear means every byte after it is of the kind
/// its D/C# bit says (a data stream or a command stream); Co set means only
/// the next byte is, and another control byte follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Interface {
    Control,
    Stream { data: bool },
    One { data: bool },
}

/// The SSD1306 controller: GDDRAM, the command set and the state the panel
/// is scanned from.
#[derive(Clone, Debug)]
pub struct Ssd1306 {
    gram: [[u8; COLS]; PAGES],
    pub display_on: bool,
    pub contrast: u8,
    pub inverse: bool,
    /// Entire display on (A5h): every pixel lit whatever GDDRAM holds.
    pub all_on: bool,
    /// The charge pump (8Dh 14h). A module has no other panel supply, so
    /// without it the panel stays dark.
    pub charge_pump: bool,
    /// A1h: column 127 drives SEG0.
    pub segment_remap: bool,
    /// C8h: COM scan from COM[N-1] down to COM0.
    pub com_reverse: bool,
    pub start_line: u8,
    pub offset: u8,
    /// Multiplex ratio less one: the rows scanned are 0..=mux.
    pub mux: u8,
    pub com_pins: u8,
    pub addressing: Addressing,
    col: u8,
    page: u8,
    col_start: u8,
    col_end: u8,
    page_start: u8,
    page_end: u8,
    /// A command still waiting for its argument bytes; they may come in
    /// later transactions, as Adafruit_SSD1306 sends each one separately.
    command: Vec<u8>,
    interface: Interface,
}

impl Default for Ssd1306 {
    /// The state after reset, from the datasheet's command table.
    fn default() -> Self {
        Ssd1306 {
            gram: [[0; COLS]; PAGES],
            display_on: false,
            contrast: 0x7F,
            inverse: false,
            all_on: false,
            charge_pump: false,
            segment_remap: false,
            com_reverse: false,
            start_line: 0,
            offset: 0,
            mux: 63,
            com_pins: 0x12,
            addressing: Addressing::Page,
            col: 0,
            page: 0,
            col_start: 0,
            col_end: 127,
            page_start: 0,
            page_end: 7,
            command: Vec::new(),
            interface: Interface::Control,
        }
    }
}

/// How many bytes a command takes, its own included.
fn command_len(first: u8) -> usize {
    match first {
        // Contrast, addressing mode, multiplex, offset, COM pins, clock,
        // pre-charge, VCOMH, charge pump.
        0x81 | 0x20 | 0xA8 | 0xD3 | 0xDA | 0xD5 | 0xD9 | 0xDB | 0x8D => 2,
        // Column and page windows, vertical scroll area.
        0x21 | 0x22 | 0xA3 => 3,
        // Horizontal scroll set-up, and the vertical-and-horizontal one.
        0x26 | 0x27 => 7,
        0x29 | 0x2A => 6,
        _ => 1,
    }
}

impl Ssd1306 {
    /// One GDDRAM byte: page `page`, column `col`.
    pub fn gram(&self, page: usize, col: usize) -> u8 {
        self.gram[page][col]
    }

    /// The whole of GDDRAM, page by page.
    pub fn gram_bytes(&self) -> Vec<u8> {
        self.gram.iter().flatten().copied().collect()
    }

    /// The RAM pointer: (page, column).
    pub fn pointer(&self) -> (u8, u8) {
        (self.page, self.col)
    }

    /// A byte of I²C traffic addressed to this controller.
    pub fn bus(&mut self, ev: I2cEvent) {
        match ev {
            I2cEvent::Addressed { .. } | I2cEvent::Stopped => {
                self.interface = Interface::Control;
            }
            I2cEvent::Written(b) => match self.interface {
                Interface::Control => {
                    let data = b & 0x40 != 0;
                    self.interface = if b & 0x80 != 0 {
                        Interface::One { data }
                    } else {
                        Interface::Stream { data }
                    };
                }
                Interface::Stream { data } => self.byte(data, b),
                Interface::One { data } => {
                    self.byte(data, b);
                    self.interface = Interface::Control;
                }
            },
            I2cEvent::Read { .. } => {}
        }
    }

    /// The status byte a read returns: D6 is set while the display is off.
    pub fn status(&self) -> u8 {
        if self.display_on {
            0
        } else {
            0x40
        }
    }

    fn byte(&mut self, data: bool, b: u8) {
        if data {
            self.write_data(b);
        } else {
            self.command.push(b);
            if self.command.len() >= command_len(self.command[0]) {
                let command = std::mem::take(&mut self.command);
                self.execute(&command);
            }
        }
    }

    /// Write one byte at the pointer and move it on.
    pub fn write_data(&mut self, b: u8) {
        self.gram[self.page as usize][self.col as usize] = b;
        match self.addressing {
            Addressing::Horizontal => {
                if self.col >= self.col_end {
                    self.col = self.col_start;
                    self.page = if self.page >= self.page_end {
                        self.page_start
                    } else {
                        self.page + 1
                    };
                } else {
                    self.col += 1;
                }
            }
            Addressing::Vertical => {
                if self.page >= self.page_end {
                    self.page = self.page_start;
                    self.col = if self.col >= self.col_end {
                        self.col_start
                    } else {
                        self.col + 1
                    };
                } else {
                    self.page += 1;
                }
            }
            // The column window (21h) is for the other two modes only; in
            // page mode the pointer walks the whole page and wraps within it.
            Addressing::Page => self.col = (self.col + 1) % COLS as u8,
        }
    }

    fn execute(&mut self, c: &[u8]) {
        let arg = |i: usize| c.get(i).copied().unwrap_or(0);
        match c[0] {
            0x81 => self.contrast = arg(1),
            0xA4 | 0xA5 => self.all_on = c[0] == 0xA5,
            0xA6 | 0xA7 => self.inverse = c[0] == 0xA7,
            0xAE | 0xAF => self.display_on = c[0] == 0xAF,
            0x00..=0x0F => self.col = (self.col & 0x70) | (c[0] & 0x0F),
            0x10..=0x1F => self.col = (self.col & 0x0F) | ((c[0] & 0x07) << 4),
            0x20 => match arg(1) & 3 {
                0 => self.addressing = Addressing::Horizontal,
                1 => self.addressing = Addressing::Vertical,
                2 => self.addressing = Addressing::Page,
                _ => {}
            },
            0x21 => {
                self.col_start = arg(1) & 0x7F;
                self.col_end = arg(2) & 0x7F;
                self.col = self.col_start;
            }
            // Pages are three bits: Adafruit_SSD1306 sends FFh for "the
            // last page" and gets 7.
            0x22 => {
                self.page_start = arg(1) & 7;
                self.page_end = arg(2) & 7;
                self.page = self.page_start;
            }
            0xB0..=0xB7 => self.page = c[0] & 7,
            0x40..=0x7F => self.start_line = c[0] & 0x3F,
            0xA0 | 0xA1 => self.segment_remap = c[0] == 0xA1,
            // Ratios below 16 are invalid and leave the setting alone.
            0xA8 if arg(1) & 0x3F >= 15 => self.mux = arg(1) & 0x3F,
            0xC0 | 0xC8 => self.com_reverse = c[0] == 0xC8,
            0xD3 => self.offset = arg(1) & 0x3F,
            0xDA => self.com_pins = arg(1),
            0x8D => self.charge_pump = arg(1) & 0x04 != 0,
            // Timing, pre-charge, VCOMH, NOP, and scrolling (not modelled).
            _ => {}
        }
    }

    /// Whether the pixel at (`x`, `y`) of a panel `height` rows high is lit,
    /// the module mounted as Adafruit_SSD1306 expects: with A1h and C8h,
    /// GDDRAM column `x`, row `y` is the pixel at (`x`, `y`). Ignores whether
    /// the display is on.
    pub fn pixel(&self, x: usize, y: usize, height: usize) -> bool {
        if x >= COLS || y >= height {
            return false;
        }
        // The panel's row y is wired to COM (height-1-y); COM i shows scan
        // line i counted up or down according to C0h/C8h.
        let com = height - 1 - y;
        let mux = self.mux as usize;
        let line = if self.com_reverse {
            match mux.checked_sub(com) {
                Some(l) => l,
                None => return false,
            }
        } else {
            com
        };
        if line > mux {
            return false;
        }
        let row = (line + self.start_line as usize + self.offset as usize) % ROWS;
        let col = if self.segment_remap { x } else { COLS - 1 - x };
        let on = self.gram[row / 8][col] & (1 << (row % 8)) != 0;
        self.all_on || (on != self.inverse)
    }
}

/// Each row's runs of lit pixels as (x, y, width) in pixels: a full panel is
/// 8192 pixels, and drawing each on its own would cost more than the rest of
/// the circuit put together.
pub fn pixel_runs(oled: &Ssd1306, height: usize) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    for y in 0..height {
        let mut start = None;
        for x in 0..=COLS {
            let on = x < COLS && oled.pixel(x, y, height);
            match (start, on) {
                (None, true) => start = Some(x),
                (Some(s), false) => {
                    out.push((s, y, x - s));
                    start = None;
                }
                _ => {}
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// The module
// ---------------------------------------------------------------------------

const POSTS: usize = 4;
const POST_GND: usize = 0;
const POST_VCC: usize = 1;
const POST_SCL: usize = 2;
const POST_SDA: usize = 3;
/// The pin order printed on the common I²C modules.
const POST_LABELS: [&str; POSTS] = ["GND", "VCC", "SCL", "SDA"];
const PITCH: i32 = 16;
/// Each pixel is two units square.
const DOT: i32 = 2;
const GLASS_X: i32 = 44;
const GLASS_Y: i32 = 12;
/// About 20 mA with a full screen lit, and the least supply the module's
/// regulator works from.
const SUPPLY_R: f64 = 250.0;
const SUPPLY_MIN_V: f64 = 3.0;
const INPUT_R: f64 = 1e8;

/// An SSD1306 OLED module on GND, VCC, SCL and SDA: 128×64, or 128×32.
pub struct Ssd1306Elm {
    base: Base,
    oled: Ssd1306,
    /// 0x3C or 0x3D, as the module's SA0 jumper sets it.
    addr: u8,
    /// 64 or 32 rows.
    height: usize,
    slot: Option<crate::i2c::I2cSeat>,
    powered: bool,
}

impl Ssd1306Elm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with(x, y, ADDR_3C, 64)
    }

    fn with(x: i32, y: i32, addr: u8, height: usize) -> Self {
        let mut e = Ssd1306Elm {
            base: Base::at(x, y),
            oled: Ssd1306::default(),
            addr: if addr == ADDR_3D { ADDR_3D } else { ADDR_3C },
            height: if height == 32 { 32 } else { 64 },
            slot: None,
            powered: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        // The address and the panel's height are all that is saved: GDDRAM is
        // the sketch's to fill.
        let addr = toks.next_i32().unwrap_or(ADDR_3C as i32) as u8;
        let height = toks.next_i32().unwrap_or(64) as usize;
        let mut e = Ssd1306Elm::with(x1, y1, addr, height);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn controller(&self) -> &Ssd1306 {
        &self.oled
    }

    pub fn address(&self) -> u8 {
        self.addr
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// Powered, switched on and with the charge pump running.
    pub fn lit(&self) -> bool {
        self.powered && self.oled.display_on && self.oled.charge_pump
    }

    /// What the panel shows at (`x`, `y`): dark when not lit.
    pub fn pixel(&self, x: usize, y: usize) -> bool {
        self.lit() && self.oled.pixel(x, y, self.height)
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + PITCH + n as i32 * PITCH,
        }
    }

    fn board_w(&self) -> i32 {
        GLASS_X + COLS as i32 * DOT + 12
    }

    fn board_h(&self) -> i32 {
        GLASS_Y + self.height as i32 * DOT + 20
    }
}

impl Elm for Ssd1306Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Ssd1306
    }
    fn dump_type(&self) -> i32 {
        SSD1306_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!("{} {} {}", self.dump_base(), self.addr, self.height)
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
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(POSTS - 1);
        let (w, h) = (self.board_w(), self.board_h());
        self.base.x2 = x + w;
        self.base.y2 = y + h;
        self.set_bbox(x, y, x + w, y + h);
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_resistor(n[POST_VCC], n[POST_GND], SUPPLY_R);
        st.stamp_resistor(n[POST_SDA], 0, INPUT_R);
        st.stamp_resistor(n[POST_SCL], 0, INPUT_R);
    }

    fn start_iteration(&mut self, st: &mut State) {
        self.slot = st.i2c.attach(
            self.base.nodes[POST_SDA],
            self.base.nodes[POST_SCL],
            self.addr,
        );
    }

    fn step_finished(&mut self, st: &mut State) {
        let powered = self.base.volts[POST_VCC] - self.base.volts[POST_GND] > SUPPLY_MIN_V;
        if !powered && self.powered {
            self.oled = Ssd1306::default();
        }
        self.powered = powered;
        let Some(slot) = self.slot else {
            return;
        };
        let traffic = st.i2c.take_inbox(slot);
        if self.powered {
            for ev in traffic {
                self.oled.bus(ev);
            }
        }
        st.i2c.set_readable(slot, [self.oled.status()]);
    }

    fn reset(&mut self) {
        self.oled = Ssd1306::default();
        self.powered = false;
        self.base.volts.fill(0.0);
    }

    /// GDDRAM page by page, then one byte per pixel of the panel as it is
    /// shown (row by row, 1 lit, all 0 when the panel is dark).
    fn display_memory(&self) -> Option<Vec<u8>> {
        let mut out = self.oled.gram_bytes();
        for y in 0..self.height {
            out.extend((0..COLS).map(|x| u8::from(self.pixel(x, y))));
        }
        Some(out)
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = format!("SSD1306 OLED 128x{}", self.height);
        arr[1] = format!("address {:#04x}", self.addr);
        arr[2] = if !self.powered {
            "unpowered".to_string()
        } else if !self.oled.display_on {
            "display off".to_string()
        } else if !self.oled.charge_pump {
            "charge pump off".to_string()
        } else {
            format!("contrast = {}", self.oled.contrast)
        };
        if self.oled.inverse {
            arr[3] = "inverted".to_string();
        }
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => Some(EditInfo::choice(
                "I2C address",
                vec!["0x3C".into(), "0x3D".into()],
                i32::from(self.addr == ADDR_3D),
            )),
            1 => Some(EditInfo::choice(
                "Size",
                vec!["128x64".into(), "128x32".into()],
                i32::from(self.height == 32),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        match n {
            0 => {
                self.addr = if ei.selected() == 1 { ADDR_3D } else { ADDR_3C };
                // The seat is keyed by address, so the old one has to go.
                self.slot = None;
            }
            1 => {
                self.height = if ei.selected() == 1 { 32 } else { 64 };
                self.set_points();
            }
            _ => {}
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let (board_w, board_h) = (self.board_w(), self.board_h());

        d.set_color(&Color::rgb(24, 60, 120));
        d.fill_rect(x + PITCH / 2, y, board_w - PITCH / 2, board_h);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + PITCH / 2, y, board_w - PITCH / 2, board_h);

        // The glass: black, with the lit pixels in the panel's colour,
        // dimmer at lower contrast.
        let (gx, gy) = (x + GLASS_X, y + GLASS_Y);
        let (gw, gh) = (COLS as i32 * DOT, self.height as i32 * DOT);
        d.set_color(&Color::rgb(8, 8, 10));
        d.fill_rect(gx, gy, gw, gh);
        if self.lit() {
            let k = 0.45 + 0.55 * f64::from(self.oled.contrast) / 255.0;
            let c = |v: f64| (v * k).round() as i32;
            d.set_color(&Color::rgb(c(170.0), c(225.0), c(255.0)));
            for (px, py, w) in pixel_runs(&self.oled, self.height) {
                d.fill_rect(
                    gx + px as i32 * DOT,
                    gy + py as i32 * DOT,
                    w as i32 * DOT,
                    DOT,
                );
            }
        }

        d.set_color(&edge);
        for i in 0..POSTS {
            let p = self.post_point(i);
            d.draw_line(p.x, p.y, p.x + PITCH / 2, p.y);
        }
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(9.0, false);
        for (i, label) in POST_LABELS.iter().enumerate() {
            let p = self.post_point(i);
            d.draw_string(label, p.x + PITCH / 2 + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
        let name = format!("SSD1306 128x{}", self.height);
        d.draw_string(&name, gx, y + board_h - 5);
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[SSD1306_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["Ssd1306Elm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        SSD1306_DUMP_TYPE => Some(ElmKind::Ssd1306),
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
        "Ssd1306Elm" => Some(Box::new(Ssd1306Elm::new(x1, y1))),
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
        SSD1306_DUMP_TYPE => Some(Box::new(Ssd1306Elm::undump(x1, y1, x2, y2, f, toks)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    /// One I²C write transaction to the controller.
    fn send(o: &mut Ssd1306, bytes: &[u8]) {
        o.bus(I2cEvent::Addressed {
            addr: ADDR_3C,
            read: false,
            ack: true,
        });
        for &b in bytes {
            o.bus(I2cEvent::Written(b));
        }
        o.bus(I2cEvent::Stopped);
    }

    /// Adafruit_SSD1306's `ssd1306_command1`: one command byte per
    /// transaction, after a 00h control byte.
    fn command1(o: &mut Ssd1306, c: u8) {
        send(o, &[0x00, c]);
    }

    /// Adafruit_SSD1306 2.5.17's `begin()` for a 128×64 panel on the
    /// internal charge pump, byte for byte: three command lists and a run of
    /// single commands.
    fn adafruit_begin(o: &mut Ssd1306) {
        send(o, &[0x00, 0xAE, 0xD5, 0x80, 0xA8]);
        command1(o, 63);
        send(o, &[0x00, 0xD3, 0x00, 0x40, 0x8D]);
        command1(o, 0x14);
        send(o, &[0x00, 0x20, 0x00, 0xA1, 0xC8]);
        for c in [0xDA, 0x12, 0x81, 0xCF, 0xD9, 0xF1] {
            command1(o, c);
        }
        send(o, &[0x00, 0xDB, 0x40, 0xA4, 0xA6, 0x2E, 0xAF]);
    }

    /// Its `display()`: the page and column windows, then the buffer in
    /// transactions of a 40h control byte and 31 data bytes (Wire's 32-byte
    /// buffer).
    fn adafruit_display(o: &mut Ssd1306, buffer: &[u8]) {
        send(o, &[0x00, 0x22, 0x00, 0xFF, 0x21]);
        command1(o, 0);
        command1(o, 127);
        for chunk in buffer.chunks(31) {
            let mut t = vec![0x40];
            t.extend_from_slice(chunk);
            send(o, &t);
        }
    }

    #[test]
    fn the_library_init_sequence_leaves_a_lit_panel_the_right_way_up() {
        let mut o = Ssd1306::default();
        assert!(!o.display_on && !o.charge_pump);
        assert_eq!(o.addressing, Addressing::Page, "the reset default");
        adafruit_begin(&mut o);
        assert!(o.display_on && o.charge_pump);
        assert_eq!(o.addressing, Addressing::Horizontal);
        assert_eq!((o.mux, o.contrast, o.com_pins), (63, 0xCF, 0x12));
        assert!(o.segment_remap && o.com_reverse);
        assert!(!o.inverse && !o.all_on);
        assert!(o.command.is_empty(), "every argument arrived");

        // With A1h and C8h, buffer byte 0 bit 0 is the top-left pixel and
        // byte 1023 bit 7 the bottom-right one.
        let mut buffer = vec![0u8; 1024];
        buffer[0] = 0x01;
        buffer[1023] = 0x80;
        adafruit_display(&mut o, &buffer);
        assert_eq!(o.gram_bytes(), buffer);
        assert!(o.pixel(0, 0, 64));
        assert!(o.pixel(127, 63, 64));
        assert!(!o.pixel(1, 0, 64) && !o.pixel(0, 1, 64));
        // 1024 bytes filled the window exactly; the pointer is back home.
        assert_eq!(o.pointer(), (0, 0));
    }

    #[test]
    fn without_the_remaps_the_image_is_turned_half_a_turn() {
        // The reset defaults A0h and C0h: GDDRAM column 0, row 0 lands at the
        // bottom-right of a panel mounted as the modules are.
        let mut o = Ssd1306::default();
        send(&mut o, &[0x40, 0x01]);
        assert!(o.pixel(127, 63, 64));
        assert!(!o.pixel(0, 0, 64));
        // Mirrored left to right only.
        send(&mut o, &[0x00, 0xC8]);
        assert!(o.pixel(127, 0, 64));
    }

    #[test]
    fn horizontal_and_vertical_addressing_walk_the_window() {
        let mut o = Ssd1306::default();
        // Horizontal, columns 10..=11, pages 2..=3: four bytes fill it and
        // the fifth wraps to the start.
        send(&mut o, &[0x00, 0x20, 0x00, 0x21, 10, 11, 0x22, 2, 3]);
        send(&mut o, &[0x40, 1, 2, 3, 4, 5]);
        assert_eq!(o.gram(2, 10), 5);
        assert_eq!(o.gram(2, 11), 2);
        assert_eq!(o.gram(3, 10), 3);
        assert_eq!(o.gram(3, 11), 4);
        // Vertical: down the pages first, then the next column.
        send(&mut o, &[0x00, 0x20, 0x01, 0x21, 20, 21, 0x22, 5, 6]);
        send(&mut o, &[0x40, 9, 8, 7]);
        assert_eq!((o.gram(5, 20), o.gram(6, 20), o.gram(5, 21)), (9, 8, 7));
    }

    #[test]
    fn page_addressing_takes_the_column_in_two_nibbles_and_wraps_in_the_page() {
        let mut o = Ssd1306::default();
        // Page 3, column 0x7E: low nibble 0Eh, high nibble 17h.
        send(&mut o, &[0x00, 0x20, 0x02, 0xB3, 0x0E, 0x17]);
        send(&mut o, &[0x40, 0xAA, 0xBB, 0xCC]);
        assert_eq!(o.gram(3, 126), 0xAA);
        assert_eq!(o.gram(3, 127), 0xBB);
        assert_eq!(o.gram(3, 0), 0xCC, "wraps within page 3");
        assert_eq!(o.gram(4, 0), 0);
    }

    #[test]
    fn a_control_byte_with_co_set_covers_only_the_next_byte() {
        let mut o = Ssd1306::default();
        // 80h: one command (AFh); C0h: one data byte; 00h: a command stream.
        send(&mut o, &[0x80, 0xAF, 0xC0, 0x5A, 0x00, 0xA7, 0xA5]);
        assert!(o.display_on);
        assert_eq!(o.gram(0, 0), 0x5A);
        assert!(o.inverse && o.all_on);
    }

    #[test]
    fn start_line_invert_and_entire_display_on_change_what_is_shown() {
        let mut o = Ssd1306::default();
        adafruit_begin(&mut o);
        // GDDRAM row 0, column 0.
        send(&mut o, &[0x40, 0x01]);
        // Start line 1: panel row 63 shows GDDRAM row (63 + 1) % 64 = 0.
        send(&mut o, &[0x00, 0x41]);
        assert!(o.pixel(0, 63, 64));
        assert!(!o.pixel(0, 0, 64));
        send(&mut o, &[0x00, 0x40, 0xA7]);
        assert!(!o.pixel(0, 0, 64) && o.pixel(1, 0, 64), "inverted");
        send(&mut o, &[0x00, 0xA5]);
        assert!(o.pixel(0, 0, 64), "all on");
    }

    #[test]
    fn a_32_row_panel_shows_the_first_four_pages() {
        // Adafruit's 128×32 set-up: multiplex 31, the same remaps.
        let mut o = Ssd1306::default();
        send(&mut o, &[0x00, 0xA8, 31, 0xA1, 0xC8, 0x40]);
        send(&mut o, &[0x00, 0xB3]);
        // Page 3, column 0, bit 7: GDDRAM row 31, the bottom row.
        send(&mut o, &[0x40, 0x80]);
        assert!(o.pixel(0, 31, 32));
        // Lines past the multiplex ratio are not scanned: with C8h the scan
        // runs COM31..COM0, which a 64-row panel has along its lower half.
        assert!(!o.pixel(0, 0, 64) && !o.pixel(0, 31, 64));
    }

    #[test]
    fn every_pixel_is_drawn_where_the_controller_puts_it() {
        let mut o = Ssd1306::default();
        adafruit_begin(&mut o);
        // A pattern with runs touching both edges and each other.
        let buffer: Vec<u8> = (0..1024u32).map(|i| (i * 37 % 251) as u8).collect();
        adafruit_display(&mut o, &buffer);
        let mut drawn = vec![vec![false; COLS]; 64];
        for (x, y, w) in pixel_runs(&o, 64) {
            for (px, dot) in drawn[y].iter_mut().enumerate().skip(x).take(w) {
                assert!(!*dot, "({px}, {y}) twice");
                *dot = true;
            }
        }
        for (y, row) in drawn.iter().enumerate() {
            for (x, &dot) in row.iter().enumerate() {
                assert_eq!(dot, o.pixel(x, y, 64), "({x}, {y})");
                // And the controller agrees with the buffer.
                let bit = buffer[(y / 8) * COLS + x] & (1 << (y % 8)) != 0;
                assert_eq!(o.pixel(x, y, 64), bit, "({x}, {y})");
            }
        }
    }

    #[test]
    fn the_oled_keeps_its_address_and_size_in_the_file() {
        let e = registry::construct_element("Ssd1306Elm", 0, 0).expect("constructible");
        assert_eq!(e.kind(), ElmKind::Ssd1306);
        assert!(registry::is_ported(SSD1306_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(SSD1306_DUMP_TYPE),
            Some(ElmKind::Ssd1306)
        );
        assert!(ALL_KINDS.contains(&ElmKind::Ssd1306));
        assert!(is_a(ElmKind::Ssd1306, ElmKind::CircuitElm));
        // 44 + 256 + 12 wide; 12 + 128 + 20 high.
        assert_eq!(e.dump(), "235 0 0 312 160 0 60 64");

        let mut e = Ssd1306Elm::new(0, 0);
        let mut st = State::default();
        let mut a = e.edit_info(0).unwrap();
        a.widget = crate::elm::EditWidget::Choice(vec![], 1);
        e.set_edit_value(0, &a, &mut st);
        let mut h = e.edit_info(1).unwrap();
        h.widget = crate::elm::EditWidget::Choice(vec![], 1);
        e.set_edit_value(1, &h, &mut st);
        assert_eq!(e.dump(), "235 0 0 312 96 0 61 32");
        let mut toks = Tokens::new("61 32");
        let e = Ssd1306Elm::undump(0, 0, 312, 96, 0, &mut toks).unwrap();
        assert_eq!((e.address(), e.height()), (ADDR_3D, 32));
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! Parts a person works by hand: a 4×4 membrane keypad, a rotary encoder
//! module (KY-040) and a PIR motion sensor (HC-SR501) to wave at.
//!
//! CircuitJS1 has neither; these are additions for the microcontroller
//! boards, modelled on the parts sold for them rather than ported. Both are
//! worked by pressing on the canvas ([`Elm::press_at`]), which is not an
//! edit and leaves no undo step.
//!
//! Both answer a board inside a timestep ([`crate::pin_device`]). A keypad
//! is scanned by driving one line low and reading the others at once —
//! within one run of the board's core — so it passes what is driven on one
//! side of a pressed key to the other side as it happens. An encoder turned
//! by hand makes edges a few milliseconds apart, which a board with a long
//! timestep would otherwise see bunched into one step; they are timed on the
//! board's own clock when a board is on its pins, and on the simulation's
//! clock when not.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, NodeRef, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_device::PinDevice;
use crate::pin_trace::PinDrive;
use crate::sim::State;
use crate::units::{get_unit_text, get_voltage_text, OHM_STRING};

/// Next free after the ranges given to the Arduino parts (234–239) and the
/// Pico (240–242).
pub const KEYPAD_DUMP_TYPE: i32 = 243;
pub const ENCODER_DUMP_TYPE: i32 = 244;

const PITCH: i32 = 16;
/// A closed key or switch contact, and an open one.
const R_ON: f64 = 10.0;
const R_OFF: f64 = 1e9;

// ---------------------------------------------------------------------------
// Keypad
// ---------------------------------------------------------------------------

/// Legends of the common 4×4 membrane keypad, by row.
pub const KEYS: [[char; 4]; 4] = [
    ['1', '2', '3', 'A'],
    ['4', '5', '6', 'B'],
    ['7', '8', '9', 'C'],
    ['*', '0', '#', 'D'],
];
const KEYPAD_POSTS: usize = 8;
const KEYPAD_LABELS: [&str; KEYPAD_POSTS] = ["R1", "R2", "R3", "R4", "C1", "C2", "C3", "C4"];
const KEY_SIZE: i32 = 24;
const KEY_PITCH: i32 = 28;
const KEYPAD_BODY_X: i32 = 16;
const KEYPAD_LABEL_W: i32 = 24;
const KEYPAD_TOP: i32 = -8;

/// A 4×4 matrix keypad: rows R1..R4 and columns C1..C4 down its left edge.
/// Pressing a key joins its row to its column.
pub struct KeypadElm {
    base: Base,
    /// The key held down, as (row, column).
    pressed: Option<(usize, usize)>,
    /// What everything else on each pin's net does, as the board last said.
    told: [PinDrive; KEYPAD_POSTS],
    presses: u64,
}

impl KeypadElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = KeypadElm {
            base: Base::at(x, y),
            pressed: None,
            told: [PinDrive::Released; KEYPAD_POSTS],
            presses: 0,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Option<Self> {
        let mut e = KeypadElm::new(x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    /// Hold `key` down, or let go with `None`.
    pub fn set_pressed(&mut self, key: Option<(usize, usize)>) {
        if key.is_some() && key != self.pressed {
            self.presses += 1;
        }
        self.pressed = key;
    }

    pub fn pressed(&self) -> Option<(usize, usize)> {
        self.pressed
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }

    /// The top-left corner of key (`r`, `c`).
    fn key_origin(&self, r: usize, c: usize) -> Point {
        Point {
            x: self.base.x + KEYPAD_BODY_X + KEYPAD_LABEL_W + c as i32 * KEY_PITCH,
            y: self.base.y + KEYPAD_TOP + 4 + r as i32 * KEY_PITCH,
        }
    }

    fn body_w() -> i32 {
        KEYPAD_LABEL_W + 4 * KEY_PITCH + 4
    }

    fn body_h() -> i32 {
        4 * KEY_PITCH + 8
    }

    /// The pin a pressed key joins pin `pin` to.
    fn other_side(&self, pin: usize) -> Option<usize> {
        let (r, c) = self.pressed?;
        match pin {
            p if p == r => Some(4 + c),
            p if p == 4 + c => Some(r),
            _ => None,
        }
    }
}

impl PinDevice for KeypadElm {
    fn device_nodes(&self) -> Vec<NodeRef> {
        self.base.nodes[..KEYPAD_POSTS].to_vec()
    }

    fn pin_driven(&mut self, pin: usize, drive: PinDrive, _cycle: u64, _hz: u64) {
        if let Some(t) = self.told.get_mut(pin) {
            *t = drive;
        }
    }

    /// A pressed key hands each side what drives the other.
    fn pin_output(&self, pin: usize) -> PinDrive {
        match self.other_side(pin) {
            Some(q) => self.told[q],
            None => PinDrive::Released,
        }
    }
}

impl Elm for KeypadElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Keypad
    }
    fn dump_type(&self) -> i32 {
        KEYPAD_DUMP_TYPE
    }
    fn post_count(&self) -> usize {
        KEYPAD_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(KEYPAD_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }
    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(KEYPAD_POSTS - 1);
        self.base.x2 = x + KEYPAD_BODY_X + Self::body_w();
        self.base.y2 = y + (KEYPAD_POSTS as i32 - 1) * PITCH;
        self.set_bbox(
            x,
            y + KEYPAD_TOP,
            x + KEYPAD_BODY_X + Self::body_w(),
            y + KEYPAD_TOP + Self::body_h(),
        );
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        for n in 0..KEYPAD_POSTS {
            st.stamp_non_linear(self.base.nodes[n]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        // Every row meets every column through an open contact, so no pin
        // floats; the pressed key closes.
        for r in 0..4 {
            for c in 0..4 {
                let ohms = if self.pressed == Some((r, c)) {
                    R_ON
                } else {
                    R_OFF
                };
                st.stamp_resistor(self.base.nodes[r], self.base.nodes[4 + c], ohms);
            }
        }
    }

    fn pin_device(&mut self) -> Option<&mut dyn PinDevice> {
        Some(self)
    }

    fn press_at(&mut self, x: i32, y: i32) -> bool {
        for r in 0..4 {
            for c in 0..4 {
                let o = self.key_origin(r, c);
                if (o.x..o.x + KEY_SIZE).contains(&x) && (o.y..o.y + KEY_SIZE).contains(&y) {
                    self.set_pressed(Some((r, c)));
                    return true;
                }
            }
        }
        false
    }

    fn release_press(&mut self) {
        self.set_pressed(None);
    }

    fn reset(&mut self) {
        self.told = [PinDrive::Released; KEYPAD_POSTS];
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "keypad 4x4".to_string();
        arr[1] = match self.pressed {
            Some((r, c)) => format!("key {} held", KEYS[r][c]),
            None => "no key held".to_string(),
        };
        arr[2] = format!("presses = {}", self.presses);
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        for n in 0..KEYPAD_POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(
                d,
                p,
                Point {
                    x: x + KEYPAD_BODY_X,
                    y: p.y,
                },
            );
        }
        d.set_color(&Color::rgb(40, 40, 48));
        d.fill_rect(
            x + KEYPAD_BODY_X,
            y + KEYPAD_TOP,
            Self::body_w(),
            Self::body_h(),
        );
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(
            x + KEYPAD_BODY_X,
            y + KEYPAD_TOP,
            Self::body_w(),
            Self::body_h(),
        );
        d.set_font(12.0, true);
        for (r, row) in KEYS.iter().enumerate() {
            for (c, &key) in row.iter().enumerate() {
                let o = self.key_origin(r, c);
                let down = self.pressed == Some((r, c));
                let face = match (down, c) {
                    (true, _) => Color::rgb(120, 120, 130),
                    (false, 3) => Color::rgb(200, 60, 60),
                    (false, _) => Color::rgb(70, 110, 200),
                };
                d.set_color(&face);
                d.fill_rect(o.x, o.y, KEY_SIZE, KEY_SIZE);
                d.set_color(&Color::rgb(240, 240, 240));
                let s = key.to_string();
                let w = ctx.measure(&s, 12.0, true) as i32;
                d.draw_string(&s, o.x + (KEY_SIZE - w) / 2, o.y + KEY_SIZE / 2 + 4);
            }
        }
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in KEYPAD_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, x + KEYPAD_BODY_X + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
    }
}

// ---------------------------------------------------------------------------
// Rotary encoder
// ---------------------------------------------------------------------------

const ENC_POSTS: usize = 5;
const ENC_CLK: usize = 0;
const ENC_DT: usize = 1;
const ENC_SW: usize = 2;
const ENC_VCC: usize = 3;
const ENC_GND: usize = 4;
const ENC_LABELS: [&str; ENC_POSTS] = ["CLK", "DT", "SW", "+", "GND"];
const ENC_BODY_X: i32 = 16;
const ENC_W: i32 = 96;
const ENC_TOP: i32 = -8;
const ENC_H: i32 = 80;
const KNOB_R: i32 = 24;
/// The module's pull-ups on CLK and DT.
const R_PULLUP: f64 = 10_000.0;

/// Time between the four contact changes of one detent, turned by hand.
pub const EDGE_GAP: f64 = 0.002;

/// Which way a turn goes, as seen from the knob side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Clockwise,
    Counterclockwise,
}

/// What an encoder's contacts do: CLK (A) and DT (B) close to GND in a
/// quadrature cycle for each detent, both open at rest. Clockwise, CLK
/// closes first, so it falls while DT is still high — the direction test
/// the usual sketches make on CLK's falling edge.
#[derive(Clone, Debug, Default)]
pub struct Encoder {
    /// Contacts closed (pin low): CLK, DT, and the push switch.
    pub clk: bool,
    pub dt: bool,
    pub switch: bool,
    /// Turns asked for and not begun yet.
    queued: Vec<Turn>,
    /// Contact changes due, on whichever clock is timing them: (time,
    /// CLK closed, DT closed).
    due: Vec<(u64, bool, bool)>,
    /// Detents turned, clockwise positive.
    pub position: i64,
    /// A board drove one of the pins in its last run.
    served: bool,
}

impl Encoder {
    /// Ask for one detent's turn.
    pub fn turn(&mut self, t: Turn) {
        self.queued.push(t);
    }

    /// Lay the queued turns out from `now`, `gap` apart on a clock where
    /// `gap` is the time between contact changes.
    fn schedule(&mut self, now: u64, gap: u64) {
        let mut t = self.due.last().map_or(now, |d| d.0).max(now);
        for turn in std::mem::take(&mut self.queued) {
            let seq = match turn {
                Turn::Clockwise => [(true, false), (true, true), (false, true), (false, false)],
                Turn::Counterclockwise => {
                    [(false, true), (true, true), (true, false), (false, false)]
                }
            };
            for (clk, dt) in seq {
                t += gap;
                self.due.push((t, clk, dt));
            }
            self.position += match turn {
                Turn::Clockwise => 1,
                Turn::Counterclockwise => -1,
            };
        }
    }

    /// Let the contact changes due by `now` happen.
    fn advance(&mut self, now: u64) {
        while let Some(&(t, clk, dt)) = self.due.first() {
            if t > now {
                break;
            }
            self.clk = clk;
            self.dt = dt;
            self.due.remove(0);
        }
    }

    fn drive(closed: bool) -> PinDrive {
        if closed {
            PinDrive::Low
        } else {
            PinDrive::PullUp
        }
    }
}

/// A KY-040 rotary encoder module: CLK, DT, SW, + and GND down its left
/// edge. CLK and DT have the module's 10 kΩ pull-ups to +; SW closes to GND
/// and needs the board's pull-up. Pressing the left half of the knob turns
/// it a detent counterclockwise, the right half clockwise, the middle pushes
/// it.
pub struct EncoderElm {
    base: Base,
    enc: Encoder,
    /// Contact changes due on the simulation's clock, in nanoseconds.
    sim_clock: bool,
}

impl EncoderElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = EncoderElm {
            base: Base::at(x, y),
            enc: Encoder::default(),
            sim_clock: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Option<Self> {
        let mut e = EncoderElm::new(x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn encoder(&self) -> &Encoder {
        &self.enc
    }

    pub fn turn(&mut self, t: Turn) {
        self.enc.turn(t);
    }

    pub fn set_switch(&mut self, down: bool) {
        self.enc.switch = down;
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }

    fn knob_centre(&self) -> Point {
        Point {
            x: self.base.x + ENC_BODY_X + ENC_W / 2 + 8,
            y: self.base.y + ENC_TOP + ENC_H / 2,
        }
    }
}

impl PinDevice for EncoderElm {
    fn device_nodes(&self) -> Vec<NodeRef> {
        vec![
            self.base.nodes[ENC_CLK],
            self.base.nodes[ENC_DT],
            self.base.nodes[ENC_SW],
        ]
    }

    fn pin_driven(&mut self, _pin: usize, _drive: PinDrive, cycle: u64, hz: u64) {
        // Turns wait for a clock: the first board run to reach the pins
        // times them on the board's cycles.
        self.enc.served = true;
        if self.sim_clock {
            // Changes laid out on the simulation's clock finish there.
            return;
        }
        let gap = (EDGE_GAP * hz as f64).round() as u64;
        self.enc.schedule(cycle, gap.max(1));
    }

    fn next_change(&self) -> Option<u64> {
        if self.sim_clock {
            return None;
        }
        self.enc.due.first().map(|d| d.0)
    }

    fn advance_to(&mut self, cycle: u64) {
        if !self.sim_clock {
            self.enc.advance(cycle);
        }
    }

    fn pin_output(&self, pin: usize) -> PinDrive {
        match pin {
            0 => Encoder::drive(self.enc.clk),
            1 => Encoder::drive(self.enc.dt),
            _ => {
                if self.enc.switch {
                    PinDrive::Low
                } else {
                    PinDrive::Released
                }
            }
        }
    }
}

impl Elm for EncoderElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::RotaryEncoder
    }
    fn dump_type(&self) -> i32 {
        ENCODER_DUMP_TYPE
    }
    fn post_count(&self) -> usize {
        ENC_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(ENC_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }
    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(ENC_POSTS - 1);
        self.base.x2 = x + ENC_BODY_X + ENC_W;
        self.base.y2 = y + (ENC_POSTS as i32 - 1) * PITCH;
        self.set_bbox(x, y + ENC_TOP, x + ENC_BODY_X + ENC_W, y + ENC_TOP + ENC_H);
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_resistor(n[ENC_CLK], n[ENC_VCC], R_PULLUP);
        st.stamp_resistor(n[ENC_DT], n[ENC_VCC], R_PULLUP);
        for p in [ENC_CLK, ENC_DT, ENC_SW] {
            st.stamp_non_linear(n[p]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        for (p, closed) in [
            (ENC_CLK, self.enc.clk),
            (ENC_DT, self.enc.dt),
            (ENC_SW, self.enc.switch),
        ] {
            st.stamp_resistor(n[p], n[ENC_GND], if closed { R_ON } else { R_OFF });
        }
    }

    fn step_finished(&mut self, st: &mut State) {
        // A board that reached the pins in its last run times the turns on
        // its own clock. Otherwise the simulation's clock does, in
        // nanoseconds, until the turns laid out on it are done.
        let served = std::mem::take(&mut self.enc.served);
        let now = (st.t * 1e9) as u64;
        if !self.sim_clock && !served && !self.enc.queued.is_empty() {
            self.sim_clock = true;
            self.enc.schedule(now, (EDGE_GAP * 1e9) as u64);
        }
        if self.sim_clock {
            self.enc.advance(now);
            if self.enc.due.is_empty() {
                self.sim_clock = false;
            }
        }
    }

    fn pin_device(&mut self) -> Option<&mut dyn PinDevice> {
        Some(self)
    }

    fn press_at(&mut self, x: i32, y: i32) -> bool {
        let c = self.knob_centre();
        let (dx, dy) = (x - c.x, y - c.y);
        if dx * dx + dy * dy > KNOB_R * KNOB_R {
            return false;
        }
        match dx {
            d if d < -KNOB_R / 3 => self.enc.turn(Turn::Counterclockwise),
            d if d > KNOB_R / 3 => self.enc.turn(Turn::Clockwise),
            _ => self.enc.switch = true,
        }
        true
    }

    fn release_press(&mut self) {
        self.enc.switch = false;
    }

    fn reset(&mut self) {
        self.enc = Encoder::default();
        self.sim_clock = false;
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "rotary encoder".to_string();
        arr[1] = format!("position = {}", self.enc.position);
        arr[2] = format!(
            "CLK {} DT {}",
            if self.enc.clk { "closed" } else { "open" },
            if self.enc.dt { "closed" } else { "open" }
        );
        if self.enc.switch {
            arr[3] = "pushed".to_string();
        }
    }

    fn edit_info(&self, _n: usize) -> Option<EditInfo> {
        None
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        for n in 0..ENC_POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(
                d,
                p,
                Point {
                    x: x + ENC_BODY_X,
                    y: p.y,
                },
            );
        }
        d.set_color(&Color::rgb(30, 90, 50));
        d.fill_rect(x + ENC_BODY_X, y + ENC_TOP, ENC_W, ENC_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + ENC_BODY_X, y + ENC_TOP, ENC_W, ENC_H);

        // The knob, with a mark that turns 18° a detent (twenty to a turn).
        let c = self.knob_centre();
        let face = if self.enc.switch {
            Color::rgb(120, 120, 120)
        } else {
            Color::rgb(170, 170, 170)
        };
        d.set_color(&face);
        d.fill_oval(c.x - KNOB_R, c.y - KNOB_R, 2 * KNOB_R, 2 * KNOB_R);
        let angle = (self.enc.position.rem_euclid(20) as f64 * 18.0).to_radians();
        let tip = Point {
            x: c.x + ((KNOB_R - 4) as f64 * angle.sin()).round() as i32,
            y: c.y - ((KNOB_R - 4) as f64 * angle.cos()).round() as i32,
        };
        d.set_color(&Color::rgb(30, 30, 30));
        crate::elm::draw_thick_line(d, c, tip);
        d.set_font(10.0, true);
        d.draw_string("<", c.x - KNOB_R + 4, c.y + 4);
        d.draw_string(">", c.x + KNOB_R - 10, c.y + 4);

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in ENC_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, x + ENC_BODY_X + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
    }
}

// ---------------------------------------------------------------------------
// PIR motion sensor
// ---------------------------------------------------------------------------

/// Next free after the I²C sensors (246, 247) and the range left to the
/// second batch of parts (248–252).
pub const PIR_DUMP_TYPE: i32 = 253;

const PIR_POSTS: usize = 3;
const PIR_VCC: usize = 0;
const PIR_OUT: usize = 1;
const PIR_GND: usize = 2;
const PIR_LABELS: [&str; PIR_POSTS] = ["VCC", "OUT", "GND"];
const PIR_BODY_X: i32 = 16;
const PIR_W: i32 = 96;
const PIR_TOP: i32 = -16;
const PIR_H: i32 = 64;
const DOME_R: i32 = 20;
/// The HC-SR501's output: 3.3 V from its own regulator, through a small
/// series resistance; it works from a 4.5–20 V supply.
const PIR_HIGH_V: f64 = 3.3;
const PIR_R_OUT: f64 = 100.0;
const PIR_R_SUPPLY: f64 = 100_000.0;
const PIR_MIN_SUPPLY: f64 = 4.5;

/// An HC-SR501 PIR motion sensor module: VCC, OUT and GND down its left
/// edge. A click on its dome is movement in front of it: OUT goes high for
/// the hold time set in the dialog (the module's delay trimmer). With
/// retriggering on (the module's jumper at H) more movement while it is high
/// starts the hold over; with it off (L) the output falls on time whatever
/// happens. The module's blocking time after it falls and its warm-up are
/// not modelled.
pub struct PirElm {
    base: Base,
    vs: i32,
    out_current: f64,
    /// Seconds OUT stays high after movement.
    hold: f64,
    retrigger: bool,
    /// Movement seen on the canvas and not yet taken in.
    moved: bool,
    /// The simulation time OUT falls at, while it is high.
    high_until: Option<f64>,
    powered: bool,
}

impl PirElm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with(x, y, 2.0, true)
    }

    fn with(x: i32, y: i32, hold: f64, retrigger: bool) -> Self {
        let mut e = PirElm {
            base: Base::at(x, y),
            vs: -1,
            out_current: 0.0,
            hold,
            retrigger,
            moved: false,
            high_until: None,
            powered: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let hold = toks.next_f64().unwrap_or(2.0).max(0.0);
        let retrigger = toks.next_i32().unwrap_or(1) != 0;
        let mut e = PirElm::with(x1, y1, hold, retrigger);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }

    fn dome(&self) -> Point {
        Point {
            x: self.base.x + PIR_BODY_X + PIR_W / 2 + 8,
            y: self.base.y + PIR_TOP + PIR_H / 2,
        }
    }

    fn high(&self) -> bool {
        self.powered && self.high_until.is_some()
    }
}

impl Elm for PirElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Pir
    }
    fn dump_type(&self) -> i32 {
        PIR_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!(
            "{} {} {}",
            self.dump_base(),
            self.hold,
            u8::from(self.retrigger)
        )
    }
    fn post_count(&self) -> usize {
        PIR_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(PIR_POSTS - 1))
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
        self.base.point2 = self.post_point(PIR_POSTS - 1);
        self.base.x2 = x + PIR_BODY_X + PIR_W;
        self.base.y2 = y + (PIR_POSTS as i32 - 1) * PITCH;
        self.set_bbox(x, y + PIR_TOP, x + PIR_BODY_X + PIR_W, y + PIR_TOP + PIR_H);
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
        n == PIR_OUT
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == PIR_OUT {
            -self.out_current
        } else {
            0.0
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_resistor(n[PIR_VCC], n[PIR_GND], PIR_R_SUPPLY);
        if self.vs >= 0 {
            let internal = n[PIR_POSTS];
            st.stamp_voltage_source_dynamic(0, internal, self.vs as usize);
            st.stamp_non_linear(internal);
            st.stamp_non_linear(n[PIR_OUT]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        if self.vs < 0 {
            return;
        }
        let gnd = self.base.volts[PIR_GND];
        let v = if self.high() { gnd + PIR_HIGH_V } else { gnd };
        let internal = self.base.nodes[PIR_POSTS];
        st.update_voltage_source(0, internal, self.vs as usize, v);
        st.stamp_resistor(internal, self.base.nodes[PIR_OUT], PIR_R_OUT);
    }

    fn step_finished(&mut self, st: &mut State) {
        self.powered = self.base.volts[PIR_VCC] - self.base.volts[PIR_GND] > PIR_MIN_SUPPLY;
        let moved = std::mem::take(&mut self.moved) && self.powered;
        if moved && (self.high_until.is_none() || self.retrigger) {
            self.high_until = Some(st.t + self.hold);
        }
        if self.high_until.is_some_and(|t| st.t >= t) || !self.powered {
            self.high_until = None;
        }
    }

    fn press_at(&mut self, x: i32, y: i32) -> bool {
        let c = self.dome();
        let (dx, dy) = (x - c.x, y - c.y);
        if dx * dx + dy * dy > DOME_R * DOME_R {
            return false;
        }
        self.moved = true;
        true
    }

    fn reset(&mut self) {
        self.moved = false;
        self.high_until = None;
        self.powered = false;
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "PIR motion sensor".to_string();
        arr[1] = if self.high() {
            "OUT high: movement".to_string()
        } else {
            "OUT low".to_string()
        };
        arr[2] = format!(
            "hold = {:.2} s, {}",
            self.hold,
            if self.retrigger {
                "retriggering"
            } else {
                "single"
            }
        );
        if !self.powered {
            arr[3] = "unpowered".to_string();
        }
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => Some(EditInfo::text("Hold time (s)", self.hold)),
            1 => Some(EditInfo::choice(
                "After more movement",
                vec!["Hold again (H)".into(), "Fall on time (L)".into()],
                i32::from(!self.retrigger),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        match n {
            0 if ei.value.is_finite() => self.hold = ei.value.clamp(0.0, 300.0),
            1 => self.retrigger = ei.selected() == 0,
            _ => {}
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        for n in 0..PIR_POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(
                d,
                p,
                Point {
                    x: x + PIR_BODY_X,
                    y: p.y,
                },
            );
        }
        d.set_color(&Color::rgb(30, 110, 60));
        d.fill_rect(x + PIR_BODY_X, y + PIR_TOP, PIR_W, PIR_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + PIR_BODY_X, y + PIR_TOP, PIR_W, PIR_H);
        // The Fresnel dome, tinted while the output is high.
        let c = self.dome();
        let dome = if self.high() {
            Color::rgb(255, 220, 150)
        } else {
            Color::rgb(235, 235, 235)
        };
        d.set_color(&dome);
        d.fill_oval(c.x - DOME_R, c.y - DOME_R, 2 * DOME_R, 2 * DOME_R);
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in PIR_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, x + PIR_BODY_X + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
    }
}

// ---------------------------------------------------------------------------
// Two-axis joystick
// ---------------------------------------------------------------------------

/// Next free after the PIR sensor.
pub const JOYSTICK_DUMP_TYPE: i32 = 254;

const JOY_POSTS: usize = 5;
const JOY_GND: usize = 0;
const JOY_VCC: usize = 1;
const JOY_VRX: usize = 2;
const JOY_VRY: usize = 3;
const JOY_SW: usize = 4;
/// The KY-023's header, top to bottom.
const JOY_LABELS: [&str; JOY_POSTS] = ["GND", "+5V", "VRx", "VRy", "SW"];
const JOY_BODY_X: i32 = 16;
const JOY_W: i32 = 96;
const JOY_TOP: i32 = -16;
const JOY_H: i32 = 96;
/// How far the stick's cap travels on the canvas, and the middle it
/// presses in from.
const STICK_TRAVEL: i32 = 28;
const STICK_CENTRE: i32 = 7;
/// Neither end of a potentiometer track is a dead short.
const POT_END_R: f64 = 1.0;

/// A KY-023 style joystick module: two 10 kΩ potentiometers across +5V–GND
/// whose wipers are VRx and VRy, and a push switch from SW to GND (the
/// module has no pull-up, so a sketch uses `INPUT_PULLUP`). Pressing on the
/// stick holds it deflected towards that point — right raises VRx, up
/// raises VRy — and letting go springs it back to the middle; pressing its
/// middle pushes the stick in, closing SW.
pub struct JoystickElm {
    base: Base,
    /// Each potentiometer's whole track.
    resistance: f64,
    /// Where each wiper is along its track, 0 at the GND end, ½ at rest.
    x: f64,
    y: f64,
    pushed: bool,
}

impl JoystickElm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with(x, y, 10_000.0)
    }

    fn with(x: i32, y: i32, resistance: f64) -> Self {
        let mut e = JoystickElm {
            base: Base::at(x, y),
            resistance,
            x: 0.5,
            y: 0.5,
            pushed: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let resistance = toks.next_f64().unwrap_or(10_000.0);
        let resistance = if resistance.is_finite() && resistance > 0.0 {
            resistance
        } else {
            10_000.0
        };
        let mut e = JoystickElm::with(x1, y1, resistance);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }

    fn centre(&self) -> Point {
        Point {
            x: self.base.x + JOY_BODY_X + JOY_W / 2 + 8,
            y: self.base.y + JOY_TOP + JOY_H / 2,
        }
    }

    /// The wipers, 0..1 from the GND end.
    pub fn position(&self) -> (f64, f64) {
        (self.x, self.y)
    }

    pub fn pushed(&self) -> bool {
        self.pushed
    }

    /// The two halves of a track with its wiper at `f`: (to +5V, to GND).
    fn halves(&self, f: f64) -> (f64, f64) {
        (
            (self.resistance * (1.0 - f)).max(POT_END_R),
            (self.resistance * f).max(POT_END_R),
        )
    }
}

impl Elm for JoystickElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Joystick
    }
    fn dump_type(&self) -> i32 {
        JOYSTICK_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.resistance)
    }
    fn post_count(&self) -> usize {
        JOY_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(JOY_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }
    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(JOY_POSTS - 1);
        self.base.x2 = x + JOY_BODY_X + JOY_W;
        self.base.y2 = y + (JOY_POSTS as i32 - 1) * PITCH;
        self.set_bbox(x, y + JOY_TOP, x + JOY_BODY_X + JOY_W, y + JOY_TOP + JOY_H);
    }

    fn connection(&self, n1: usize, n2: usize) -> bool {
        let pot = [JOY_GND, JOY_VCC, JOY_VRX, JOY_VRY];
        pot.contains(&n1) && pot.contains(&n2)
    }

    fn stamp(&mut self, st: &mut State) {
        // The stick moves between steps, so every resistance goes in each
        // step instead of once here.
        for n in 0..JOY_POSTS {
            st.stamp_non_linear(self.base.nodes[n]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        for (wiper, f) in [(JOY_VRX, self.x), (JOY_VRY, self.y)] {
            let (up, down) = self.halves(f);
            st.stamp_resistor(n[JOY_VCC], n[wiper], up);
            st.stamp_resistor(n[wiper], n[JOY_GND], down);
        }
        let sw = if self.pushed { R_ON } else { R_OFF };
        st.stamp_resistor(n[JOY_SW], n[JOY_GND], sw);
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        let v = &self.base.volts;
        let through = |a: usize, b: usize, r: f64| (v[a] - v[b]) / r;
        let (xu, xd) = self.halves(self.x);
        let (yu, yd) = self.halves(self.y);
        let sw = if self.pushed { R_ON } else { R_OFF };
        // Current flowing out of the element into each post's node.
        match n {
            JOY_VCC => -(through(JOY_VCC, JOY_VRX, xu) + through(JOY_VCC, JOY_VRY, yu)),
            JOY_VRX => through(JOY_VCC, JOY_VRX, xu) - through(JOY_VRX, JOY_GND, xd),
            JOY_VRY => through(JOY_VCC, JOY_VRY, yu) - through(JOY_VRY, JOY_GND, yd),
            JOY_SW => -through(JOY_SW, JOY_GND, sw),
            _ => {
                through(JOY_VRX, JOY_GND, xd)
                    + through(JOY_VRY, JOY_GND, yd)
                    + through(JOY_SW, JOY_GND, sw)
            }
        }
    }

    fn press_at(&mut self, x: i32, y: i32) -> bool {
        let c = self.centre();
        let (dx, dy) = (x - c.x, y - c.y);
        let reach = STICK_TRAVEL + 8;
        if dx.abs() > reach || dy.abs() > reach {
            return false;
        }
        if dx.abs() <= STICK_CENTRE && dy.abs() <= STICK_CENTRE {
            self.pushed = true;
            return true;
        }
        let along = |d: i32| (0.5 + d as f64 / (2.0 * STICK_TRAVEL as f64)).clamp(0.0, 1.0);
        self.x = along(dx);
        self.y = along(-dy); // the canvas counts down, the stick up
        true
    }

    fn release_press(&mut self) {
        self.x = 0.5;
        self.y = 0.5;
        self.pushed = false;
    }

    fn reset(&mut self) {
        self.release_press();
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "joystick".to_string();
        let v = &self.base.volts;
        arr[1] = format!("VRx = {}", get_voltage_text(v[JOY_VRX] - v[JOY_GND]));
        arr[2] = format!("VRy = {}", get_voltage_text(v[JOY_VRY] - v[JOY_GND]));
        arr[3] = if self.pushed {
            "SW pressed".to_string()
        } else {
            "SW open".to_string()
        };
        arr[4] = format!("R = {}", get_unit_text(self.resistance, OHM_STRING));
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => Some(EditInfo::text(
                "Potentiometer resistance (Ω)",
                self.resistance,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 && ei.value.is_finite() && ei.value > 0.0 {
            self.resistance = ei.value;
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        for n in 0..JOY_POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(
                d,
                p,
                Point {
                    x: x + JOY_BODY_X,
                    y: p.y,
                },
            );
        }
        d.set_color(&Color::rgb(20, 20, 20));
        d.fill_rect(x + JOY_BODY_X, y + JOY_TOP, JOY_W, JOY_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + JOY_BODY_X, y + JOY_TOP, JOY_W, JOY_H);
        // The base ring, and the cap where the stick points.
        let c = self.centre();
        d.set_color(&Color::rgb(90, 90, 90));
        let ring = STICK_TRAVEL + 6;
        d.fill_oval(c.x - ring, c.y - ring, 2 * ring, 2 * ring);
        let cap = Point {
            x: c.x + ((self.x - 0.5) * 2.0 * STICK_TRAVEL as f64).round() as i32,
            y: c.y - ((self.y - 0.5) * 2.0 * STICK_TRAVEL as f64).round() as i32,
        };
        let cap_colour = if self.pushed {
            Color::rgb(120, 120, 120)
        } else {
            Color::rgb(40, 40, 40)
        };
        d.set_color(&cap_colour);
        let r = 14;
        d.fill_oval(cap.x - r, cap.y - r, 2 * r, 2 * r);
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.arc(
            f64::from(cap.x),
            f64::from(cap.y),
            f64::from(r),
            0.0,
            std::f64::consts::TAU,
        );
        d.set_font(8.0, false);
        for (n, label) in JOY_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, x + JOY_BODY_X + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

pub const OWNED_TYPES: &[i32] = &[
    KEYPAD_DUMP_TYPE,
    ENCODER_DUMP_TYPE,
    PIR_DUMP_TYPE,
    JOYSTICK_DUMP_TYPE,
];
pub const OWNED_CLASSES: &[&str] = &["KeypadElm", "RotaryEncoderElm", "PirElm", "JoystickElm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        KEYPAD_DUMP_TYPE => Some(ElmKind::Keypad),
        ENCODER_DUMP_TYPE => Some(ElmKind::RotaryEncoder),
        PIR_DUMP_TYPE => Some(ElmKind::Pir),
        JOYSTICK_DUMP_TYPE => Some(ElmKind::Joystick),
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
        "KeypadElm" => Some(Box::new(KeypadElm::new(x1, y1))),
        "RotaryEncoderElm" => Some(Box::new(EncoderElm::new(x1, y1))),
        "PirElm" => Some(Box::new(PirElm::new(x1, y1))),
        "JoystickElm" => Some(Box::new(JoystickElm::new(x1, y1))),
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
        KEYPAD_DUMP_TYPE => Some(Box::new(KeypadElm::undump(x1, y1, x2, y2, f, toks)?)),
        ENCODER_DUMP_TYPE => Some(Box::new(EncoderElm::undump(x1, y1, x2, y2, f, toks)?)),
        PIR_DUMP_TYPE => Some(Box::new(PirElm::undump(x1, y1, x2, y2, f, toks)?)),
        JOYSTICK_DUMP_TYPE => Some(Box::new(JoystickElm::undump(x1, y1, x2, y2, f, toks)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    #[test]
    fn a_pressed_key_hands_each_side_what_drives_the_other() {
        let mut k = KeypadElm::new(0, 0);
        // Column C2 driven low, the rows pulled up, as a scan does.
        for r in 0..4 {
            k.pin_driven(r, PinDrive::PullUp, 0, 16_000_000);
        }
        k.pin_driven(5, PinDrive::Low, 0, 16_000_000);
        assert_eq!(k.pin_output(1), PinDrive::Released, "nothing pressed");
        k.set_pressed(Some((1, 1))); // '5'
        assert_eq!(k.pin_output(1), PinDrive::Low, "R2 follows C2");
        assert_eq!(k.pin_output(5), PinDrive::PullUp, "C2 hears R2's pull-up");
        assert_eq!(k.pin_output(0), PinDrive::Released, "R1 is not on the key");
        assert_eq!(k.pin_output(4), PinDrive::Released);
    }

    #[test]
    fn a_press_on_a_key_holds_it_and_a_press_elsewhere_is_not_taken() {
        let mut k = KeypadElm::new(0, 0);
        // Key 'D' (row 3, column 3): x = 16 + 24 + 3·28, y = −8 + 4 + 3·28.
        assert!(k.press_at(124 + 5, 80 + 5));
        assert_eq!(k.pressed(), Some((3, 3)));
        k.release_press();
        assert_eq!(k.pressed(), None);
        assert!(!k.press_at(0, 0), "a post is not a key");
        assert_eq!(k.presses, 1);
    }

    #[test]
    fn a_clockwise_detent_closes_clk_first_and_ends_at_rest() {
        let mut e = Encoder::default();
        e.turn(Turn::Clockwise);
        e.schedule(100, 10);
        let mut seen = Vec::new();
        for t in [110, 120, 130, 140] {
            e.advance(t);
            seen.push((e.clk, e.dt));
        }
        assert_eq!(
            seen,
            [(true, false), (true, true), (false, true), (false, false)]
        );
        assert_eq!(e.position, 1);
    }

    #[test]
    fn turns_queue_up_one_after_another() {
        let mut e = Encoder::default();
        e.turn(Turn::Counterclockwise);
        e.turn(Turn::Counterclockwise);
        e.schedule(0, 5);
        assert_eq!(e.due.len(), 8);
        assert_eq!(e.due[0], (5, false, true), "DT first");
        assert_eq!(e.due[7].0, 40);
        assert_eq!(e.position, -2);
    }

    #[test]
    fn the_knob_turns_by_halves_and_pushes_in_the_middle() {
        let mut e = EncoderElm::new(0, 0);
        let c = e.knob_centre();
        assert!(e.press_at(c.x + 15, c.y));
        assert!(e.press_at(c.x - 15, c.y));
        assert_eq!(e.enc.queued, [Turn::Clockwise, Turn::Counterclockwise]);
        assert!(e.press_at(c.x, c.y));
        assert!(e.enc.switch);
        e.release_press();
        assert!(!e.enc.switch);
        assert!(!e.press_at(c.x + 40, c.y), "outside the knob");
    }

    #[test]
    fn they_are_their_own_kinds_reached_by_menu_and_file() {
        for (class, tint, kind) in [
            ("KeypadElm", KEYPAD_DUMP_TYPE, ElmKind::Keypad),
            (
                "RotaryEncoderElm",
                ENCODER_DUMP_TYPE,
                ElmKind::RotaryEncoder,
            ),
        ] {
            let e = registry::construct_element(class, 0, 0).expect("constructible");
            assert_eq!(e.kind(), kind);
            assert!(registry::is_ported(tint));
            assert_eq!(registry::kind_for_type(tint), Some(kind));
            assert!(ALL_KINDS.contains(&kind));
            assert!(is_a(kind, ElmKind::CircuitElm));
        }
    }
}

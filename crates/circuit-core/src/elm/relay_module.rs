// SPDX-License-Identifier: GPL-2.0-or-later
//! A one-channel relay module, as sold for microcontroller kits: a 5 V relay
//! with its driver transistor, flyback diode, optocoupler and LED on a board,
//! so a logic pin switches a load that has nothing to do with the logic.
//!
//! CircuitJS1's `RelayElm` is the bare relay; this is an addition. The
//! control side is VCC, GND and IN. Most of these boards switch on when IN
//! is pulled low: IN is the cathode end of the optocoupler's LED, which runs
//! from VCC through about 1 kΩ, so a pin driving IN low sinks a few
//! milliamps and a pin left high or open does nothing. The dialog turns that
//! round for the boards that switch on a high IN (with 10 kΩ from IN to
//! GND). While the relay is on, its coil draws 70 Ω from VCC and its LED
//! lights; it needs 3.5 V across VCC–GND to pull in.
//!
//! The contacts are a separate circuit: COM connects to NO while the relay
//! is on and to NC while it is off, 50 mΩ closed and open otherwise. The
//! relay follows its input at the end of each timestep. Not modelled: the
//! operate and release times (about 10 ms and 5 ms), contact bounce, the
//! coil's inductance, and contact ratings.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::sim::State;

/// Next free after the sensor modules.
pub const RELAY_MODULE_DUMP_TYPE: i32 = 259;

const PITCH: i32 = 16;
/// Left edge: the control side.
const VCC: usize = 0;
const GND: usize = 1;
const IN: usize = 2;
/// Right edge: the contacts.
const NO: usize = 3;
const COM: usize = 4;
const NC: usize = 5;
const POSTS: usize = 6;
const LABELS: [&str; POSTS] = ["VCC", "GND", "IN", "NO", "COM", "NC"];
const BODY_X: i32 = 16;
const BODY_W: i32 = 128;
const BODY_TOP: i32 = -16;
const BODY_H: i32 = 64;

/// The optocoupler LED and its resistor, from VCC to IN (active-low), or
/// the pull-down on IN (active-high).
const R_IN_LOW: f64 = 1_000.0;
const R_IN_HIGH: f64 = 10_000.0;
/// The input's switching point, across the optocoupler or IN–GND.
const V_ON: f64 = 2.0;
const R_COIL: f64 = 70.0;
const MIN_SUPPLY: f64 = 3.5;
const R_CLOSED: f64 = 0.05;
const R_OPEN: f64 = 1e9;

pub struct RelayModuleElm {
    base: Base,
    /// The board switches on a low IN (the usual kind), or a high one.
    active_low: bool,
    on: bool,
}

impl RelayModuleElm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with(x, y, true)
    }

    fn with(x: i32, y: i32, active_low: bool) -> Self {
        let mut e = RelayModuleElm {
            base: Base::at(x, y),
            active_low,
            on: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let active_low = toks.next_i32().unwrap_or(1) != 0;
        let mut e = RelayModuleElm::with(x1, y1, active_low);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    fn post_point(&self, n: usize) -> Point {
        if n < NO {
            Point {
                x: self.base.x,
                y: self.base.y + n as i32 * PITCH,
            }
        } else {
            Point {
                x: self.base.x + BODY_X + BODY_W + BODY_X,
                y: self.base.y + (n - NO) as i32 * PITCH,
            }
        }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// The contacts' conductances: COM–NO, COM–NC.
    fn contacts(&self) -> (f64, f64) {
        if self.on {
            (1.0 / R_CLOSED, 1.0 / R_OPEN)
        } else {
            (1.0 / R_OPEN, 1.0 / R_CLOSED)
        }
    }

    fn coil_conductance(&self) -> f64 {
        if self.on {
            1.0 / R_COIL
        } else {
            1.0 / R_OPEN
        }
    }

    /// The input's own resistor: VCC to IN, or IN to GND.
    fn input_ends(&self) -> (usize, usize, f64) {
        if self.active_low {
            (VCC, IN, R_IN_LOW)
        } else {
            (IN, GND, R_IN_HIGH)
        }
    }
}

impl Elm for RelayModuleElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::RelayModule
    }
    fn dump_type(&self) -> i32 {
        RELAY_MODULE_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), u8::from(self.active_low))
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
    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(IN);
        self.base.x2 = x + BODY_X + BODY_W + BODY_X;
        self.base.y2 = y + 2 * PITCH;
        self.set_bbox(
            x,
            y + BODY_TOP,
            x + BODY_X + BODY_W + BODY_X,
            y + BODY_TOP + BODY_H,
        );
    }

    /// The control side and the contacts are two circuits.
    fn connection(&self, n1: usize, n2: usize) -> bool {
        (n1 < NO) == (n2 < NO)
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        let (a, b, r) = self.input_ends();
        st.stamp_resistor(n[a], n[b], r);
        for p in [VCC, GND, NO, COM, NC] {
            st.stamp_non_linear(n[p]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_conductance(n[VCC], n[GND], self.coil_conductance());
        let (g_no, g_nc) = self.contacts();
        st.stamp_conductance(n[COM], n[NO], g_no);
        st.stamp_conductance(n[COM], n[NC], g_nc);
    }

    fn step_finished(&mut self, _st: &mut State) {
        let v = &self.base.volts;
        let powered = v[VCC] - v[GND] > MIN_SUPPLY;
        let driven = if self.active_low {
            v[VCC] - v[IN] > V_ON
        } else {
            v[IN] - v[GND] > V_ON
        };
        self.on = powered && driven;
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        let v = &self.base.volts;
        let coil = (v[VCC] - v[GND]) * self.coil_conductance();
        let (a, b, r) = self.input_ends();
        let input = (v[a] - v[b]) / r;
        let (g_no, g_nc) = self.contacts();
        let to_no = (v[COM] - v[NO]) * g_no;
        let to_nc = (v[COM] - v[NC]) * g_nc;
        // Current flowing out of the element into each post's node.
        let mut out = match n {
            VCC => -coil,
            GND => coil,
            NO => to_no,
            NC => to_nc,
            COM => -(to_no + to_nc),
            _ => 0.0,
        };
        if n == a {
            out -= input;
        }
        if n == b {
            out += input;
        }
        out
    }

    fn reset(&mut self) {
        self.on = false;
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "relay module".to_string();
        arr[1] = if self.on {
            "on: COM–NO".to_string()
        } else {
            "off: COM–NC".to_string()
        };
        arr[2] = format!(
            "switches on a {} IN",
            if self.active_low { "low" } else { "high" }
        );
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => Some(EditInfo::choice(
                "Switches on when IN is",
                vec!["Low (most modules)".into(), "High".into()],
                i32::from(!self.active_low),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 {
            self.active_low = ei.selected() == 0;
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        for n in 0..POSTS {
            let p = self.post_point(n);
            let edge_x = if n < NO {
                x + BODY_X
            } else {
                x + BODY_X + BODY_W
            };
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(d, p, Point { x: edge_x, y: p.y });
        }
        d.set_color(&Color::rgb(20, 60, 130));
        d.fill_rect(x + BODY_X, y + BODY_TOP, BODY_W, BODY_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + BODY_X, y + BODY_TOP, BODY_W, BODY_H);
        // The relay's blue can, and its LED.
        d.set_color(&Color::rgb(40, 110, 210));
        d.fill_rect(x + BODY_X + 36, y + BODY_TOP + 8, 52, 44);
        let led = if self.on {
            Color::rgb(255, 60, 40)
        } else {
            Color::rgb(80, 30, 30)
        };
        d.set_color(&led);
        d.fill_oval(x + BODY_X + 94, y + BODY_TOP + 6, 8, 8);
        // Which contact COM is on, drawn inside the right edge.
        let right = x + BODY_X + BODY_W;
        let com = Point {
            x: right - 12,
            y: y + PITCH,
        };
        let to = if self.on {
            Point { x: right - 2, y }
        } else {
            Point {
                x: right - 2,
                y: y + 2 * PITCH,
            }
        };
        d.set_color(&Color::rgb(240, 240, 240));
        crate::elm::draw_thick_line(d, com, to);
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in LABELS.iter().enumerate() {
            let p = self.post_point(n);
            if n < NO {
                d.draw_string(label, x + BODY_X + 3, p.y + 3);
            } else {
                d.draw_string(label, right - 34, p.y + 3);
            }
            crate::elm::draw_post(d, p, &white);
        }
        d.set_font(8.0, false);
        d.draw_string("RELAY", x + BODY_X + 44, y + BODY_TOP + 34);
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[RELAY_MODULE_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["RelayModuleElm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        RELAY_MODULE_DUMP_TYPE => Some(ElmKind::RelayModule),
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
        "RelayModuleElm" => Some(Box::new(RelayModuleElm::new(x1, y1))),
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
        RELAY_MODULE_DUMP_TYPE => Some(Box::new(RelayModuleElm::undump(x1, y1, x2, y2, f, toks)?)),
        _ => None,
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! A hobby servo: the horn follows the width of the pulses on its signal pin.
//!
//! CircuitJS1 has no servo, so this is an addition modelled on the SG90-class
//! part Arduino sketches drive, not a port. The pulse is what matters: a high
//! pulse every 20 ms or so, whose width sets the angle. That width is a matter
//! of microseconds, far finer than a firmware-centric board's timestep, so
//! when a board drives the pin the servo measures it from the cycle-stamped
//! pin trace ([`crate::pin_trace`]); driven by anything else it measures the
//! pulse between the timesteps the level changed at, which at the default
//! 5 µs is plenty.
//!
//! The width-to-angle mapping is the Arduino `Servo` library's own defaults —
//! 544 µs for 0° and 2400 µs for 180° — so `servo.write(90)` shows 90°. A real
//! servo's range differs from part to part, and it takes a few hundred
//! milliseconds to swing; here the horn is where the last pulse put it.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, Elm, ElmKind, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_trace::LogicInputs;
use crate::sim::State;

/// Next free after the 74HC595 (222).
pub const SERVO_DUMP_TYPE: i32 = 223;

const POSTS: usize = 3;
const PWM: usize = 0;
const VPLUS: usize = 1;
const GND: usize = 2;
const LABELS: [&str; POSTS] = ["PWM", "V+", "GND"];

const PITCH: i32 = 16;
const BODY_X: i32 = 16;
const BODY_W: i32 = 96;
const BODY_TOP: i32 = -16;
const BODY_H: i32 = 64;

/// The Arduino `Servo` library's defaults (`MIN_PULSE_WIDTH`,
/// `MAX_PULSE_WIDTH`), in seconds.
pub const MIN_PULSE: f64 = 544e-6;
pub const MAX_PULSE: f64 = 2400e-6;
/// Pulses outside this are not servo pulses (a pin left high, a stray
/// glitch) and are ignored.
const SANE_PULSE: (f64, f64) = (300e-6, 3000e-6);

/// What the servo draws idling, and the supply it needs to move.
const R_SUPPLY: f64 = 1000.0;
const MIN_SUPPLY: f64 = 3.0;
const R_IN: f64 = 1e8;

/// The angle a pulse of `width` seconds commands.
pub fn angle_for(width: f64) -> f64 {
    ((width - MIN_PULSE) / (MAX_PULSE - MIN_PULSE) * 180.0).clamp(0.0, 180.0)
}

/// A pulse edge's time, in whichever clock it was seen by: a trace's cycle
/// count, or the simulation's time at the end of a step. Widths are only
/// taken between two edges on the same clock.
#[derive(Clone, Copy, Debug, PartialEq)]
enum EdgeTime {
    Firmware(f64),
    Sim(f64),
}

/// A hobby servo on PWM, V+ and GND.
pub struct ServoElm {
    base: Base,
    input: LogicInputs,
    rose: Option<EdgeTime>,
    angle: f64,
    last_width: Option<f64>,
    powered: bool,
}

impl ServoElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = ServoElm {
            base: Base::at(x, y),
            input: LogicInputs::new(1),
            rose: None,
            angle: 90.0,
            last_width: None,
            powered: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Option<Self> {
        let mut e = ServoElm::new(x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn angle(&self) -> f64 {
        self.angle
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }
}

impl Elm for ServoElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Servo
    }
    fn dump_type(&self) -> i32 {
        SERVO_DUMP_TYPE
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
        self.base.x2 = x + BODY_X + BODY_W;
        self.base.y2 = y + (POSTS as i32 - 1) * PITCH;
        self.set_bbox(x, y + BODY_TOP, x + BODY_X + BODY_W, y + BODY_TOP + BODY_H);
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        st.stamp_resistor(self.base.nodes[VPLUS], self.base.nodes[GND], R_SUPPLY);
        st.stamp_resistor(self.base.nodes[PWM], self.base.nodes[GND], R_IN);
    }

    fn start_iteration(&mut self, st: &mut State) {
        LogicInputs::watch(&mut st.pin_traces, &[self.base.nodes[PWM]]);
    }

    fn step_finished(&mut self, st: &mut State) {
        let gnd = self.base.volts[GND];
        self.powered = self.base.volts[VPLUS] - gnd > MIN_SUPPLY;
        let volts = [self.base.volts[PWM] - gnd];
        let edges = self
            .input
            .step(&mut st.pin_traces, &[self.base.nodes[PWM]], &volts, 2.5);
        let hz = self.input.hz();
        for e in edges {
            let at = match e.cycle {
                Some(c) if hz > 0 => EdgeTime::Firmware(c as f64 / hz as f64),
                _ => EdgeTime::Sim(st.t),
            };
            if e.high {
                self.rose = Some(at);
                continue;
            }
            let width = match (self.rose.take(), at) {
                (Some(EdgeTime::Firmware(a)), EdgeTime::Firmware(b)) => b - a,
                (Some(EdgeTime::Sim(a)), EdgeTime::Sim(b)) => b - a,
                _ => continue,
            };
            if !(SANE_PULSE.0..=SANE_PULSE.1).contains(&width) {
                continue;
            }
            self.last_width = Some(width);
            if self.powered {
                self.angle = angle_for(width);
            }
        }
    }

    fn reset(&mut self) {
        self.input = LogicInputs::new(1);
        self.rose = None;
        self.angle = 90.0;
        self.last_width = None;
        self.powered = false;
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "servo".to_string();
        arr[1] = format!("angle = {:.1}°", self.angle);
        arr[2] = match self.last_width {
            Some(w) => format!("pulse = {:.3} ms", w * 1e3),
            None => "no pulses".to_string(),
        };
        if !self.powered {
            arr[3] = "unpowered".to_string();
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);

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

        d.set_color(&Color::rgb(60, 60, 70));
        d.fill_rect(x + BODY_X, y + BODY_TOP, BODY_W, BODY_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + BODY_X, y + BODY_TOP, BODY_W, BODY_H);

        // The horn: 90° points up, 0° left, 180° right.
        let (cx, cy) = (x + BODY_X + BODY_W / 2 + 12, y + BODY_TOP + BODY_H / 2);
        let theta = (180.0 - self.angle).to_radians();
        let reach = 26.0;
        let tip = Point {
            x: cx + (reach * theta.cos()).round() as i32,
            y: cy - (reach * theta.sin()).round() as i32,
        };
        d.set_color(&Color::rgb(240, 240, 240));
        d.fill_oval(cx - 8, cy - 8, 16, 16);
        crate::elm::draw_thick_line(d, Point { x: cx, y: cy }, tip);
        d.fill_oval(tip.x - 4, tip.y - 4, 8, 8);

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, x + BODY_X + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
        // The angle in the bottom-right corner: the horn only sweeps the upper
        // half, and the pin labels run down the left.
        d.set_font(9.0, false);
        let text = format!("{:.0}°", self.angle);
        let w = ctx.measure(&text, 9.0, false) as i32;
        d.draw_string(
            &text,
            x + BODY_X + BODY_W - 4 - w,
            y + BODY_TOP + BODY_H - 4,
        );
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

pub const OWNED_TYPES: &[i32] = &[SERVO_DUMP_TYPE];
pub const OWNED_CLASSES: &[&str] = &["ServoElm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    (tint == SERVO_DUMP_TYPE).then_some(ElmKind::Servo)
}

pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    _models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    (name == "ServoElm").then(|| Box::new(ServoElm::new(x1, y1)) as Box<dyn Elm>)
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
    if tint != SERVO_DUMP_TYPE {
        return None;
    }
    Some(Box::new(ServoElm::undump(x1, y1, x2, y2, f, toks)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    #[test]
    fn the_angle_is_the_servo_librarys_mapping_of_the_width() {
        assert_eq!(angle_for(544e-6), 0.0);
        assert_eq!(angle_for(2400e-6), 180.0);
        // `Servo::write(90)` is `map(90, 0, 180, 544, 2400)` = 1472 µs.
        assert!((angle_for(1472e-6) - 90.0).abs() < 1e-9);
        assert_eq!(angle_for(100e-6), 0.0, "clamped");
    }

    #[test]
    fn it_is_its_own_kind_reached_by_menu_and_file() {
        let e = registry::construct_element("ServoElm", 0, 0).expect("constructible");
        assert_eq!(e.kind(), ElmKind::Servo);
        assert!(registry::is_ported(SERVO_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(SERVO_DUMP_TYPE),
            Some(ElmKind::Servo)
        );
        assert!(ALL_KINDS.contains(&ElmKind::Servo));
        assert!(is_a(ElmKind::Servo, ElmKind::CircuitElm));
        assert_eq!(e.dump(), "223 0 0 112 32 0");
        assert_eq!((e.post(2).x, e.post(2).y), (0, 32), "GND");
    }
}

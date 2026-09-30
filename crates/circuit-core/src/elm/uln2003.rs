// SPDX-License-Identifier: GPL-2.0-or-later
//! A 28BYJ-48 geared unipolar stepper motor on its ULN2003 driver board, the
//! pair nearly every Arduino kit ships.
//!
//! CircuitJS1 has no stepper motors, so this is an addition, not a port. The
//! board takes four logic inputs, IN1..IN4; each one high lets the ULN2003
//! sink the current of one of the motor's four phases from the supply, and
//! lights that phase's LED on the board. The phases sit a quarter of an
//! electrical turn apart in the order IN1, IN2, IN3, IN4, so IN1 against IN3
//! and IN2 against IN4 act as the two coils of [`crate::elm::stepper`]'s
//! motor, and its [`Rotor`] follows the field the same way: one phase at a
//! time is a full step, two neighbouring phases the half step between. The
//! gearbox makes that 4096 half steps (2048 full steps) a turn of the shaft,
//! the figure sketches for this motor use.
//!
//! As with the bipolar motor, the rotor turns by the order the phases are
//! energised in, not by torque: no inertia, no load, no missed steps. The
//! inputs are replayed from the board's pin traces ([`crate::pin_trace`]),
//! since a sketch may move several steps inside one timestep; driven by
//! anything else they are read as voltages at the end of each step. Each
//! energised phase is a 50 Ω load across the supply (the 5 V motor's
//! winding; the Darlington's saturation drop is not modelled), and below
//! 4 V the motor does not turn.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::stepper::{field, Rotor};
use crate::elm::{Base, Elm, ElmKind, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_trace::LogicInputs;
use crate::sim::State;

/// Next free after the L298N.
pub const ULN2003_STEPPER_DUMP_TYPE: i32 = 256;

const PITCH: i32 = 16;
const IN1: usize = 0;
const VPLUS: usize = 4;
const GND: usize = 5;
const POSTS: usize = 6;
const LABELS: [&str; POSTS] = ["IN1", "IN2", "IN3", "IN4", "+", "-"];
const BOARD_X: i32 = 16;
const BOARD_W: i32 = 64;
const BODY_TOP: i32 = -24;
const BODY_H: i32 = 128;
const MOTOR_X: i32 = BOARD_X + BOARD_W + 8;
const MOTOR_D: i32 = 104;

/// One phase's winding.
const R_PHASE: f64 = 50.0;
/// A phase that is off, and an input's own load.
const R_OFF: f64 = 1e9;
const R_IN: f64 = 10_000.0;
/// The ULN2003 turns a channel on from about 2 V at its input.
const V_ON: f64 = 2.0;
const MIN_SUPPLY: f64 = 4.0;
/// Half steps a turn of the output shaft.
pub const HALF_STEPS_PER_TURN: i64 = 4096;

/// The field the energised phases pull the rotor towards.
fn phase_field(on: &[bool; 4]) -> Option<u8> {
    let pol = |p: bool, m: bool| i8::from(p) - i8::from(m);
    field(pol(on[0], on[2]), pol(on[1], on[3]))
}

pub struct Uln2003StepperElm {
    base: Base,
    inputs: LogicInputs,
    /// IN1..IN4 as last replayed.
    on: [bool; 4],
    rotor: Rotor,
    powered: bool,
}

impl Uln2003StepperElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = Uln2003StepperElm {
            base: Base::at(x, y),
            inputs: LogicInputs::new(4),
            on: [false; 4],
            rotor: Rotor::default(),
            powered: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Option<Self> {
        let mut e = Uln2003StepperElm::new(x1, y1);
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

    /// Half steps the shaft has turned, clockwise positive.
    pub fn half_steps(&self) -> i64 {
        self.rotor.half_steps
    }

    /// The shaft's angle, in degrees clockwise from where it started.
    pub fn angle(&self) -> f64 {
        self.rotor.half_steps.rem_euclid(HALF_STEPS_PER_TURN) as f64 * 360.0
            / HALF_STEPS_PER_TURN as f64
    }

    fn phase_conductance(&self, k: usize) -> f64 {
        if self.on[k] {
            1.0 / R_PHASE
        } else {
            1.0 / R_OFF
        }
    }
}

impl Elm for Uln2003StepperElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Uln2003Stepper
    }
    fn dump_type(&self) -> i32 {
        ULN2003_STEPPER_DUMP_TYPE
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
        self.base.point2 = self.post_point(POSTS - 1);
        self.base.x2 = x + MOTOR_X + MOTOR_D;
        self.base.y2 = y + (POSTS as i32 - 1) * PITCH;
        self.set_bbox(
            x,
            y + BODY_TOP,
            x + MOTOR_X + MOTOR_D,
            y + BODY_TOP + BODY_H,
        );
    }

    fn connection(&self, n1: usize, n2: usize) -> bool {
        // The supply's two posts are joined through the windings; the inputs
        // only through their loads to GND.
        let power = |n: usize| n >= VPLUS;
        power(n1) && power(n2)
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        for k in 0..4 {
            st.stamp_resistor(n[IN1 + k], n[GND], R_IN);
        }
        st.stamp_non_linear(n[VPLUS]);
        st.stamp_non_linear(n[GND]);
    }

    fn do_step(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        let g: f64 = (0..4).map(|k| self.phase_conductance(k)).sum();
        st.stamp_conductance(n[VPLUS], n[GND], g);
    }

    fn start_iteration(&mut self, st: &mut State) {
        LogicInputs::watch(&mut st.pin_traces, &self.base.nodes[..4]);
    }

    fn step_finished(&mut self, st: &mut State) {
        let v = &self.base.volts;
        self.powered = v[VPLUS] - v[GND] > MIN_SUPPLY;
        let volts: Vec<f64> = (0..4).map(|k| v[IN1 + k] - v[GND]).collect();
        let edges = self
            .inputs
            .step(&mut st.pin_traces, &self.base.nodes[..4], &volts, V_ON);
        // Inputs that change on the same cycle change together (a sketch
        // writing a whole port), so the rotor never feels a field between.
        let mut i = 0;
        while i < edges.len() {
            let cycle = edges[i].cycle;
            while i < edges.len() && edges[i].cycle == cycle {
                self.on[edges[i].input] = edges[i].high;
                i += 1;
            }
            if self.powered {
                self.rotor.pull(phase_field(&self.on));
            }
        }
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        let v = &self.base.volts;
        let g: f64 = (0..4).map(|k| self.phase_conductance(k)).sum();
        let supply = (v[VPLUS] - v[GND]) * g;
        let leak = |k: usize| (v[IN1 + k] - v[GND]) / R_IN;
        match n {
            VPLUS => -supply,
            GND => supply + (0..4).map(leak).sum::<f64>(),
            k => -leak(k),
        }
    }

    fn reset(&mut self) {
        self.inputs = LogicInputs::new(4);
        self.on = [false; 4];
        self.rotor = Rotor::default();
        self.powered = false;
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "28BYJ-48 stepper + ULN2003".to_string();
        arr[1] = format!("angle = {:.1}°", self.angle());
        arr[2] = format!("position = {} steps", self.rotor.half_steps as f64 / 2.0);
        arr[3] = if !self.powered {
            "unpowered".to_string()
        } else if self.on.iter().any(|&p| p) {
            let phases: Vec<&str> = ["A", "B", "C", "D"]
                .iter()
                .zip(self.on)
                .filter(|&(_, on)| on)
                .map(|(name, _)| *name)
                .collect();
            format!("phases on: {}", phases.join(" "))
        } else {
            "phases off".to_string()
        };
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
                    x: x + BOARD_X,
                    y: p.y,
                },
            );
        }
        // The driver board, with its four phase LEDs.
        d.set_color(&Color::rgb(30, 90, 50));
        d.fill_rect(x + BOARD_X, y + BODY_TOP, BOARD_W, BODY_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + BOARD_X, y + BODY_TOP, BOARD_W, BODY_H);
        for (k, name) in ["A", "B", "C", "D"].iter().enumerate() {
            let ly = y + BODY_TOP + 8 + k as i32 * 12;
            let lit = self.on[k] && self.powered;
            d.set_color(&if lit {
                Color::rgb(255, 60, 40)
            } else {
                Color::rgb(90, 30, 30)
            });
            d.fill_oval(x + BOARD_X + BOARD_W - 16, ly, 8, 8);
            d.set_color(&ctx.s.white_color.clone());
            d.set_font(7.0, false);
            d.draw_string(name, x + BOARD_X + BOARD_W - 26, ly + 7);
        }
        // The motor: a round can with the shaft's pointer.
        let (cx, cy) = (x + MOTOR_X + MOTOR_D / 2, y + BODY_TOP + BODY_H / 2);
        d.set_color(&Color::rgb(170, 170, 180));
        d.fill_oval(cx - MOTOR_D / 2, cy - MOTOR_D / 2, MOTOR_D, MOTOR_D);
        d.set_color(&Color::rgb(60, 90, 170));
        d.fill_oval(cx - 30, cy - 30, 60, 60);
        let theta = self.angle().to_radians();
        let tip = Point {
            x: cx + (26.0 * theta.sin()).round() as i32,
            y: cy - (26.0 * theta.cos()).round() as i32,
        };
        d.set_color(&Color::rgb(240, 240, 240));
        d.fill_oval(cx - 6, cy - 6, 12, 12);
        crate::elm::draw_thick_line(d, Point { x: cx, y: cy }, tip);
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, x + BOARD_X + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
        d.set_font(9.0, false);
        let text = format!("{:.1}°", self.angle());
        let w = ctx.measure(&text, 9.0, false) as i32;
        d.draw_string(&text, cx - w / 2, y + BODY_TOP + BODY_H - 4);
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[ULN2003_STEPPER_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["Uln2003StepperElm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        ULN2003_STEPPER_DUMP_TYPE => Some(ElmKind::Uln2003Stepper),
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
        "Uln2003StepperElm" => Some(Box::new(Uln2003StepperElm::new(x1, y1))),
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
        ULN2003_STEPPER_DUMP_TYPE => Some(Box::new(Uln2003StepperElm::undump(
            x1, y1, x2, y2, f, toks,
        )?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phases_go_round_in_order_in1_to_in4() {
        let one = |k: usize| {
            let mut on = [false; 4];
            on[k] = true;
            phase_field(&on)
        };
        assert_eq!(one(0), Some(0));
        assert_eq!(one(1), Some(2));
        assert_eq!(one(2), Some(4));
        assert_eq!(one(3), Some(6));
        assert_eq!(phase_field(&[true, true, false, false]), Some(1));
        assert_eq!(phase_field(&[true, false, false, true]), Some(7));
        assert_eq!(phase_field(&[false; 4]), None);
        // Opposite phases cancel.
        assert_eq!(phase_field(&[true, false, true, false]), None);
    }

    #[test]
    fn the_arduino_stepper_librarys_sequence_turns_it_a_full_step_at_a_time() {
        // Stepper(2048, IN1, IN3, IN2, IN4) writes 1010, 0110, 0101, 1001 to
        // its pins in that order: IN1+IN2, IN2+IN3, IN3+IN4, IN4+IN1.
        let seq = [
            [true, true, false, false],
            [false, true, true, false],
            [false, false, true, true],
            [true, false, false, true],
        ];
        let mut r = Rotor::default();
        for _ in 0..3 {
            for s in &seq {
                r.pull(phase_field(s));
            }
        }
        // The first pull only sets where the count starts: 11 moves of two
        // half steps each.
        assert_eq!(r.half_steps, 22);
        for s in seq.iter().rev() {
            r.pull(phase_field(s));
        }
        assert_eq!(r.half_steps, 16, "the same sequence backwards");
    }
}

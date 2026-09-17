// SPDX-License-Identifier: GPL-2.0-or-later
//! Stepper motors for microcontroller sketches: a bipolar stepper motor, and
//! the A4988 driver that turns STEP pulses into its coil sequence.
//!
//! CircuitJS1 has neither (its `DCMotorElm` is a brushed motor), so these are
//! additions modelled on the parts Wokwi offers (`wokwi-stepper-motor`,
//! `wokwi-a4988`) and the Allegro A4988 datasheet, not ports.
//!
//! The motor turns by the order its coils are energised in, as Wokwi's does,
//! not by torque. Each coil is off or carries current one way or the other, so
//! the two together point the field at one of eight positions half a step
//! apart, and the rotor goes to the nearest one: 0.9° for a 200-step motor.
//! There is no inertia, no load and no missed step; the coils are resistors.
//!
//! Both parts hear their wires the way the 74HC595 does ([`crate::pin_trace`]):
//! a sketch pulses STEP, or walks a motor's four wires, many times inside one
//! timestep at the cycle counts example boards run at, so they replay the
//! board's pin traces, and the driver traces its outputs for the motor in turn.
//! Driven by anything else, they read voltages at the end of each step.
//!
//! The driver counts microsteps exactly, but all that reaches the motor is
//! four wires, each high or low, so the motor shows the nearest half step —
//! the limit Wokwi documents for its motor too.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, Elm, ElmKind, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_trace::{LogicInputs, OutputTraces, PinDrive};
use crate::sim::State;

/// Next free after the parallel LCDs (224, 225).
pub const STEPPER_MOTOR_DUMP_TYPE: i32 = 226;
pub const A4988_DUMP_TYPE: i32 = 227;

const PITCH: i32 = 16;

// ---------------------------------------------------------------------------
// The motor
// ---------------------------------------------------------------------------

/// One coil's current from its two wires: 1 when the + wire is the high
/// one, -1 when the - wire is, 0 when neither is.
fn polarity(plus: bool, minus: bool) -> i8 {
    i8::from(plus) - i8::from(minus)
}

/// Where coils A and B pull the rotor, as a position round one electrical
/// turn in half steps (0..8, counting clockwise from A alone); `None` with
/// both coils off.
pub fn field(a: i8, b: i8) -> Option<u8> {
    Some(match (a, b) {
        (1, 0) => 0,
        (1, 1) => 1,
        (0, 1) => 2,
        (-1, 1) => 3,
        (-1, 0) => 4,
        (-1, -1) => 5,
        (0, -1) => 6,
        (1, -1) => 7,
        _ => return None,
    })
}

/// The rotor: how far it has turned, and which field position it sits at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rotor {
    /// Half steps turned since the rotor first felt a field; clockwise is
    /// positive.
    pub half_steps: i64,
    /// The field position (0..8) the rotor sits at, once it has felt one.
    at: Option<u8>,
}

impl Rotor {
    /// The coils now pull towards `to`. The rotor takes the shorter way
    /// round; a field turned right round, four half steps either way, sends
    /// it clockwise. The first field it feels only pulls it in: that is where
    /// the count starts.
    pub fn pull(&mut self, to: Option<u8>) {
        let Some(to) = to else {
            return;
        };
        if let Some(from) = self.at {
            let delta = (i64::from(to) - i64::from(from)).rem_euclid(8);
            self.half_steps += if delta > 4 { delta - 8 } else { delta };
        }
        self.at = Some(to);
    }
}

const MOTOR_POSTS: usize = 4;
const A_MINUS: usize = 0;
const A_PLUS: usize = 1;
const B_PLUS: usize = 2;
const B_MINUS: usize = 3;
const MOTOR_LABELS: [&str; MOTOR_POSTS] = ["A-", "A+", "B+", "B-"];

const MOTOR_BODY_X: i32 = 16;
const MOTOR_SIZE: i32 = 112;
const MOTOR_TOP: i32 = -32;

/// A 200-step motor turns 0.9° a half step; 400 of them make a turn.
const HALF_STEP_DEGREES: f64 = 0.9;
const HALF_STEPS_PER_TURN: i64 = 400;
/// A 12 V NEMA 17 coil, which draws about 0.4 A.
const R_COIL: f64 = 30.0;
/// A wire reads high when it is this far above the other end of its coil:
/// what turns the rotor is which way the current goes, not where the coil
/// sits against ground.
const COIL_THRESHOLD: f64 = 1.0;

/// A bipolar stepper motor on A-, A+, B+ and B-.
pub struct StepperMotorElm {
    base: Base,
    wires: LogicInputs,
    /// A-, A+, B+, B- as last replayed.
    levels: [bool; MOTOR_POSTS],
    rotor: Rotor,
}

impl StepperMotorElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = StepperMotorElm {
            base: Base::at(x, y),
            wires: LogicInputs::new(MOTOR_POSTS),
            levels: [false; MOTOR_POSTS],
            rotor: Rotor::default(),
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Option<Self> {
        let mut e = StepperMotorElm::new(x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn rotor(&self) -> Rotor {
        self.rotor
    }

    /// The shaft's angle, clockwise from where it started, within one turn.
    pub fn angle(&self) -> f64 {
        self.rotor.half_steps.rem_euclid(HALF_STEPS_PER_TURN) as f64 * HALF_STEP_DEGREES
    }

    fn field(&self) -> Option<u8> {
        let l = &self.levels;
        field(
            polarity(l[A_PLUS], l[A_MINUS]),
            polarity(l[B_PLUS], l[B_MINUS]),
        )
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }

    /// Coil A's and coil B's currents, flowing from + to -.
    fn coil_currents(&self) -> (f64, f64) {
        let v = &self.base.volts;
        (
            (v[A_PLUS] - v[A_MINUS]) / R_COIL,
            (v[B_PLUS] - v[B_MINUS]) / R_COIL,
        )
    }
}

impl Elm for StepperMotorElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::StepperMotor
    }
    fn dump_type(&self) -> i32 {
        STEPPER_MOTOR_DUMP_TYPE
    }
    fn post_count(&self) -> usize {
        MOTOR_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(MOTOR_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(MOTOR_POSTS - 1);
        self.base.x2 = x + MOTOR_BODY_X + MOTOR_SIZE;
        self.base.y2 = y + (MOTOR_POSTS as i32 - 1) * PITCH;
        self.set_bbox(
            x,
            y + MOTOR_TOP,
            x + MOTOR_BODY_X + MOTOR_SIZE,
            y + MOTOR_TOP + MOTOR_SIZE,
        );
    }

    /// Each coil joins its own two wires, and nothing else.
    fn connection(&self, n1: usize, n2: usize) -> bool {
        (n1 <= A_PLUS) == (n2 <= A_PLUS)
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        let (a, b) = self.coil_currents();
        match n {
            A_PLUS => -a,
            A_MINUS => a,
            B_PLUS => -b,
            B_MINUS => b,
            _ => 0.0,
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_resistor(n[A_PLUS], n[A_MINUS], R_COIL);
        st.stamp_resistor(n[B_PLUS], n[B_MINUS], R_COIL);
    }

    fn start_iteration(&mut self, st: &mut State) {
        LogicInputs::watch(&mut st.pin_traces, &self.base.nodes[..MOTOR_POSTS]);
    }

    fn step_finished(&mut self, st: &mut State) {
        let v = &self.base.volts;
        let volts = [
            v[A_MINUS] - v[A_PLUS],
            v[A_PLUS] - v[A_MINUS],
            v[B_PLUS] - v[B_MINUS],
            v[B_MINUS] - v[B_PLUS],
        ];
        let edges = self.wires.step(
            &mut st.pin_traces,
            &self.base.nodes[..MOTOR_POSTS],
            &volts,
            COIL_THRESHOLD,
        );
        // Wires that change on the same cycle change together: a sketch that
        // writes a whole port moves both ends of a coil at once, and in
        // between the rotor would feel a field that never existed.
        let mut i = 0;
        while i < edges.len() {
            let cycle = edges[i].cycle;
            while i < edges.len() && edges[i].cycle == cycle {
                self.levels[edges[i].input] = edges[i].high;
                i += 1;
            }
            self.rotor.pull(self.field());
        }
    }

    fn reset(&mut self) {
        self.wires = LogicInputs::new(MOTOR_POSTS);
        self.levels = [false; MOTOR_POSTS];
        self.rotor = Rotor::default();
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "stepper motor".to_string();
        arr[1] = format!("angle = {:.1}°", self.angle());
        arr[2] = format!("position = {} steps", self.rotor.half_steps as f64 / 2.0);
        if self.field().is_none() {
            arr[3] = "coils off".to_string();
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let body_x = x + MOTOR_BODY_X;
        let body_y = y + MOTOR_TOP;

        for n in 0..MOTOR_POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(d, p, Point { x: body_x, y: p.y });
        }

        // The square face of the motor, with a mounting hole in each corner.
        d.set_color(&Color::rgb(60, 60, 68));
        d.fill_rect(body_x, body_y, MOTOR_SIZE, MOTOR_SIZE);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(body_x, body_y, MOTOR_SIZE, MOTOR_SIZE);
        d.set_color(&Color::rgb(30, 30, 34));
        for (hx, hy) in [
            (8, 8),
            (MOTOR_SIZE - 16, 8),
            (8, MOTOR_SIZE - 16),
            (MOTOR_SIZE - 16, MOTOR_SIZE - 16),
        ] {
            d.fill_oval(body_x + hx, body_y + hy, 8, 8);
        }

        // The shaft and a pointer on it: up at the start, turning clockwise.
        let (cx, cy) = (body_x + MOTOR_SIZE / 2 + 8, body_y + MOTOR_SIZE / 2);
        d.set_color(&Color::rgb(120, 120, 130));
        d.fill_oval(cx - 34, cy - 34, 68, 68);
        let theta = self.angle().to_radians();
        let reach = 28.0;
        let tip = Point {
            x: cx + (reach * theta.sin()).round() as i32,
            y: cy - (reach * theta.cos()).round() as i32,
        };
        d.set_color(&Color::rgb(240, 240, 240));
        d.fill_oval(cx - 6, cy - 6, 12, 12);
        crate::elm::draw_thick_line(d, Point { x: cx, y: cy }, tip);

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in MOTOR_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, body_x + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
        d.set_font(9.0, false);
        let text = format!("{:.1}°", self.angle());
        let w = ctx.measure(&text, 9.0, false) as i32;
        d.draw_string(&text, body_x + MOTOR_SIZE - 6 - w, body_y + MOTOR_SIZE - 5);
    }
}

// ---------------------------------------------------------------------------
// The A4988 driver
// ---------------------------------------------------------------------------

/// The A4988's translator: its place in the datasheet's step table, in
/// sixteenths of a full step (the table's finest row). Sixteen of them are a
/// quarter of an electrical turn: coil 1 carries the cosine of that angle,
/// coil 2 the sine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Translator {
    pub microstep: i64,
}

/// The Home state the translator starts in and RESET returns it to: 45°,
/// both coils at 70.7%.
const HOME: i64 = 8;

impl Default for Translator {
    fn default() -> Self {
        Translator { microstep: HOME }
    }
}

impl Translator {
    /// Sixteenths of a full step one STEP pulse moves, from MS1..MS3. The
    /// datasheet lists five settings; MS3 only counts with MS1 and MS2 both
    /// high.
    pub fn increment(ms1: bool, ms2: bool, ms3: bool) -> i64 {
        match (ms1, ms2, ms3) {
            (false, false, _) => 16,
            (true, false, _) => 8,
            (false, true, _) => 4,
            (true, true, false) => 2,
            (true, true, true) => 1,
        }
    }

    /// One STEP pulse. With the motor wired as Wokwi's docs show it (2A to
    /// A+, 2B to A-, 1A to B+, 1B to B-), DIR high turns it clockwise, as
    /// it does there; which way that is on a bench depends on the wiring and
    /// the side the motor is looked at from.
    pub fn step(&mut self, dir: bool, increment: i64) {
        self.microstep += if dir { -increment } else { increment };
    }

    /// Full steps from Home, clockwise positive.
    pub fn steps(&self) -> f64 {
        (HOME - self.microstep) as f64 / 16.0
    }

    /// Coil 1's and coil 2's current direction at the nearest half step:
    /// what four wires that are each high or low can tell the motor.
    pub fn coils(&self) -> (i8, i8) {
        const COS: [i8; 8] = [1, 1, 0, -1, -1, -1, 0, 1];
        const SIN: [i8; 8] = [0, 1, 1, 1, 0, -1, -1, -1];
        let half = (self.microstep + 4).div_euclid(8).rem_euclid(8) as usize;
        (COS[half], SIN[half])
    }
}

// Posts in the carrier board's order: the control pins down the left edge,
// the supplies and motor outputs down the right.
const DRIVER_POSTS: usize = 16;
const ENABLE: usize = 0;
const MS1: usize = 1;
const MS2: usize = 2;
const MS3: usize = 3;
const RESET: usize = 4;
const SLEEP: usize = 5;
const STEP: usize = 6;
const DIR: usize = 7;
const VMOT: usize = 8;
const GND_MOTOR: usize = 9;
const OUT_2B: usize = 10;
const OUT_2A: usize = 11;
const OUT_1A: usize = 12;
const OUT_1B: usize = 13;
const VDD: usize = 14;
const GND: usize = 15;
const DRIVER_LABELS: [&str; DRIVER_POSTS] = [
    "ENABLE", "MS1", "MS2", "MS3", "RESET", "SLEEP", "STEP", "DIR", "VMOT", "GND", "2B", "2A",
    "1A", "1B", "VDD", "GND",
];
const LEFT_ROWS: usize = 8;
const OUTPUTS: usize = 4;
const OUT_POSTS: [usize; OUTPUTS] = [OUT_2B, OUT_2A, OUT_1A, OUT_1B];

/// The inputs in replay order: the levels a STEP edge reads are in place
/// before STEP itself on the same cycle.
const INPUT_POSTS: [usize; 8] = [MS1, MS2, MS3, ENABLE, RESET, SLEEP, DIR, STEP];
const IN_MS1: usize = 0;
const IN_MS2: usize = 1;
const IN_MS3: usize = 2;
const IN_ENABLE: usize = 3;
const IN_RESET: usize = 4;
const IN_SLEEP: usize = 5;
const IN_DIR: usize = 6;
const IN_STEP: usize = 7;

const DRIVER_WIDTH: i32 = 112;

/// The defaults Wokwi lists: ENABLE and MS1..MS3 pulled down, SLEEP pulled
/// up; RESET, STEP and DIR float.
const R_PULL: f64 = 100_000.0;
const R_IN: f64 = 1e8;
/// The outputs' switches, rounded up to an ohm.
const R_OUT: f64 = 1.0;
const R_OFF: f64 = 1e8;
/// The two GND pins are one ground on the board.
const R_GND_TIE: f64 = 0.01;
/// What the supplies see, and the datasheet's lowest operating voltages: 3 V
/// logic (VDD), 8 V motor (VMOT).
const R_SUPPLY: f64 = 100_000.0;
const MIN_VDD: f64 = 3.0;
const MIN_VMOT: f64 = 8.0;

/// An A4988 stepper driver on a carrier board.
pub struct A4988Elm {
    base: Base,
    translator: Translator,
    inputs: LogicInputs,
    levels: [bool; 8],
    outputs: OutputTraces,
    logic_powered: bool,
    motor_powered: bool,
    /// GND and VMOT as last sampled; the outputs drive between them.
    rail: (f64, f64),
    vs: [i32; OUTPUTS],
    out_current: [f64; OUTPUTS],
    /// Where the next published output trace starts.
    span_from: u64,
}

impl A4988Elm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = A4988Elm {
            base: Base::at(x, y),
            translator: Translator::default(),
            inputs: LogicInputs::new(INPUT_POSTS.len()),
            levels: [false; 8],
            outputs: OutputTraces::new(OUTPUTS),
            logic_powered: false,
            motor_powered: false,
            rail: (0.0, 0.0),
            vs: [-1; OUTPUTS],
            out_current: [0.0; OUTPUTS],
            span_from: 0,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Option<Self> {
        let mut e = A4988Elm::new(x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn translator(&self) -> Translator {
        self.translator
    }

    fn post_point(&self, n: usize) -> Point {
        let (col, row) = if n < LEFT_ROWS {
            (0, n)
        } else {
            (DRIVER_WIDTH, n - LEFT_ROWS)
        };
        Point {
            x: self.base.x + col,
            y: self.base.y + row as i32 * PITCH,
        }
    }

    fn outputs_on(&self) -> bool {
        self.logic_powered
            && self.motor_powered
            && self.levels[IN_RESET]
            && self.levels[IN_SLEEP]
            && !self.levels[IN_ENABLE]
    }

    /// What output `k` (in [`OUT_POSTS`] order) does now. A coil with no
    /// current has both ends low.
    fn drive(&self, k: usize) -> PinDrive {
        if !self.outputs_on() {
            return PinDrive::Released;
        }
        let (coil1, coil2) = self.translator.coils();
        let high = match OUT_POSTS[k] {
            OUT_1A => coil1 > 0,
            OUT_1B => coil1 < 0,
            OUT_2A => coil2 > 0,
            _ => coil2 < 0,
        };
        if high {
            PinDrive::High
        } else {
            PinDrive::Low
        }
    }

    fn note_outputs(&mut self, cycle: Option<u64>) {
        for k in 0..OUTPUTS {
            let d = self.drive(k);
            self.outputs.set(k, cycle, d);
        }
    }

    fn step_mode(&self) -> &'static str {
        let l = &self.levels;
        match Translator::increment(l[IN_MS1], l[IN_MS2], l[IN_MS3]) {
            16 => "full step",
            8 => "1/2 step",
            4 => "1/4 step",
            2 => "1/8 step",
            _ => "1/16 step",
        }
    }
}

impl Elm for A4988Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::A4988
    }
    fn dump_type(&self) -> i32 {
        A4988_DUMP_TYPE
    }
    fn post_count(&self) -> usize {
        DRIVER_POSTS
    }
    fn internal_node_count(&self) -> usize {
        OUTPUTS
    }
    fn voltage_source_count(&self) -> usize {
        OUTPUTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(DRIVER_POSTS - 1))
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
        self.base.point2 = self.post_point(DRIVER_POSTS - 1);
        self.base.x2 = x + DRIVER_WIDTH;
        self.base.y2 = y + (LEFT_ROWS as i32 - 1) * PITCH;
        self.set_bbox(
            x,
            y - PITCH / 2,
            x + DRIVER_WIDTH,
            y + LEFT_ROWS as i32 * PITCH + 8,
        );
    }

    fn set_voltage_source(&mut self, j: usize, vs: i32) {
        if let Some(slot) = self.vs.get_mut(j) {
            *slot = vs;
        }
    }

    fn set_current(&mut self, vn: i32, c: f64) {
        for k in 0..OUTPUTS {
            if self.vs[k] == vn {
                self.out_current[k] = c;
            }
        }
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n: usize) -> bool {
        OUT_POSTS.contains(&n)
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        OUT_POSTS
            .iter()
            .position(|&p| p == n)
            .map_or(0.0, |k| self.out_current[k])
    }

    fn stamp(&mut self, st: &mut State) {
        let nodes = &self.base.nodes;
        for p in [ENABLE, MS1, MS2, MS3] {
            st.stamp_resistor(nodes[p], nodes[GND], R_PULL);
        }
        st.stamp_resistor(nodes[SLEEP], nodes[VDD], R_PULL);
        for p in [RESET, STEP, DIR] {
            st.stamp_resistor(nodes[p], 0, R_IN);
        }
        st.stamp_resistor(nodes[GND], nodes[GND_MOTOR], R_GND_TIE);
        st.stamp_resistor(nodes[VDD], nodes[GND], R_SUPPLY);
        st.stamp_resistor(nodes[VMOT], nodes[GND], R_SUPPLY);
        for (k, &out) in OUT_POSTS.iter().enumerate() {
            let vs = self.vs[k];
            if vs < 0 {
                continue;
            }
            let internal = self.base.nodes[DRIVER_POSTS + k];
            st.stamp_voltage_source_dynamic(0, internal, vs as usize);
            st.stamp_non_linear(internal);
            st.stamp_non_linear(self.base.nodes[out]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let (gnd, vmot) = self.rail;
        for (k, &out) in OUT_POSTS.iter().enumerate() {
            let vs = self.vs[k];
            if vs < 0 {
                continue;
            }
            let (v, r) = match self.drive(k) {
                PinDrive::High => (vmot, R_OUT),
                PinDrive::Low => (gnd, R_OUT),
                PinDrive::PullUp | PinDrive::PullDown | PinDrive::Released => (gnd, R_OFF),
            };
            let internal = self.base.nodes[DRIVER_POSTS + k];
            st.update_voltage_source(0, internal, vs as usize, v);
            st.stamp_resistor(internal, self.base.nodes[out], r);
        }
    }

    fn start_iteration(&mut self, st: &mut State) {
        let nodes = INPUT_POSTS.map(|p| self.base.nodes[p]);
        LogicInputs::watch(&mut st.pin_traces, &nodes);
        // Fed traces, it publishes traces of its outputs every step; see
        // `Hc595Elm::start_iteration`.
        if nodes.iter().any(|&n| st.pin_traces.announced(n)) {
            for p in OUT_POSTS {
                st.pin_traces.announce(self.base.nodes[p]);
            }
        }
    }

    fn step_finished(&mut self, st: &mut State) {
        let gnd = self.base.volts[GND];
        let vdd = self.base.volts[VDD] - gnd;
        self.rail = (gnd, self.base.volts[VMOT]);
        let logic = vdd > MIN_VDD;
        let motor = self.base.volts[VMOT] - gnd > MIN_VMOT;
        let threshold = if logic { vdd / 2.0 } else { 2.5 };

        let nodes = INPUT_POSTS.map(|p| self.base.nodes[p]);
        let volts = INPUT_POSTS.map(|p| self.base.volts[p] - gnd);
        let edges = self
            .inputs
            .step(&mut st.pin_traces, &nodes, &volts, threshold);

        if logic != self.logic_powered || motor != self.motor_powered {
            if logic != self.logic_powered {
                // Power coming or going leaves the translator at Home.
                self.translator = Translator::default();
            }
            self.logic_powered = logic;
            self.motor_powered = motor;
            self.note_outputs(None);
        }
        for e in edges {
            let rising = e.high && !self.levels[e.input];
            self.levels[e.input] = e.high;
            if self.logic_powered {
                let l = self.levels;
                if !l[IN_RESET] {
                    self.translator = Translator::default();
                } else if e.input == IN_STEP && rising && l[IN_SLEEP] {
                    let increment = Translator::increment(l[IN_MS1], l[IN_MS2], l[IN_MS3]);
                    self.translator.step(l[IN_DIR], increment);
                }
            }
            // One cycle of propagation delay, as the 74HC595.
            self.note_outputs(e.cycle.map(|c| c + 1));
        }

        match self.inputs.reached() {
            Some(to) => {
                let out_nodes = OUT_POSTS.map(|p| self.base.nodes[p]);
                let from = self.span_from.min(to);
                self.outputs
                    .publish(&mut st.pin_traces, &out_nodes, from, to, self.inputs.hz());
                self.span_from = to;
            }
            None => {
                self.outputs.discard();
                self.span_from = 0;
            }
        }
    }

    fn reset(&mut self) {
        self.translator = Translator::default();
        self.inputs = LogicInputs::new(INPUT_POSTS.len());
        self.levels = [false; 8];
        self.outputs = OutputTraces::new(OUTPUTS);
        self.logic_powered = false;
        self.motor_powered = false;
        self.span_from = 0;
        self.out_current = [0.0; OUTPUTS];
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "A4988 stepper driver".to_string();
        arr[1] = self.step_mode().to_string();
        arr[2] = format!("position = {} steps", self.translator.steps());
        let l = &self.levels;
        arr[3] = if !self.logic_powered {
            "unpowered (VDD)"
        } else if !l[IN_RESET] {
            "held in reset (RESET low)"
        } else if !l[IN_SLEEP] {
            "asleep (SLEEP low)"
        } else if l[IN_ENABLE] {
            "outputs off (ENABLE high)"
        } else if !self.motor_powered {
            "no motor supply (VMOT)"
        } else {
            "outputs on"
        }
        .to_string();
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let body_top = y - PITCH / 2;
        let body_h = LEFT_ROWS as i32 * PITCH;

        for n in 0..DRIVER_POSTS {
            let p = self.post_point(n);
            let inner = if n < LEFT_ROWS {
                p.x + PITCH
            } else {
                p.x - PITCH
            };
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(d, p, Point { x: inner, y: p.y });
        }

        // The carrier board, with the chip in the middle.
        d.set_color(&Color::rgb(8, 110, 60));
        d.fill_rect(x + PITCH, body_top, DRIVER_WIDTH - 2 * PITCH, body_h);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + PITCH, body_top, DRIVER_WIDTH - 2 * PITCH, body_h);

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in DRIVER_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            if n < LEFT_ROWS {
                d.draw_string(label, p.x + PITCH + 3, p.y + 3);
            } else {
                let w = ctx.measure(label, 8.0, false) as i32;
                d.draw_string(label, p.x - PITCH - 3 - w, p.y + 3);
            }
            crate::elm::draw_post(d, p, &white);
        }
        d.set_font(9.0, false);
        d.draw_string("A4988", x + PITCH, body_top + body_h + 12);
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[STEPPER_MOTOR_DUMP_TYPE, A4988_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["StepperMotorElm", "A4988Elm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        STEPPER_MOTOR_DUMP_TYPE => Some(ElmKind::StepperMotor),
        A4988_DUMP_TYPE => Some(ElmKind::A4988),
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
        "StepperMotorElm" => Some(Box::new(StepperMotorElm::new(x1, y1))),
        "A4988Elm" => Some(Box::new(A4988Elm::new(x1, y1))),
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
        STEPPER_MOTOR_DUMP_TYPE => {
            Some(Box::new(StepperMotorElm::undump(x1, y1, x2, y2, f, toks)?))
        }
        A4988_DUMP_TYPE => Some(Box::new(A4988Elm::undump(x1, y1, x2, y2, f, toks)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    #[test]
    fn two_coils_point_the_field_at_eight_positions_half_a_step_apart() {
        assert_eq!(field(1, 0), Some(0));
        assert_eq!(field(1, 1), Some(1));
        assert_eq!(field(0, 1), Some(2));
        assert_eq!(field(-1, -1), Some(5));
        assert_eq!(field(1, -1), Some(7));
        assert_eq!(field(0, 0), None);
        assert_eq!(polarity(true, false), 1);
        assert_eq!(polarity(false, true), -1);
        assert_eq!(polarity(true, true), 0, "both ends high: no current");
    }

    #[test]
    fn the_rotor_follows_the_field_the_short_way_round() {
        let mut r = Rotor::default();
        r.pull(Some(6));
        assert_eq!(r.half_steps, 0, "the first field only pulls it in");
        r.pull(Some(7));
        r.pull(Some(1)); // across the wrap, two half steps on
        assert_eq!(r.half_steps, 3);
        r.pull(None);
        assert_eq!(r.half_steps, 3, "no field, no movement");
        r.pull(Some(6)); // three back beats five on
        assert_eq!(r.half_steps, 0);
        r.pull(Some(2)); // right round: clockwise
        assert_eq!(r.half_steps, 4);
    }

    #[test]
    fn the_step_select_pins_pick_the_datasheets_five_resolutions() {
        assert_eq!(Translator::increment(false, false, false), 16);
        assert_eq!(Translator::increment(true, false, false), 8);
        assert_eq!(Translator::increment(false, true, false), 4);
        assert_eq!(Translator::increment(true, true, false), 2);
        assert_eq!(Translator::increment(true, true, true), 1);
    }

    #[test]
    fn the_translator_walks_the_table_and_shows_the_nearest_half_step() {
        let mut t = Translator::default();
        assert_eq!(t.coils(), (1, 1), "Home is 45°: both coils on");
        t.step(false, 16);
        assert_eq!(t.coils(), (-1, 1), "a full step on is 135°");
        t.step(true, 16);
        t.step(true, 8);
        assert_eq!(t.coils(), (1, 0), "half a step back is 0°");
        assert_eq!(t.steps(), 0.5);
        // Quarter steps from 0°: 22.5° is halfway and rounds on to 45°, which
        // is on the table.
        t.step(false, 4);
        assert_eq!(t.coils(), (1, 1));
        t.step(false, 4);
        assert_eq!(t.coils(), (1, 1));
        // Round the table the other way.
        t.step(true, 16 * 4);
        assert_eq!(t.coils(), (1, 1));
        assert_eq!(t.steps(), 4.0);
    }

    #[test]
    fn with_wokwis_wiring_the_driver_turns_the_motor_clockwise_on_dir_high() {
        // Coil 1 (1A/1B) goes to the motor's B, coil 2 (2A/2B) to its A.
        let mut t = Translator::default();
        let mut r = Rotor::default();
        let pull = |t: &Translator, r: &mut Rotor| {
            let (coil1, coil2) = t.coils();
            r.pull(field(coil2, coil1));
        };
        pull(&t, &mut r);
        for _ in 0..3 {
            t.step(true, 16);
            pull(&t, &mut r);
        }
        assert_eq!(r.half_steps, 6);
        assert_eq!(t.steps(), 3.0);
        for _ in 0..3 {
            t.step(false, 8);
            pull(&t, &mut r);
        }
        assert_eq!(r.half_steps, 3);
    }

    #[test]
    fn both_are_their_own_kinds_reached_by_menu_and_file() {
        for (class, tint, kind, dump) in [
            (
                "StepperMotorElm",
                STEPPER_MOTOR_DUMP_TYPE,
                ElmKind::StepperMotor,
                "226 0 0 128 48 0",
            ),
            (
                "A4988Elm",
                A4988_DUMP_TYPE,
                ElmKind::A4988,
                "227 0 0 112 112 0",
            ),
        ] {
            let e = registry::construct_element(class, 0, 0).expect("constructible");
            assert_eq!(e.kind(), kind);
            assert!(registry::is_ported(tint));
            assert_eq!(registry::kind_for_type(tint), Some(kind));
            assert!(ALL_KINDS.contains(&kind));
            assert!(is_a(kind, ElmKind::CircuitElm));
            assert!(!is_a(kind, ElmKind::ChipElm));
            assert_eq!(e.dump(), dump);
        }
        let driver = registry::construct_element("A4988Elm", 0, 0).unwrap();
        assert_eq!((driver.post(8).x, driver.post(8).y), (112, 0), "VMOT");
        assert_eq!((driver.post(15).x, driver.post(15).y), (112, 112), "GND");
        let motor = registry::construct_element("StepperMotorElm", 0, 0).unwrap();
        assert_eq!((motor.post(3).x, motor.post(3).y), (0, 48), "B-");
    }
}
